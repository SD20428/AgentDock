//! Orchestration flow against real processes and a real Git repository. The
//! runtime is a small shell script that speaks Claude Code's stream-json
//! (`AGENTDOCK_CLAUDE_BIN`); the MCP calls the model would make are issued
//! through `tool_call` with the run's token, exactly as `agentdock mcp`
//! forwards them.

use super::*;
use crate::core::AppCore;
use std::process::Command;
use std::time::Instant;

fn sh(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

/// The fake runtime is selected through process-wide environment variables:
/// these tests run one at a time.
pub(crate) static SERIAL: Mutex<()> = Mutex::new(());

pub(crate) struct Fx {
    _serial: std::sync::MutexGuard<'static, ()>,
    pub(crate) core: AppCore,
    pub(crate) base: PathBuf,
    pub(crate) repo: PathBuf,
}

impl Fx {
    pub(crate) fn o(&self) -> &Orchestrator {
        &self.core.orchestrator
    }

    pub(crate) fn go(&self, run_id: &str) {
        std::fs::write(self.base.join(format!("go-{run_id}")), "").unwrap();
    }

    pub(crate) fn wait(&self, what: &str, mut f: impl FnMut(&Orchestrator) -> bool) {
        let t0 = Instant::now();
        loop {
            self.o().pump();
            if f(self.o()) {
                return;
            }
            assert!(
                t0.elapsed() < Duration::from_secs(30),
                "timeout waiting for {what}"
            );
            std::thread::sleep(Duration::from_millis(60));
        }
    }

    fn runs(&self, pid: &str) -> Vec<Run> {
        self.o().list("runs", Some(pid)).unwrap()
    }
}

const FAKE: &str = r#"#!/bin/sh
cat > /dev/null
echo "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"sess-$AGENTDOCK_RUN_ID\"}"
i=0
while [ ! -f "$FAKE_DIR/go-$AGENTDOCK_RUN_ID" ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i+1)); done
if [ -f .git ]; then echo "work" > "out-$AGENTDOCK_RUN_ID.txt"; fi
if [ -f "$FAKE_DIR/authfail-$AGENTDOCK_RUN_ID" ]; then
  echo '{"type":"result","subtype":"success","is_error":true,"result":"Invalid API key · Please run /login"}'
  exit 1
fi
if [ -f "$FAKE_DIR/fail-$AGENTDOCK_RUN_ID" ]; then
  echo '{"type":"result","subtype":"error_during_execution","is_error":true,"result":"boom"}'
  exit 1
fi
echo "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"done $AGENTDOCK_RUN_ID\",\"session_id\":\"sess-$AGENTDOCK_RUN_ID\",\"total_cost_usd\":0.01,\"usage\":{\"input_tokens\":10,\"output_tokens\":5}}"
"#;

pub(crate) fn setup() -> Option<Fx> {
    let serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    if !cfg!(unix) || Command::new("git").arg("--version").output().is_err() {
        eprintln!("SKIPPED: needs unix + git");
        return None;
    }
    let base = std::env::temp_dir().join(format!("agentdock-orch-{}", uuid::Uuid::new_v4()));
    let repo = base.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    sh(&repo, &["init", "-q", "-b", "main"]);
    sh(&repo, &["config", "user.email", "t@example.com"]);
    sh(&repo, &["config", "user.name", "t"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    sh(&repo, &["add", "."]);
    sh(&repo, &["commit", "-q", "-m", "init"]);
    let fake = base.join("fake-claude");
    std::fs::write(&fake, FAKE).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // SAFETY: test-only process environment; the orchestrator tests are the
    // only users of these variables.
    unsafe {
        std::env::set_var("AGENTDOCK_CLAUDE_BIN", &fake);
        std::env::set_var("FAKE_DIR", &base);
    }
    let core = AppCore::new(None).unwrap();
    core.orchestrator.set_env(OrchEnv {
        exe: PathBuf::from("/bin/true"),
        data_dir: base.join("data"),
    });
    core.support.set_env(OrchEnv {
        exe: PathBuf::from("/bin/true"),
        data_dir: base.join("data"),
    });
    Some(Fx {
        _serial: serial,
        core,
        base,
        repo,
    })
}

#[test]
fn manager_delegates_children_run_isolated_and_results_flow_back() {
    let Some(fx) = setup() else { return };
    let o = fx.o();
    let out = fx
        .core
        .orchestrator
        .clone()
        .create_project(
            CreateProjectInput {
                name: "svc".into(),
                path: fx.repo.display().to_string(),
                environment: Some("windows".into()),
                repo_mode: "existing".into(),
                manager: Some(PlacementInput {
                    name: Some("PM".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            &fx.core.workspace,
        )
        .unwrap();
    let pid = out["project"]["id"].as_str().unwrap().to_string();
    let mut proj = o.project(&pid).unwrap();
    assert!(proj.config.manager_placement_id.is_some());
    assert_eq!(proj.config.repo_mode, "existing");

    // A worker placed from a library definition.
    let asset = crate::assets::AssetLibrary::new(&fx.core.storage)
        .create(crate::assets::AssetInput {
            kind: Some("agent".into()),
            name: Some("backend".into()),
            runtime: Some("claude_code".into()),
            content: Some("You build APIs. v1".into()),
            ..Default::default()
        })
        .unwrap();
    let worker = o
        .create_placement(
            &pid,
            PlacementInput {
                asset_id: Some(asset.asset.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(worker.name, "backend");
    assert!(o
        .create_placement(
            &pid,
            PlacementInput {
                runtime: Some("generic".into()),
                ..Default::default()
            }
        )
        .is_err());

    // Opening the board / pumping without input starts nothing.
    o.pump();
    assert!(fx.runs(&pid).is_empty(), "no process without user input");

    o.send_message(&pid, "API와 테스트를 만들어", "테스트 통과", "")
        .unwrap();
    fx.wait("manager turn", |o| {
        o.list::<Run>("runs", Some(&pid))
            .unwrap()
            .iter()
            .any(|r| r.status == run_status::RUNNING)
    });
    let turn = fx
        .runs(&pid)
        .into_iter()
        .find(|r| r.kind == "manager_turn")
        .unwrap();
    assert_eq!(turn.consumed.len(), 1);
    assert!(turn.prompt.contains("API와 테스트를 만들어"));
    let tok = turn.token.clone();
    assert!(
        o.board(&pid)
            .unwrap()
            .runs
            .iter()
            .all(|r| r.token.is_empty()),
        "token never sent to the UI"
    );

    // Structured delegation through the tool interface.
    assert!(o
        .tool_call(&turn.id, "wrong", "list_assignees", &json!({}))
        .is_err());
    let a = o
        .tool_call(&turn.id, &tok, "list_assignees", &json!({}))
        .unwrap();
    assert_eq!(a["assignees"][0]["name"], "backend");
    let ta = o
        .tool_call(
            &turn.id,
            &tok,
            "delegate_task",
            &json!({"title": "API", "instructions": "make api", "assignee": worker.id}),
        )
        .unwrap();
    let ta_id = ta["task_id"].as_str().unwrap().to_string();
    let dup = o
        .tool_call(
            &turn.id,
            &tok,
            "delegate_task",
            &json!({"title": "API", "instructions": "make api", "assignee": worker.id}),
        )
        .unwrap();
    assert_eq!(dup["task_id"], ta["task_id"], "duplicate call = same task");
    let tb = o
        .tool_call(
            &turn.id,
            &tok,
            "delegate_task",
            &json!({"title": "UI", "instructions": "make ui", "assignee": "backend"}),
        )
        .unwrap();
    let tb_id = tb["task_id"].as_str().unwrap().to_string();
    let tc = o
        .tool_call(&turn.id, &tok, "delegate_task", &json!({"title": "Verify", "instructions": "test", "depends_on": [ta_id], "parent_task_id": ta_id}))
        .unwrap();
    let tc_id = tc["task_id"].as_str().unwrap().to_string();
    assert!(
        o.set_dependencies(&ta_id, vec![tc_id.clone()]).is_err(),
        "cycle refused"
    );
    o.tool_call(
        &turn.id,
        &tok,
        "report_plan",
        &json!({"steps": ["API", "UI", "Verify"]}),
    )
    .unwrap();
    assert!(
        o.tool_call(
            &turn.id,
            &tok,
            "report_result",
            &json!({"summary": "x", "outcome": "success"})
        )
        .is_err(),
        "manager-only tools"
    );

    // Tasks wait for the turn? No: they start right away within the limits.
    fx.wait("two tasks running", |o| {
        o.list::<Task>("tasks", Some(&pid))
            .unwrap()
            .iter()
            .filter(|t| t.status == task_status::RUNNING)
            .count()
            == 2
    });
    let tasks: Vec<Task> = o.list("tasks", Some(&pid)).unwrap();
    let t_a = tasks.iter().find(|t| t.id == ta_id).unwrap().clone();
    let t_b = tasks.iter().find(|t| t.id == tb_id).unwrap().clone();
    let t_c = tasks.iter().find(|t| t.id == tc_id).unwrap().clone();
    assert_eq!(t_c.status, task_status::PENDING, "dependency not done");
    assert_eq!(t_c.depth, 2);
    assert_ne!(
        t_a.worktree_path, t_b.worktree_path,
        "each task has its own worktree"
    );
    assert!(t_a.branch.as_deref().unwrap().starts_with("agentdock/"));
    let generic = o.placement(t_c.placement_id.as_deref().unwrap()).unwrap();
    assert!(generic.generic, "no assignee → generic worker");

    // Worker reports; its token cannot use manager tools.
    let run_a = o.run(t_a.current_run_id.as_deref().unwrap()).unwrap();
    assert_eq!(run_a.snapshot.definition, "You build APIs. v1");
    assert!(o
        .tool_call(
            &run_a.id,
            &run_a.token,
            "retry_task",
            &json!({"task_id": ta_id})
        )
        .is_err());
    o.tool_call(
        &run_a.id,
        &run_a.token,
        "report_result",
        &json!({"summary": "API done", "outcome": "success", "verification": [{"command": "cargo test", "result": "ok", "passed": true}]}),
    )
    .unwrap();
    // Library edits after the run do not change its record.
    crate::assets::AssetLibrary::new(&fx.core.storage)
        .update(
            &asset.asset.id,
            crate::assets::AssetInput {
                content: Some("v2".into()),
                ..Default::default()
            },
        )
        .unwrap();
    fx.go(&run_a.id);
    fx.go(t_b.current_run_id.as_deref().unwrap());
    // The manager turn ends too.
    fx.go(&turn.id);
    fx.wait("A and B done", |o| {
        let ts: Vec<Task> = o.list("tasks", Some(&pid)).unwrap();
        [&ta_id, &tb_id]
            .iter()
            .all(|id| ts.iter().find(|t| &&t.id == id).unwrap().status == task_status::COMPLETED)
    });
    let run_a = o.run(&run_a.id).unwrap();
    assert_eq!(
        run_a.snapshot.definition, "You build APIs. v1",
        "snapshot kept"
    );
    let res = run_a.result.clone().unwrap();
    assert!(res.reported);
    let files: Vec<&str> = res
        .collected
        .changed_files
        .iter()
        .map(|f| f.path.as_str())
        .collect();
    assert!(
        files.contains(&format!("out-{}.txt", run_a.id).as_str()),
        "{files:?}"
    );
    let run_b_id = t_b.current_run_id.clone().unwrap();
    assert!(
        !files.iter().any(|f| f.contains(&run_b_id)),
        "B's file not in A's result"
    );
    assert!(
        !fx.repo.join(format!("out-{}.txt", run_a.id)).exists(),
        "main checkout untouched"
    );

    // Manager turn finished; its conversation id is kept for --resume.
    fx.wait("manager turn finished", |o| {
        o.run(&turn.id).unwrap().status == run_status::COMPLETED
    });
    assert_eq!(
        o.placement(&turn.placement_id)
            .unwrap()
            .runtime_session_id
            .as_deref(),
        Some(format!("sess-{}", turn.id).as_str())
    );

    // C starts after A; follow-up waits for the batch (C running).
    fx.wait("C running", |o| {
        o.task(&tc_id).unwrap().status == task_status::RUNNING
    });
    let t_c = o.task(&tc_id).unwrap();
    assert!(
        fx.runs(&pid)
            .iter()
            .filter(|r| r.kind == "manager_turn")
            .count()
            == 1,
        "batched"
    );
    let run_c = o.run(t_c.current_run_id.as_deref().unwrap()).unwrap();
    // Worker at depth 2 = max depth: no deeper delegation.
    assert!(o
        .tool_call(
            &run_c.id,
            &run_c.token,
            "delegate_task",
            &json!({"title": "deeper", "instructions": "x"})
        )
        .unwrap_err()
        .contains("깊이"));
    fx.go(&run_c.id);
    fx.wait("follow-up turn", |o| {
        o.list::<Run>("runs", Some(&pid))
            .unwrap()
            .iter()
            .filter(|r| r.kind == "manager_turn")
            .count()
            == 2
    });
    let follow = fx
        .runs(&pid)
        .into_iter()
        .rfind(|r| r.kind == "manager_turn")
        .unwrap();
    assert_eq!(
        follow.consumed.len(),
        3,
        "three results in one turn: {:?}",
        follow.consumed
    );
    assert_eq!(
        follow.resumed_from.as_deref(),
        Some(format!("sess-{}", turn.id).as_str())
    );
    assert!(follow.prompt.contains("API done"), "AI report delivered");
    assert!(
        follow.prompt.contains("[AgentDock 수집]"),
        "collected facts delivered"
    );
    for d in &follow.consumed {
        assert!(
            !fx.core.storage.claim_delivery(d, "other").unwrap(),
            "consumed exactly once"
        );
    }
    proj = o.project(&pid).unwrap();
    assert_eq!(proj.config.auto_turns, 1);
    fx.go(&follow.id);
    fx.wait("follow-up finished", |o| {
        o.run(&follow.id).unwrap().status == run_status::COMPLETED
    });
    o.pump();
    assert_eq!(
        fx.runs(&pid)
            .iter()
            .filter(|r| r.kind == "manager_turn")
            .count(),
        2,
        "no turn without new input"
    );
    assert!(o
        .board(&pid)
        .unwrap()
        .inbox
        .iter()
        .all(|d| d.consumed_by.is_some()));
    let _ = std::fs::remove_dir_all(&fx.base);
}

#[test]
fn failure_retry_cancel_and_recovery() {
    let Some(fx) = setup() else { return };
    let o = fx.o();
    let out = fx
        .core
        .orchestrator
        .clone()
        .create_project(
            CreateProjectInput {
                name: "p2".into(),
                path: fx.repo.display().to_string(),
                repo_mode: "existing".into(),
                ..Default::default()
            },
            &fx.core.workspace,
        )
        .unwrap();
    let pid = out["project"]["id"].as_str().unwrap().to_string();
    let w = o
        .create_placement(
            &pid,
            PlacementInput {
                name: Some("w".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(o.send_message(&pid, "x", "", "").is_err(), "no manager yet");

    // User-assigned task (same model as delegation), with a dependent task.
    let t1 = o
        .create_task(
            &pid,
            TaskInput {
                title: Some("t1".into()),
                instructions: Some("do".into()),
                placement_id: Some(w.id.clone()),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let t2 = o
        .create_task(
            &pid,
            TaskInput {
                title: Some("t2".into()),
                instructions: Some("do".into()),
                placement_id: Some(w.id.clone()),
                depends_on: Some(vec![t1.id.clone()]),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    fx.wait("t1 running", |o| {
        o.task(&t1.id).unwrap().status == task_status::RUNNING
    });
    let r1 = o.task(&t1.id).unwrap().current_run_id.unwrap();
    std::fs::write(fx.base.join(format!("fail-{r1}")), "").unwrap();
    fx.go(&r1);
    fx.wait("t1 failed", |o| {
        o.task(&t1.id).unwrap().status == task_status::FAILED
    });
    fx.wait("t2 blocked", |o| {
        o.task(&t2.id).unwrap().status == task_status::BLOCKED
    });
    assert!(o
        .task(&t2.id)
        .unwrap()
        .status_reason
        .contains("자동으로 진행하지 않습니다"));
    assert_eq!(o.run(&r1).unwrap().status, run_status::FAILED);
    assert!(
        o.board(&pid)
            .unwrap()
            .inbox
            .iter()
            .any(|d| d.id == format!("result:{r1}")),
        "failure delivered"
    );

    // Retry = new run linked to the failed one, same worktree.
    let wt = o.task(&t1.id).unwrap().worktree_path.clone();
    o.retry_task(&t1.id, false).unwrap();
    fx.wait("t1 retry running", |o| {
        o.task(&t1.id).unwrap().current_run_id.as_deref() != Some(r1.as_str())
            && o.task(&t1.id).unwrap().status == task_status::RUNNING
    });
    let t1x = o.task(&t1.id).unwrap();
    let r2 = o.run(t1x.current_run_id.as_deref().unwrap()).unwrap();
    assert_eq!(r2.previous_run_id.as_deref(), Some(r1.as_str()));
    assert_eq!(r2.attempt, 2);
    assert_eq!(t1x.worktree_path, wt);
    assert!(
        o.retry_task(&t1.id, false).is_err(),
        "no duplicate run while active"
    );
    fx.go(&r2.id);
    fx.wait("t2 runs after retry succeeded", |o| {
        o.task(&t2.id).unwrap().status == task_status::RUNNING
    });

    // Cancel with a child: policy "cancel" applies to it; the run is stopped.
    let t3 = o
        .create_task(
            &pid,
            TaskInput {
                title: Some("child".into()),
                instructions: Some("x".into()),
                parent_task_id: Some(t2.id.clone()),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let rep = o.cancel_task(&t2.id, "사용자가 취소").unwrap();
    assert_eq!(rep.cancelled.len(), 2, "{rep:?}");
    assert_eq!(rep.stopped_runs.len(), 1);
    assert_eq!(o.task(&t3.id).unwrap().status, task_status::CANCELLED);
    let r_t2 = o.task(&t2.id).unwrap().current_run_id.unwrap();
    fx.wait("t2 run cancelled", |o| {
        o.run(&r_t2).unwrap().status == run_status::CANCELLED
    });
    assert_eq!(o.task(&t2.id).unwrap().status, task_status::CANCELLED);

    // A run whose session is gone (e.g. supervisor restarted): unknown, not re-run.
    let mut lost = Run {
        id: new_id(),
        project_id: pid.clone(),
        kind: "task".into(),
        task_id: Some(t1.id.clone()),
        placement_id: w.id.clone(),
        session_id: Some("gone".into()),
        status: run_status::RUNNING.into(),
        ..Default::default()
    };
    o.save_run(&lost).unwrap();
    o.pump();
    lost = o.run(&lost.id).unwrap();
    assert_eq!(lost.status, run_status::UNKNOWN);

    // Manager policy: approval required.
    o.set_manager(&pid, PlacementInput::default(), false)
        .unwrap();
    let mut p = o.project(&pid).unwrap();
    p.config.policy.auto_delegate = "approve".into();
    o.update_project(
        &pid,
        ProjectPatch {
            policy: Some(p.config.policy.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    o.send_message(&pid, "goal", "", "").unwrap();
    fx.wait("turn", |o| {
        o.list::<Run>("runs", Some(&pid))
            .unwrap()
            .iter()
            .any(|r| r.kind == "manager_turn" && r.status == run_status::RUNNING)
    });
    let turn = fx
        .runs(&pid)
        .into_iter()
        .find(|r| r.kind == "manager_turn")
        .unwrap();
    let t = o
        .tool_call(
            &turn.id,
            &turn.token,
            "delegate_task",
            &json!({"title": "needs ok", "instructions": "x"}),
        )
        .unwrap();
    assert_eq!(t["status"], task_status::NEEDS_APPROVAL);
    let q = o
        .tool_call(
            &turn.id,
            &turn.token,
            "ask_user",
            &json!({"question": "어느 DB?"}),
        )
        .unwrap();
    // Replacing the manager while its turn runs: the turn continues.
    let (_, note) = o
        .set_manager(
            &pid,
            PlacementInput {
                name: Some("PM2".into()),
                ..Default::default()
            },
            false,
        )
        .unwrap();
    assert!(note.contains("끝까지"), "{note}");
    fx.go(&turn.id);
    fx.wait("turn done", |o| {
        o.run(&turn.id).unwrap().status == run_status::COMPLETED
    });
    assert!(
        o.project(&pid).unwrap().config.manager_hold.is_some(),
        "question holds the manager"
    );
    o.answer_question(&turn.id, q["question_id"].as_str().unwrap(), "SQLite")
        .unwrap();
    fx.wait("answer turn", |o| {
        o.list::<Run>("runs", Some(&pid))
            .unwrap()
            .iter()
            .filter(|r| r.kind == "manager_turn")
            .count()
            == 2
    });
    let t2nd = fx
        .runs(&pid)
        .into_iter()
        .rfind(|r| r.kind == "manager_turn")
        .unwrap();
    assert!(t2nd.prompt.contains("SQLite"));
    assert_ne!(
        t2nd.placement_id, turn.placement_id,
        "new manager handles later turns"
    );
    // After the turn ends, its token no longer works.
    fx.go(&t2nd.id);
    fx.wait("answer turn done", |o| {
        !run_status::is_active(&o.run(&t2nd.id).unwrap().status)
    });
    assert!(o
        .tool_call(&t2nd.id, &t2nd.token, "list_tasks", &json!({}))
        .is_err());
    let _ = std::fs::remove_dir_all(&fx.base);
}
