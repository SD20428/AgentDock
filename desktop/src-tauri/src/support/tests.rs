//! Support flow against real processes (the fake Claude Code runtime of the
//! orchestrator tests) and a real Git repository. The support AI's MCP calls
//! are issued through `tool_call` with the run's token, exactly as
//! `agentdock mcp --role support` forwards them.

use super::*;
use crate::orchestrator::model::task_status;
use crate::orchestrator::tests::{setup, Fx};
use crate::orchestrator::{CreateProjectInput, PlacementInput, TaskInput};

fn project(fx: &Fx, name: &str, manager: bool) -> String {
    let path = if name == "other" {
        let dir = fx.base.join("other");
        std::fs::create_dir_all(&dir).unwrap();
        for a in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "t@example.com"],
            &["config", "user.name", "t"],
            &["commit", "-q", "--allow-empty", "-m", "init"],
        ] {
            let o = std::process::Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(a)
                .output()
                .unwrap();
            assert!(o.status.success());
        }
        dir
    } else {
        fx.repo.clone()
    };
    let out = fx
        .core
        .orchestrator
        .clone()
        .create_project(
            CreateProjectInput {
                name: name.into(),
                path: path.display().to_string(),
                repo_mode: "existing".into(),
                manager: manager.then(|| PlacementInput {
                    name: Some("PM".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            &fx.core.workspace,
        )
        .unwrap();
    out["project"]["id"].as_str().unwrap().to_string()
}

fn worker(fx: &Fx, pid: &str) -> String {
    fx.o()
        .create_placement(
            pid,
            PlacementInput {
                name: Some("w".into()),
                ..Default::default()
            },
        )
        .unwrap()
        .id
}

/// Create a task and let its first attempt fail. Returns (task, failed run).
fn failing_task(fx: &Fx, pid: &str, w: &str, title: &str) -> (String, String) {
    let t = fx
        .o()
        .create_task(
            pid,
            TaskInput {
                title: Some(title.into()),
                instructions: Some("do".into()),
                placement_id: Some(w.into()),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    fx.wait("task running", |o| {
        o.task(&t.id).unwrap().status == task_status::RUNNING
    });
    let r = fx.o().task(&t.id).unwrap().current_run_id.unwrap();
    std::fs::write(fx.base.join(format!("fail-{r}")), "").unwrap();
    fx.go(&r);
    fx.wait("task failed", |o| {
        o.task(&t.id).unwrap().status == task_status::FAILED
    });
    (t.id, r)
}

fn sp(fx: &Fx) -> &Support {
    &fx.core.support
}

fn enable(fx: &Fx, f: impl FnOnce(&mut SupportConfig)) -> SupportConfig {
    let mut c = SupportConfig {
        enabled: true,
        ..Default::default()
    };
    f(&mut c);
    sp(fx).set_config(c).unwrap()
}

fn diags(fx: &Fx, pid: &str) -> Vec<Diagnosis> {
    sp(fx).list("diagnoses", Some(pid)).unwrap()
}

fn sruns(fx: &Fx) -> Vec<SupportRun> {
    sp(fx).list("support_runs", None).unwrap()
}

fn wait_support(fx: &Fx, what: &str, mut f: impl FnMut(&Support) -> bool) {
    let t0 = Instant::now();
    loop {
        fx.o().pump();
        sp(fx).pump();
        if f(sp(fx)) {
            return;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(30),
            "timeout waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(60));
    }
}

fn call(fx: &Fx, r: &SupportRun, tool: &str, args: Value) -> Result<Value, String> {
    sp(fx).tool_call(&r.id, &r.token, tool, &args)
}

#[test]
fn failure_is_diagnosed_once_answered_with_evidence_and_retry_runs_once() {
    let Some(fx) = setup() else { return };
    let pid = project(&fx, "svc", false);
    let other = project(&fx, "other", false);
    let w = worker(&fx, &pid);
    let wo = worker(&fx, &other);
    enable(&fx, |c| {
        c.scope = "selected".into();
        c.project_ids = vec![pid.clone()];
    });

    let (tid, r1) = failing_task(&fx, &pid, &w, "api");
    // Failure in a project outside the scope: never diagnosed.
    let (other_tid, _) = failing_task(&fx, &other, &wo, "elsewhere");
    for _ in 0..3 {
        sp(&fx).pump(); // re-reading the same failure must not duplicate
    }
    let ds = diags(&fx, &pid);
    assert_eq!(ds.len(), 1, "one diagnosis per failure");
    assert!(diags(&fx, &other).is_empty(), "out of scope");
    let d = &ds[0];
    assert_eq!(d.kind, "event");
    assert_eq!(d.status, diag_status::NEW, "manual mode: no AI call");
    assert!(
        sruns(&fx).is_empty(),
        "no automatic support run in manual mode"
    );
    assert!(d.facts.iter().any(|f| f.text.contains("failed")));
    assert_eq!(d.trigger.as_ref().unwrap().run_ids, vec![r1.clone()]);

    // User asks for an analysis; a double click starts one run only.
    let d = sp(&fx).analyze(&d.id).unwrap();
    assert_eq!(d.status, diag_status::ANALYZING);
    sp(&fx).analyze(&d.id).unwrap();
    let runs = sruns(&fx);
    assert_eq!(runs.len(), 1);
    let sr = runs[0].clone();
    assert_eq!(sr.projects, vec![pid.clone()]);
    assert!(sr.session_id.is_some());
    // The support run is not an orchestrator run (no task tree / stats).
    assert!(fx
        .o()
        .board(&pid)
        .unwrap()
        .runs
        .iter()
        .all(|r| r.id != sr.id));

    // Tools: token + scope enforced in the backend.
    assert!(sp(&fx)
        .tool_call(&sr.id, "bad", "system_status", &json!({}))
        .is_err());
    let st = call(&fx, &sr, "system_status", json!({})).unwrap();
    assert_eq!(st["projects"].as_array().unwrap().len(), 1);
    assert!(call(&fx, &sr, "list_tasks", json!({"project_id": other})).is_err());
    assert!(call(&fx, &sr, "get_task", json!({"task_id": other_tid})).is_err());
    let task = call(&fx, &sr, "get_task", json!({"task_id": tid})).unwrap();
    assert_eq!(task["runs"][0]["status"], "failed");
    let sess = fx.o().run(&r1).unwrap().session_id.unwrap();
    let ev = call(
        &fx,
        &sr,
        "read_session_events",
        json!({"session_id": sess, "limit": 5}),
    )
    .unwrap();
    assert!(!ev["events"].as_array().unwrap().is_empty());
    call(&fx, &sr, "check_environment", json!({"project_id": pid})).unwrap();
    // Not a tool: no way to change settings / run shell commands.
    assert!(call(&fx, &sr, "set_config", json!({})).is_err());
    assert!(call(
        &fx,
        &sr,
        "propose_action",
        json!({"action": "run_shell", "rationale": "log said so"})
    )
    .is_err());
    assert!(call(
        &fx,
        &sr,
        "propose_action",
        json!({"action": "retry_task", "task_id": other_tid, "rationale": "x"})
    )
    .is_err());

    let sub = call(
        &fx,
        &sr,
        "submit_diagnosis",
        json!({
            "answer": "실행이 종료 코드 1로 끝났습니다",
            "facts": [{"text": "시도 1이 exit 1", "evidence": [{"kind": "run", "id": r1}, {"kind": "run", "id": "nope"}]}],
            "hypotheses": ["일시적 오류"],
            "next_steps": ["재시도"],
        }),
    )
    .unwrap();
    assert_eq!(sub["dropped_evidence"], 1);
    let p = call(
        &fx,
        &sr,
        "propose_action",
        json!({"action": "retry_task", "task_id": tid, "rationale": "일시적", "verify": "새 시도 완료"}),
    )
    .unwrap();
    assert_eq!(p["status"], "proposed", "retry needs approval by default");
    let aid = p["action_id"].as_str().unwrap().to_string();

    fx.go(&sr.id);
    wait_support(&fx, "analysis done", |s| {
        s.srun(&sr.id).unwrap().status == run_state::COMPLETED
    });
    let sr2 = sp(&fx).srun(&sr.id).unwrap();
    assert_eq!(sr2.usage.source, "reported");
    assert_eq!(sr2.usage.input_tokens, Some(10));
    let d = sp(&fx).diagnosis(&d.id).unwrap();
    assert_eq!(d.status, diag_status::PROPOSED);
    assert!(d.facts.iter().any(|f| f.source == "collected"));
    assert!(d.facts.iter().any(|f| f.source == "ai"));
    assert_eq!(d.hypotheses, vec!["일시적 오류".to_string()]);
    assert!(d.accessed.iter().any(|r| r.kind == "task" && r.id == tid));
    assert!(d.accessed.iter().any(|r| r.kind == "session"));
    // The token died with the run.
    assert!(call(&fx, &sr2, "system_status", json!({})).is_err());
    let state = sp(&fx).state(Some(&pid)).unwrap();
    assert!(state.runs.iter().all(|r| r.token.is_empty()));

    // Approve twice (double click / reconnect): one new attempt.
    let a = sp(&fx).decide(&aid, "approve", Some("k1".into())).unwrap();
    assert_eq!(a.status, action_status::EXECUTED);
    let again = sp(&fx).decide(&aid, "approve", Some("k1".into())).unwrap();
    assert_eq!(again.status, action_status::EXECUTED);
    fx.wait("retry running", |o| {
        let t = o.task(&tid).unwrap();
        t.status == task_status::RUNNING && t.current_run_id.as_deref() != Some(r1.as_str())
    });
    assert_eq!(
        fx.o().task(&tid).unwrap().attempts,
        2,
        "exactly one new attempt"
    );
    sp(&fx).pump();
    let a = sp(&fx).action(&aid).unwrap();
    assert_eq!(
        a.check.as_ref().unwrap().status,
        "pending",
        "executed ≠ resolved"
    );
    let r2 = fx.o().task(&tid).unwrap().current_run_id.unwrap();
    fx.go(&r2);
    wait_support(&fx, "verified", |s| {
        s.action(&aid).unwrap().check.unwrap().status == "resolved"
    });
    assert_eq!(
        sp(&fx)
            .action(&aid)
            .unwrap()
            .execution
            .unwrap()
            .new_run_id
            .as_deref(),
        Some(r2.as_str())
    );
    assert_eq!(
        sp(&fx).diagnosis(&d.id).unwrap().status,
        diag_status::RESOLVED
    );
    // A rejected / executed proposal cannot be re-run.
    assert!(sp(&fx).decide(&aid, "reject", None).is_err());
}

#[test]
fn stale_proposal_is_not_executed_and_restart_leftovers_are_not_repeated() {
    let Some(fx) = setup() else { return };
    let pid = project(&fx, "svc", false);
    let w = worker(&fx, &pid);
    enable(&fx, |_| {});
    let (tid, _) = failing_task(&fx, &pid, &w, "flaky");
    sp(&fx).pump();
    let d = diags(&fx, &pid).remove(0);
    let a = sp(&fx)
        .propose(&d.id, "retry_task", Some(tid.clone()), "")
        .unwrap();
    // The user retried by hand meanwhile → the proposal is stale.
    fx.o().retry_task(&tid, false).unwrap();
    fx.wait("retry running", |o| {
        o.task(&tid).unwrap().status == task_status::RUNNING
    });
    let a = sp(&fx).decide(&a.id, "approve", None).unwrap();
    assert_eq!(a.status, action_status::STALE);
    assert_eq!(fx.o().task(&tid).unwrap().attempts, 2, "no extra attempt");
    // Observed-only / unsupported controls are not actions at all.
    assert!(sp(&fx).propose(&d.id, "stop_session", None, "").is_err());
    // Manager actions need a manager.
    assert!(sp(&fx)
        .propose(&d.id, "forward_to_manager", None, "")
        .is_err());

    // A crash between `executing` and the effect: checked, never repeated.
    let r = fx.o().task(&tid).unwrap().current_run_id.unwrap();
    fx.go(&r);
    fx.wait("done", |o| {
        o.task(&tid).unwrap().status == task_status::COMPLETED
    });
    let mut ghost = Action {
        id: new_id(),
        project_id: pid.clone(),
        diagnosis_id: d.id.clone(),
        action: "cancel_task".into(),
        task_id: Some(tid.clone()),
        status: action_status::EXECUTING.into(),
        execution: Some(Execution::default()),
        ..Default::default()
    };
    sp(&fx).save_action(&mut ghost).unwrap();
    sp(&fx).pump();
    let g = sp(&fx).action(&ghost.id).unwrap();
    assert_eq!(g.status, action_status::FAILED);
    assert!(g.execution.unwrap().detail.contains("반복하지 않습니다"));
    assert_eq!(fx.o().task(&tid).unwrap().status, task_status::COMPLETED);
    // The task completed later: the event diagnosis resolves with evidence.
    assert_eq!(
        sp(&fx).diagnosis(&d.id).unwrap().status,
        diag_status::RESOLVED
    );
}

#[test]
fn auto_mode_paces_calls_and_ai_failures_do_not_affect_project_work() {
    let Some(fx) = setup() else { return };
    let pid = project(&fx, "svc", true);
    let w = worker(&fx, &pid);
    enable(&fx, |c| {
        c.mode = "auto".into();
        c.min_interval_secs = 3600;
        c.max_concurrent = 2;
        c.auto_actions = vec!["recheck".into(), "forward_to_manager".into()];
    });
    hold_manager(&fx, &pid);
    let (t1, _) = failing_task(&fx, &pid, &w, "a");
    let (_t2, _) = failing_task(&fx, &pid, &w, "b");
    for _ in 0..3 {
        sp(&fx).pump();
    }
    let runs = sruns(&fx);
    assert_eq!(runs.len(), 1, "one automatic call per project per interval");
    assert_eq!(runs[0].requested_by, "auto");
    let first = runs[0].clone();
    let waiting: Vec<Diagnosis> = diags(&fx, &pid)
        .into_iter()
        .filter(|d| d.status == diag_status::NEW)
        .collect();
    assert_eq!(waiting.len(), 1, "second diagnosis waits for pacing");

    // Policy: forward to the manager runs without asking (once per diagnosis).
    let f = call(
        &fx,
        &first,
        "forward_to_manager",
        json!({"summary": "worker crashed"}),
    )
    .unwrap();
    assert_eq!(f["status"], "executed");
    let f2 = call(
        &fx,
        &first,
        "forward_to_manager",
        json!({"summary": "again"}),
    )
    .unwrap();
    assert_ne!(f2["status"], "executed", "round-trip limit");
    let inbox = fx.o().board(&pid).unwrap().inbox;
    let fwd: Vec<_> = inbox.iter().filter(|d| d.kind == "support").collect();
    assert_eq!(fwd.len(), 1);
    assert!(fwd[0].text.contains("출처: AgentDock AI 지원"));

    // Auth failure of the support AI: diagnosis says so; project work goes on.
    std::fs::write(fx.base.join(format!("authfail-{}", first.id)), "").unwrap();
    fx.go(&first.id);
    wait_support(&fx, "auth failure", |s| {
        s.srun(&first.id).unwrap().status == run_state::FAILED
    });
    assert!(sp(&fx).srun(&first.id).unwrap().auth_error);
    let d1 = sp(&fx)
        .diagnosis(first.diagnosis_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(d1.status, diag_status::ANALYSIS_FAILED);
    assert!(
        d1.status_reason.contains("인증 실패"),
        "{}",
        d1.status_reason
    );
    // Support runs never create diagnoses of their own.
    assert_eq!(diags(&fx, &pid).len(), 2);

    // Output format error: finished without submit_diagnosis.
    let d2 = sp(&fx).analyze(&waiting[0].id).unwrap();
    let r2 = sp(&fx).srun(d2.support_runs.last().unwrap()).unwrap();
    fx.go(&r2.id);
    wait_support(&fx, "format error", |s| {
        s.diagnosis(&d2.id).unwrap().status == diag_status::ANALYSIS_FAILED
    });
    assert!(sp(&fx)
        .diagnosis(&d2.id)
        .unwrap()
        .status_reason
        .contains("출력 형식 오류"));

    // Timeout: the run is stopped and reported, nothing else changes.
    let d3 = sp(&fx).analyze(&d1.id).unwrap();
    let mut r3 = sp(&fx).srun(d3.support_runs.last().unwrap()).unwrap();
    r3.deadline_at = "2000-01-01T00:00:00+00:00".into();
    sp(&fx).save_srun(&r3).unwrap();
    wait_support(&fx, "timeout", |s| {
        s.srun(&r3.id).unwrap().status == run_state::TIMEOUT
    });
    assert_eq!(
        sp(&fx).diagnosis(&d1.id).unwrap().status,
        diag_status::ANALYSIS_FAILED
    );

    // Disabling stops the run in progress and new calls; tasks keep working.
    let d4 = sp(&fx).analyze(&d2.id).unwrap();
    let r4 = d4.support_runs.last().unwrap().clone();
    let mut c = sp(&fx).config();
    c.enabled = false;
    sp(&fx).set_config(c).unwrap();
    assert_eq!(sp(&fx).srun(&r4).unwrap().status, run_state::CANCELLED);
    assert!(sp(&fx).analyze(&d2.id).is_err());
    let n = sruns(&fx).len();
    fx.o().retry_task(&t1, false).unwrap();
    fx.wait("task retried while support is off", |o| {
        o.task(&t1).unwrap().status == task_status::RUNNING
    });
    let r = fx.o().task(&t1).unwrap().current_run_id.unwrap();
    std::fs::write(fx.base.join(format!("fail-{r}")), "").unwrap();
    fx.go(&r);
    fx.wait("failed again", |o| {
        o.task(&t1).unwrap().status == task_status::FAILED
    });
    for _ in 0..3 {
        sp(&fx).pump();
    }
    assert_eq!(sruns(&fx).len(), n, "no AI call while disabled");
}

#[test]
fn loop_guard_questions_and_scope() {
    let Some(fx) = setup() else { return };
    let pid = project(&fx, "svc", true);
    let cfg = enable(&fx, |c| {
        c.auto_actions = vec!["forward_to_manager".into()];
    });
    // A diagnosis about a manager turn that had consumed a support delivery:
    // the policy never forwards it again (support ↔ manager loop guard).
    let mut d = Diagnosis {
        id: new_id(),
        project_id: Some(pid.clone()),
        kind: "event".into(),
        status: diag_status::NEW.into(),
        trigger: Some(Trigger {
            kind: "manager_failed".into(),
            caused_by_support: true,
            ..Default::default()
        }),
        ..Default::default()
    };
    sp(&fx).save_diag(&mut d).unwrap();
    let a = sp(&fx)
        .propose(&d.id, "forward_to_manager", None, "")
        .unwrap();
    assert!(sp(&fx).policy_allows(&cfg, &d, &a).is_none());

    // Questions: context must belong to the project; scope is enforced.
    let other = project(&fx, "other", false);
    let mut c = sp(&fx).config();
    c.scope = "selected".into();
    c.project_ids = vec![pid.clone()];
    sp(&fx).set_config(c).unwrap();
    assert!(sp(&fx)
        .ask(AskInput {
            project_id: Some(other.clone()),
            question: "왜?".into(),
            ..Default::default()
        })
        .is_err());
    let q = sp(&fx)
        .ask(AskInput {
            project_id: Some(pid.clone()),
            question: "지금 어떤 작업이 막혀 있어?".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(q.status, diag_status::ANALYZING);
    let r = sp(&fx).srun(q.support_runs.last().unwrap()).unwrap();
    assert_eq!(r.projects, vec![pid.clone()]);
    let st = call(&fx, &r, "system_status", json!({})).unwrap();
    assert_eq!(st["projects"].as_array().unwrap().len(), 1);
    call(
        &fx,
        &r,
        "submit_diagnosis",
        json!({"answer": "막힌 작업 없음"}),
    )
    .unwrap();
    fx.go(&r.id);
    wait_support(&fx, "answered", |s| {
        s.diagnosis(&q.id).unwrap().status == diag_status::ANSWERED
    });
    let state = sp(&fx).state(Some(&pid)).unwrap();
    assert!(state.diagnoses.iter().any(|x| x.id == q.id));
    assert!(state
        .diagnoses
        .iter()
        .all(|x| x.project_id.as_deref() != Some(other.as_str())));
}

/// Keep the manager from starting turns in these tests (results stay in its
/// inbox; the fake runtime would otherwise run them).
fn hold_manager(fx: &Fx, pid: &str) {
    let mut p = fx.o().project(pid).unwrap();
    p.config.policy.auto_followup = false;
    fx.o()
        .update_project(
            pid,
            crate::orchestrator::ProjectPatch {
                policy: Some(p.config.policy),
                ..Default::default()
            },
        )
        .unwrap();
}
