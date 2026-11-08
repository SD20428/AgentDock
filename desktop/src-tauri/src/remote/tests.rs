//! Remote layer logic against the real orchestrator (fake runtime fixture of
//! the orchestrator tests): pairing, device auth / revoke / scope, idempotent
//! writes, state-version checks. The HTTPS transport is covered by
//! `http::tests` (parsing) and the scripted end-to-end check in the docs.

use super::*;
use crate::orchestrator::tests::setup;
use crate::orchestrator::{CreateProjectInput, PlacementInput};

fn add_pairing(r: &Remote, permission: &str, scope: &str, ids: Vec<String>) -> String {
    let code = pairing_code();
    r.pairings.lock().unwrap().insert(
        norm_code(&code),
        Pairing {
            code: code.clone(),
            permission: permission.into(),
            project_scope: scope.into(),
            project_ids: ids,
            created_at: now_rfc3339(),
            expires_at: now_rfc3339(),
            expires: Instant::now() + Duration::from_secs(60),
            failed_attempts: 0,
        },
    );
    code
}

/// Pair and authenticate; returns (caller, bearer token).
fn device(r: &Remote, permission: &str, scope: &str, ids: Vec<String>) -> (Caller, String) {
    let code = add_pairing(r, permission, scope, ids);
    let resp = r.pair(
        &json!({"code": code.to_lowercase(), "device_name": "phone"}),
        "10.0.0.2",
    );
    assert_eq!(resp.status, 201, "{}", resp.body);
    let tok = resp.body["data"]["token"].as_str().unwrap().to_string();
    let c = r
        .authenticate(Some(&format!("Bearer {tok}")), "10.0.0.2")
        .unwrap();
    (c, tok)
}

#[test]
fn pairing_auth_scope_idempotency_and_state_versions() {
    let Some(fx) = setup() else { return };
    let o = fx.o();
    let r = &fx.core.remote;
    let mk = |name: &str, path: &std::path::Path| {
        fx.core
            .orchestrator
            .clone()
            .create_project(
                CreateProjectInput {
                    name: name.into(),
                    path: path.display().to_string(),
                    repo_mode: if name == "a" {
                        "existing".into()
                    } else {
                        "none".into()
                    },
                    ..Default::default()
                },
                &fx.core.workspace,
            )
            .unwrap()["project"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let pa = mk("a", &fx.repo);
    let other_dir = fx.base.join("b");
    std::fs::create_dir_all(&other_dir).unwrap();
    let pb = mk("b", &other_dir);
    let w = o
        .create_placement(
            &pa,
            PlacementInput {
                name: Some("w".into()),
                ..Default::default()
            },
        )
        .unwrap();

    // Pairing: one-time, wrong codes burn pending codes after 5 tries.
    let code = add_pairing(r, "operate", "selected", vec![pa.clone()]);
    for _ in 0..5 {
        assert_eq!(
            r.pair(&json!({"code": "WRONG-CODE"}), "10.0.0.9").status,
            403
        );
    }
    assert_eq!(
        r.pair(&json!({"code": code}), "10.0.0.3").status,
        403,
        "burned"
    );
    let (c, tok) = device(r, "operate", "selected", vec![pa.clone()]);
    let stored: Device = r.load("remote_devices", &c.device.id).unwrap();
    assert!(!stored.token_hash.is_empty());
    assert!(
        !stored.token_hash.contains(tok.split_once('.').unwrap().1),
        "only the hash is stored"
    );
    assert!(r
        .state()
        .unwrap()
        .devices
        .iter()
        .all(|d| d.token_hash.is_empty()));
    assert!(r.authenticate(Some("Bearer nope.nope"), "x").is_err());
    let bad = format!("{}.{}", c.device.id, "0".repeat(64));
    assert_eq!(
        r.authenticate(Some(&format!("Bearer {bad}")), "x")
            .unwrap_err()
            .status,
        401
    );

    // Scope: the other project does not exist for this device.
    assert_eq!(r.project(&c, &pb, false).status, 404);
    assert_eq!(r.project(&c, &pa, false).status, 200);
    let st = r.status(&c);
    assert_eq!(st.body["data"]["projects"].as_array().unwrap().len(), 1);
    assert!(st.body["data"]["cursor"].as_str().unwrap().contains('.'));

    // Read-only device cannot write.
    let (ro, _) = device(r, "read", "all", vec![]);
    let x = r.send_goal(
        &ro,
        &pa,
        &json!({"request_id": "req-ro-0001", "text": "hi"}),
    );
    assert_eq!(x.status, 403);

    // Idempotent task start: same id + same body → same result, one task.
    let body = json!({"request_id": "req-task-0001", "title": "t", "instructions": "do", "placement_id": w.id});
    let a1 = r.create_task(&c, &pa, &body);
    assert_eq!(a1.status, 200, "{}", a1.body);
    let a2 = r.create_task(&c, &pa, &body);
    assert_eq!(
        a2.body["data"]["result"]["task_id"],
        a1.body["data"]["result"]["task_id"]
    );
    let tasks: Vec<Task> = o.list("tasks", Some(&pa)).unwrap();
    assert_eq!(tasks.len(), 1, "no duplicate task");
    let mut other = body.clone();
    other["title"] = json!("different");
    assert_eq!(
        r.create_task(&c, &pa, &other).status,
        409,
        "request_id conflict"
    );
    assert_eq!(
        r.create_task(&c, &pa, &json!({"title": "x"})).status,
        400,
        "request id required"
    );
    let tid = a1.body["data"]["result"]["task_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        r.request_status(&c, "req-task-0001").body["data"]["status"],
        "completed"
    );

    // State version: retry / cancel need the run id the client saw.
    fx.wait("running", |o| {
        o.task(&tid).unwrap().status == task_status::RUNNING
    });
    let run = o.task(&tid).unwrap().current_run_id.unwrap();
    let stale = r.cancel(
        &c,
        &tid,
        &json!({"request_id": "req-cancel-01", "expected_run_id": null}),
    );
    assert_eq!(stale.status, 409);
    assert_eq!(stale.body["data"]["error"]["code"], "stale_state");
    std::fs::write(fx.base.join(format!("fail-{run}")), "").unwrap();
    fx.go(&run);
    fx.wait("failed", |o| {
        o.task(&tid).unwrap().status == task_status::FAILED
    });
    let rt = r.retry(
        &c,
        &tid,
        &json!({"request_id": "req-retry-01", "expected_run_id": run}),
    );
    assert_eq!(rt.status, 200, "{}", rt.body);
    // Same request again (lost response): no second retry.
    let rt2 = r.retry(
        &c,
        &tid,
        &json!({"request_id": "req-retry-01", "expected_run_id": run}),
    );
    assert_eq!(rt2.body["data"]["status"], "completed");
    fx.wait("retry running", |o| {
        o.task(&tid).unwrap().current_run_id.as_deref() != Some(run.as_str())
    });
    // A second device acting on the old run id is refused.
    let late = r.retry(
        &c,
        &tid,
        &json!({"request_id": "req-retry-02", "expected_run_id": run}),
    );
    assert_eq!(late.status, 409);
    assert_eq!(o.task(&tid).unwrap().attempts, 2);

    // Restart while a request was accepted: becomes unknown, never re-run.
    let mut ghost = RemoteRequest {
        id: format!("{}:req-ghost-001", c.device.id),
        device_id: c.device.id.clone(),
        request_id: "req-ghost-001".into(),
        action: "send_message".into(),
        status: req_status::ACCEPTED.into(),
        ..Default::default()
    };
    ghost.body_hash = "x".into();
    r.save("remote_requests", &ghost.id.clone(), &c.device.id, &ghost);
    for mut q in r.list::<RemoteRequest>("remote_requests") {
        if q.status == req_status::ACCEPTED && !r.inflight.lock().unwrap().contains(&q.id) {
            q.status = req_status::UNKNOWN.into();
            r.save("remote_requests", &q.id.clone(), &q.device_id.clone(), &q);
        }
    }
    let g = r.request_status(&c, "req-ghost-001");
    assert_eq!(g.status, 202);
    assert_eq!(g.body["data"]["status"], "unknown");

    // Revoke: the next request fails, the feed stops.
    r.revoke(&c.device.id).unwrap();
    let e = r
        .authenticate(Some(&format!("Bearer {tok}")), "10.0.0.2")
        .unwrap_err();
    assert_eq!(e.body["error"]["code"], "device_revoked");
    assert!(!r.device_alive(&c.device.id));
    // Audit has no secrets.
    let audit = serde_json::to_string(&r.state().unwrap().audit).unwrap();
    assert!(!audit.contains(tok.split_once('.').unwrap().1));
    assert!(audit.contains("\"pair\""));
}
