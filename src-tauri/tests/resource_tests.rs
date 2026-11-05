//! Test 6 — Resource monitoring: real system values, and per-session values
//! reported separately from system totals.

#![cfg(windows)]

mod common;

use std::time::Duration;

use agentdock_lib::core::resource::ResourceMonitor;
use common::*;

#[test]
fn t6_system_and_session_resources() {
    let h = harness();
    let s = h
        .mgr
        .create_session(ps("Write-Output 'res'; Start-Sleep -Seconds 5"))
        .unwrap();
    wait_for(&h.mgr, &s.id, Duration::from_secs(30), |s| {
        s.last_activity.as_deref() == Some("res")
    });

    let mon = ResourceMonitor::new();
    std::thread::sleep(Duration::from_millis(500));
    let sample = mon.sample(&h.mgr.live_pids());
    assert!(sample.cpu_count > 0);
    assert!(sample.memory_total_bytes > 0);
    assert!(sample.memory_used_bytes > 0 && sample.memory_used_bytes <= sample.memory_total_bytes);
    assert!((0.0..=100.0).contains(&sample.cpu_percent));
    let app = sample.app.as_ref().expect("own process measured");
    assert_eq!(app.pid, std::process::id());

    let su = sample
        .sessions
        .iter()
        .find(|u| u.session_id == s.id)
        .expect("session usage reported");
    assert_eq!(Some(su.root_pid), h.mgr.snapshot(&s.id).unwrap().pid);
    assert!(su.process_count >= 1);
    assert!(su.memory_bytes > 0);
    assert!(
        su.memory_bytes < sample.memory_used_bytes,
        "session value is separate from the system total"
    );
    assert!(!sample.top_processes.is_empty());

    h.mgr.stop(&s.id).unwrap();
    wait_terminal(&h.mgr, &s.id, Duration::from_secs(20));
    let after = mon.sample(&h.mgr.live_pids());
    assert!(
        after.sessions.iter().all(|u| u.session_id != s.id),
        "finished sessions are not measured"
    );
}
