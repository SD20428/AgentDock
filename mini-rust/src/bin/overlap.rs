//! overlap — 작업들이 바꾼 파일 목록에서 "같은 파일을 둘 이상의 작업이 바꿨는지" 찾는다.
//! (C 버전 overlap.c 를 옮긴 것. 해시 셋은 직접 구현한 agentdock_mini::hashset 을 쓴다.)
//!
//! 입력(표준 입력):
//!   @task t1
//!   src/app.py
//!   README.md
//!   @task t3
//!   src/app.py
//!
//! 출력(JSON Lines):
//!   {"path":"src/app.py","tasks":["t1","t3"]}
//!   {"type":"summary","files":2,"conflicts":1}
//!
//! 해시 셋의 각 항목(파일 경로)에 "그 파일을 바꾼 작업 번호 목록"을 붙여 둔다.
//! 같은 작업 ID가 입력에 여러 번 나오면 하나의 작업으로 합친다(작업 ID → 번호도 해시 셋으로 찾는다).
use std::io::{BufRead, Write};

use agentdock_mini::hashset::HashSet;

/// 앞뒤 공백과 줄바꿈을 지운다(C 버전 trim 과 같다: 앞은 공백·탭, 뒤는 줄바꿈·공백·탭).
fn trim(s: &str) -> &str {
    s.trim_start_matches([' ', '\t']).trim_end_matches(['\n', '\r', ' ', '\t'])
}

fn main() {
    let mut files: HashSet<Vec<usize>> = HashSet::new(); // 파일 경로 → 작업 번호 목록
    let mut tasks: HashSet<usize> = HashSet::new(); // 작업 ID → task_ids 의 위치
    let mut task_ids: Vec<String> = Vec::new();
    let mut current: Option<usize> = None; // 지금 읽는 작업의 번호

    let stdin = std::io::stdin();
    let mut reader = stdin.lock();
    let mut raw = Vec::new();
    loop {
        raw.clear();
        match reader.read_until(b'\n', &mut raw) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let line = String::from_utf8_lossy(&raw);
        let s = trim(&line);
        if s.is_empty() {
            continue;
        }
        if let Some(rest) = s.strip_prefix("@task")
            && (rest.is_empty() || rest.starts_with([' ', '\t']))
        {
            let id = trim(rest);
            if id.is_empty() {
                eprintln!("경고: 작업 ID가 없는 @task 줄을 무시합니다");
                current = None;
                continue;
            }
            let next = task_ids.len();
            let (idx, created) = tasks.insert_with(id, || next);
            if created {
                task_ids.push(id.to_string());
            }
            current = Some(tasks.entry(idx).value);
            continue;
        }
        let Some(cur) = current else {
            eprintln!("경고: @task 줄보다 먼저 나온 경로를 무시합니다: {s}");
            continue;
        };
        let (idx, _) = files.insert_with(s, Vec::new);
        let list = files.value_mut(idx);
        // 같은 작업(같은 ID가 다시 나온 경우 포함)이 같은 경로를 여러 번 내도 한 번만 센다
        if !list.iter().rev().any(|&v| v == cur) {
            list.push(cur);
        }
    }

    let mut out = std::io::stdout().lock();
    let mut conflicts = 0;
    for e in files.iter() {
        if e.value.len() < 2 {
            continue;
        }
        conflicts += 1;
        let ids: Vec<&str> = e.value.iter().map(|&i| task_ids[i].as_str()).collect();
        let line = format!(
            "{{\"path\":{},\"tasks\":{}}}",
            serde_json::to_string(&e.key).unwrap(),
            serde_json::to_string(&ids).unwrap()
        );
        let _ = writeln!(out, "{line}");
    }
    let _ = writeln!(out, "{{\"type\":\"summary\",\"files\":{},\"conflicts\":{conflicts}}}", files.len());
}
