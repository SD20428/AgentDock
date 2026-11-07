//! Phase 4: training CSV log and TensorBoard event log followed by a managed
//! session (real Python process writing the log). Runs on Windows
//! (PowerShell + `py`) and Linux/macOS (POSIX shell + `python3`).

mod common;

use std::path::PathBuf;
use std::time::Duration;

use agentdock_lib::adapters::shell::ShellKind;
use agentdock_lib::core::process::program_on_path;
use agentdock_lib::core::session::SessionSpec;
use agentdock_lib::core::state::SessionState;
use common::*;

const T: Duration = Duration::from_secs(60);

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("agentdock-{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Spec running `src-tauri/tests/support/training_log_writer.py <args>` in the platform shell.
fn writer_spec(args: &str) -> Option<SessionSpec> {
    let script = root().join("src-tauri/tests/support/training_log_writer.py");
    if cfg!(windows) {
        if !program_on_path("py") {
            return None;
        }
        Some(spec(
            ShellKind::Powershell,
            &format!("& py '{}' {args}", script.display()),
        ))
    } else {
        if !program_on_path("python3") {
            return None;
        }
        Some(spec(
            ShellKind::Posix,
            &format!("python3 '{}' {args}", script.display()),
        ))
    }
}

#[test]
fn training_csv_log_follow() {
    let dir = tmp("csv");
    let log = dir.join("train.csv");
    // Existing log from an earlier run: its header is reused, its rows are not replayed.
    std::fs::write(
        &log,
        "epoch,total_epochs,train_loss,val_loss,train_acc,lr\n99,100,0.1,0.1,0.9,0.001\n",
    )
    .unwrap();
    let Some(base) = writer_spec(&format!(
        "--format csv --log '{}' --epochs 8 --delay 0.15",
        log.display()
    )) else {
        eprintln!("SKIPPED: python not found");
        return;
    };
    let h = harness();
    let s = h
        .mgr
        .create_session(SessionSpec {
            log_file: Some(log.display().to_string()),
            ..base
        })
        .unwrap();
    assert_eq!(
        s.adapter.as_deref(),
        Some("training_csv"),
        "format from .csv"
    );
    assert_eq!(s.agent.as_deref(), Some("training"));
    assert_eq!(s.io_mode, "pipe");

    let mid = wait_for(&h.mgr, &s.id, T, |s| {
        s.progress.is_some_and(|p| p > 0.2 && p < 0.9)
    });
    assert_eq!(mid.state, SessionState::Running);
    let done = wait_terminal(&h.mgr, &s.id, T);
    assert_eq!(done.state, SessionState::Completed, "{:?}", done.error);
    assert_eq!(done.progress, Some(1.0), "epoch 8/8 from the CSV");
    let tr = done.training.expect("training info");
    assert_eq!(tr.epoch, Some(8.0));
    assert!(tr.loss.is_some() && tr.val_loss.is_some() && tr.accuracy.is_some());
    assert_eq!(
        tr.status, "ended_unconfirmed",
        "a CSV log has no completion record; process exit is not training success"
    );
    let hist = h.mgr.training_metrics(&s.id);
    assert_eq!(
        hist.len(),
        8,
        "old row skipped, stdout lines not parsed as CSV"
    );
    assert_eq!(done.adapter_errors, 0);
    assert!(
        done.last_activity.is_some(),
        "stdout still shown as activity"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tensorboard_log_dir_follow() {
    let dir = tmp("tb");
    let Some(base) = writer_spec(&format!(
        "--format tensorboard --log '{}' --epochs 6 --delay 0.15",
        dir.join("run1").display()
    )) else {
        eprintln!("SKIPPED: python not found");
        return;
    };
    let h = harness();
    let s = h
        .mgr
        .create_session(SessionSpec {
            log_file: Some(dir.display().to_string()),
            ..base
        })
        .unwrap();
    assert_eq!(
        s.adapter.as_deref(),
        Some("training_tensorboard"),
        "folder => TensorBoard"
    );
    let done = wait_terminal(&h.mgr, &s.id, T);
    assert_eq!(done.state, SessionState::Completed, "{:?}", done.error);
    let tr = done
        .training
        .expect("training info from TensorBoard scalars");
    assert_eq!(tr.epoch, Some(6.0));
    assert_eq!(tr.step, Some(6.0));
    assert!(tr.loss.is_some() && tr.val_loss.is_some() && tr.accuracy.is_some());
    assert!(
        done.progress.is_none(),
        "TensorBoard has no total epochs => no percentage"
    );
    let hist = h.mgr.training_metrics(&s.id);
    assert_eq!(hist.len(), 6, "one point per step");
    assert!(hist.windows(2).all(|w| w[0].step < w[1].step));
    assert_eq!(done.adapter_errors, 0);
    let events = h.storage.list_events(Some(&s.id), None, 100).unwrap();
    assert!(events.iter().any(|e| e.source == "tensorboard"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// "로그가 없는 경우 UNKNOWN": a training session whose log never appears shows
/// no training data and no progress; only the process state is known.
#[test]
fn training_without_log_shows_no_progress() {
    let dir = tmp("nolog");
    let cmd = if cfg!(windows) {
        "Start-Sleep -Milliseconds 300"
    } else {
        "sleep 0.3"
    };
    let shell = if cfg!(windows) {
        ShellKind::Powershell
    } else {
        ShellKind::Posix
    };
    let h = harness();
    let s = h
        .mgr
        .create_session(SessionSpec {
            log_file: Some(dir.join("never.csv").display().to_string()),
            ..spec(shell, cmd)
        })
        .unwrap();
    let done = wait_terminal(&h.mgr, &s.id, T);
    assert_eq!(done.state, SessionState::Completed);
    assert!(done.training.is_none());
    assert!(done.progress.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn log_spec_validation() {
    let h = harness();
    let shell = if cfg!(windows) {
        ShellKind::Powershell
    } else {
        ShellKind::Posix
    };
    let dir = tmp("val");
    let bad = |f: &dyn Fn(SessionSpec) -> SessionSpec| {
        h.mgr
            .create_session(f(spec(shell.clone(), "echo x")))
            .is_err()
    };
    assert!(
        bad(&|s| SessionSpec {
            adapter: Some("training_tensorboard".into()),
            ..s
        }),
        "TB needs a log"
    );
    assert!(
        bad(&|s| SessionSpec {
            log_file: Some(dir.display().to_string()),
            log_format: Some("csv".into()),
            ..s
        }),
        "CSV can't be a folder"
    );
    assert!(
        bad(&|s| SessionSpec {
            log_file: Some("a.csv".into()),
            adapter: Some("codex_jsonl".into()),
            log_format: Some("csv".into()),
            ..s
        }),
        "adapter/format mismatch"
    );
    assert!(
        bad(&|s| SessionSpec {
            log_file: Some("a.log".into()),
            log_format: Some("xml".into()),
            ..s
        }),
        "unknown format"
    );
    assert!(
        bad(&|s| SessionSpec {
            log_file: Some("a".into()),
            jsonl_file: Some("b".into()),
            ..s
        }),
        "both fields"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Real PyTorch `torch.utils.tensorboard.SummaryWriter` (not a fixture). Needs a
/// Python with torch + tensorboard in `AGENTDOCK_TORCH_PYTHON`; skipped otherwise.
#[cfg(unix)]
#[test]
fn real_pytorch_summarywriter_log_follow() {
    let Ok(py) = std::env::var("AGENTDOCK_TORCH_PYTHON") else {
        eprintln!("SKIPPED: set AGENTDOCK_TORCH_PYTHON to a python with torch");
        return;
    };
    let dir = tmp("torch-tb");
    let script = dir.join("train.py");
    std::fs::write(
        &script,
        r#"
import sys, time, torch
from torch.utils.tensorboard import SummaryWriter
w = SummaryWriter(log_dir=sys.argv[1])
model = torch.nn.Linear(4, 1)
opt = torch.optim.SGD(model.parameters(), lr=0.1)
x, y = torch.randn(64, 4), torch.randn(64, 1)
for epoch in range(1, 7):
    opt.zero_grad()
    loss = torch.nn.functional.mse_loss(model(x), y)
    loss.backward()
    opt.step()
    w.add_scalar("Loss/train", loss.item(), epoch)
    w.add_scalar("Loss/val", loss.item() * 1.1, epoch)
    w.add_scalar("Accuracy/train", 1.0 / (1.0 + loss.item()), epoch)
    w.flush()
    time.sleep(0.2)
w.close()
print("torch", torch.__version__)
"#,
    )
    .unwrap();
    let logs = dir.join("runs");
    let h = harness();
    let s = h
        .mgr
        .create_session(SessionSpec {
            log_file: Some(logs.display().to_string()),
            log_format: Some("tensorboard".into()),
            ..spec(
                ShellKind::Posix,
                &format!(
                    "'{py}' '{}' '{}'",
                    script.display(),
                    logs.join("exp1").display()
                ),
            )
        })
        .unwrap();
    let done = wait_terminal(&h.mgr, &s.id, Duration::from_secs(180));
    assert_eq!(
        done.state,
        SessionState::Completed,
        "{:?}\n{}",
        done.error,
        h.mgr.output_text(&s.id).unwrap_or_default()
    );
    let tr = done
        .training
        .expect("training info from real SummaryWriter");
    assert_eq!(tr.step, Some(6.0));
    assert!(
        tr.loss.is_some() && tr.val_loss.is_some() && tr.accuracy.is_some(),
        "{tr:?}"
    );
    assert!(done.progress.is_none(), "no totals => no percentage");
    let hist = h.mgr.training_metrics(&s.id);
    assert_eq!(hist.len(), 6, "{hist:?}");
    assert_eq!(done.adapter_errors, 0);
    eprintln!("{}", h.mgr.output_text(&s.id).unwrap_or_default().trim());
    let _ = std::fs::remove_dir_all(&dir);
}
