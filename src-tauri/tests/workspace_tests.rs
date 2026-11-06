//! Phase 5 (Workspace Safety) and log export/delete, through the supervisor's
//! RPC dispatcher with real Git and real shell processes.
//! TC-07: two agents in separate worktrees; the original checkout is preserved.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use agentdock_lib::core::AppCore;
use agentdock_lib::rpc::{dispatch, DispatchEnv};
use serde_json::{json, Value};

fn git(dir: &Path, args: &[&str]) {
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

fn shell() -> Value {
    if cfg!(windows) {
        json!({"type": "powershell"})
    } else {
        json!({"type": "posix"})
    }
}

/// Command that writes `file` in the current directory, then waits `secs`.
fn write_then_wait(file: &str, secs: f64) -> String {
    if cfg!(windows) {
        format!(
            "Set-Content -Path '{file}' -Value 'agent'; Start-Sleep -Milliseconds {}",
            (secs * 1000.0) as u64
        )
    } else {
        format!("echo agent > '{file}'; sleep {secs}")
    }
}

struct Env {
    core: Arc<AppCore>,
    env: DispatchEnv,
    base: PathBuf,
}

impl Env {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!("agentdock-ws-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        Env {
            core: Arc::new(AppCore::new(None).unwrap()),
            env: DispatchEnv {
                exe: PathBuf::from("agentdock"),
                claude_settings: base.join("claude-settings.json"),
                data_dir: base.join("data"),
            },
            base,
        }
    }
    fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        dispatch(&self.core, &self.env, method, &params)
    }
    fn ok(&self, method: &str, params: Value) -> Value {
        self.call(method, params.clone())
            .unwrap_or_else(|e| panic!("{method} {params}: {e}"))
    }
    fn wait_ended(&self, id: &str) -> Value {
        let t = Instant::now();
        loop {
            let s = self.ok("get_session", json!({"id": id}));
            if s["live"] == false {
                return s;
            }
            assert!(
                t.elapsed() < Duration::from_secs(30),
                "session {id} did not end"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        self.core.sessions.stop_all();
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

#[test]
fn tc07_two_agents_in_separate_worktrees() {
    if Command::new("git").arg("--version").output().is_err() {
        eprintln!("SKIPPED: git not found");
        return;
    }
    let e = Env::new();
    let repo = e.base.join("app");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.email", "t@example.com"]);
    git(&repo, &["config", "user.name", "t"]);
    std::fs::write(repo.join("main.txt"), "original\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    std::fs::write(repo.join("main.txt"), "original\nuncommitted user edit\n").unwrap();

    let project = e.ok(
        "register_project",
        json!({"name": "app", "path": repo.display().to_string(), "environment": "windows"}),
    );
    let pid = project["id"].as_str().unwrap().to_string();

    let suggested = e.ok(
        "suggest_worktree_path",
        json!({"project_id": pid, "branch": "agent/a"}),
    );
    assert!(suggested.as_str().unwrap().contains("app.worktrees"));
    let wa = e.ok(
        "create_worktree",
        json!({"project_id": pid, "branch": "agent/a"}),
    );
    let wb = e.ok(
        "create_worktree",
        json!({"project_id": pid, "branch": "agent/b", "path": e.base.join("wt-b").display().to_string()}),
    );
    assert!(
        e.call(
            "create_worktree",
            json!({"project_id": pid, "branch": "main"})
        )
        .is_err(),
        "existing branch is refused"
    );
    let (pa, pb) = (
        wa["path"].as_str().unwrap().to_string(),
        wb["path"].as_str().unwrap().to_string(),
    );

    // Two "agents" (Codex adapter sessions) work in their own worktree.
    let start = |cwd: &str, file: &str, secs: f64| {
        e.ok(
            "create_session",
            json!({"spec": {"shell": shell(), "command": write_then_wait(file, secs), "cwd": cwd, "project_id": pid, "adapter": "codex_jsonl"}}),
        )["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let a = start(&pa, "from-a.txt", 3.0);
    let b = start(&pb, "from-b.txt", 3.0);
    std::thread::sleep(Duration::from_millis(600));

    let view = e.ok("project_worktrees", json!({"project_id": pid}));
    let list = view.as_array().unwrap();
    assert_eq!(list.len(), 3);
    assert_eq!(list[0]["is_main"], true);
    assert_eq!(list[0]["changed_files"], 1, "user edit visible");
    let find = |p: &str| {
        list.iter()
            .find(|w| {
                Path::new(w["path"].as_str().unwrap()) == Path::new(p)
                    || w["branch"] == if p == pa { "agent/a" } else { "agent/b" }
            })
            .unwrap()
            .clone()
    };
    let (va, vb) = (find(&pa), find(&pb));
    assert_eq!(va["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(vb["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(va["conflict"], false);
    assert_eq!(list[0]["sessions"].as_array().unwrap().len(), 0);

    // A second agent in worktree A => conflict risk shown.
    let c = start(&pa, "from-c.txt", 1.5);
    let view = e.ok("project_worktrees", json!({"project_id": pid}));
    let va = view
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["branch"] == "agent/a")
        .unwrap()
        .clone();
    assert_eq!(va["sessions"].as_array().unwrap().len(), 2);
    assert_eq!(va["conflict"], true);

    // Removing a worktree in use is refused.
    assert!(e
        .call("remove_worktree", json!({"project_id": pid, "path": pa}))
        .is_err());

    for id in [&a, &b, &c] {
        let s = e.wait_ended(id);
        assert_eq!(s["state"], "COMPLETED", "{s}");
    }
    assert!(Path::new(&pa).join("from-a.txt").is_file());
    assert!(Path::new(&pb).join("from-b.txt").is_file());
    // Original checkout untouched: same branch, same uncommitted edit, no agent files.
    assert_eq!(
        std::fs::read_to_string(repo.join("main.txt"))
            .unwrap()
            .replace("\r\n", "\n"),
        "original\nuncommitted user edit\n"
    );
    assert!(!repo.join("from-a.txt").exists() && !repo.join("from-b.txt").exists());
    let ch = e.ok("git_changes", json!({"path": repo.display().to_string()}));
    assert_eq!(ch["branch"], "main");
    assert_eq!(ch["total"], 1);
    let chb = e.ok("git_changes", json!({"path": pb}));
    assert_eq!(chb["branch"], "agent/b");
    assert_eq!(chb["files"][0]["path"], "from-b.txt");

    // Dirty worktree: not removed. Clean one after commit: removed, branch kept.
    assert!(e
        .call("remove_worktree", json!({"project_id": pid, "path": pb}))
        .is_err());
    git(Path::new(&pb), &["add", "."]);
    git(Path::new(&pb), &["commit", "-q", "-m", "agent b"]);
    e.ok("remove_worktree", json!({"project_id": pid, "path": pb}));
    assert!(!Path::new(&pb).exists());
    assert!(
        e.call(
            "remove_worktree",
            json!({"project_id": pid, "path": repo.display().to_string()})
        )
        .is_err(),
        "main is protected"
    );

    // Export + delete the project's log (PRD 8.3).
    let ex = e.ok("export_events", json!({"project_id": pid}));
    let n = ex["count"].as_u64().unwrap();
    assert!(n >= 9, "3 sessions x (started, process.started, exited)");
    let text = std::fs::read_to_string(ex["path"].as_str().unwrap()).unwrap();
    assert_eq!(text.lines().count() as u64, n);
    for l in text.lines() {
        agentdock_lib::core::event::AgentDockEvent::from_json(l).unwrap();
    }
    assert!(
        e.call("delete_events", json!({"project_id": pid})).is_err(),
        "needs confirm"
    );
    assert_eq!(
        e.ok("delete_events", json!({"project_id": pid, "confirm": true})),
        json!(n)
    );
    assert_eq!(e.ok("list_events", json!({"project_id": pid})), json!([]));
}

/// Observed sessions (e.g. Claude Code) started inside a worktree that lies
/// outside the project folder are still attributed to the project.
#[test]
fn observed_session_in_worktree_maps_to_project() {
    if Command::new("git").arg("--version").output().is_err() {
        return;
    }
    let e = Env::new();
    let repo = e.base.join("svc");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(
        &repo,
        &[
            "-c",
            "user.email=t@e",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "i",
        ],
    );
    let pid = e.ok(
        "register_project",
        json!({"name": "svc", "path": repo.display().to_string(), "environment": "windows"}),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();
    let wt = e.ok(
        "create_worktree",
        json!({"project_id": pid, "branch": "claude/x"}),
    );
    let cwd = format!("{}/src", wt["path"].as_str().unwrap());
    e.ok(
        "ingest_hook",
        json!({"source": "claude", "payload": {"hook_event_name": "SessionStart", "session_id": "wt-1", "cwd": cwd, "source": "startup"}}),
    );
    let s = e.ok("get_session", json!({"id": "claude-wt-1"}));
    assert_eq!(s["project_id"], json!(pid));
}
