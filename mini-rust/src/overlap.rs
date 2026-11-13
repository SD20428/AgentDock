//! 충돌 가능성 검사: 완료됐지만 아직 병합하지 않은 작업들이 같은 파일을 바꿨는지
//! 실행 파일 overlap(src/bin/overlap.rs, 직접 구현한 해시 셋)으로 확인한다.
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;

use crate::db::{Database, Project, RunFilter, task_label};
use crate::error::{Error, Result};
use crate::gitops;
use crate::runner::require_binary;

/// 마지막 글자에 받침이 있는지(조사 고르기용). 숫자·영문은 읽는 소리로 판단한다.
pub fn has_batchim(word: &str) -> bool {
    for ch in word.chars().rev() {
        if ('가'..='힣').contains(&ch) {
            return !(ch as u32 - 0xAC00).is_multiple_of(28);
        }
        if ch.is_ascii_digit() {
            return "013678".contains(ch); // 영 일 삼 육 칠 팔
        }
        if ch.is_alphabetic() {
            return "lmnr".contains(ch.to_ascii_lowercase()); // 엘 엠 엔 알
        }
    }
    false
}

pub fn josa(word: &str, with_batchim: &str, without_batchim: &str) -> String {
    format!("{word}{}", if has_batchim(word) { with_batchim } else { without_batchim })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Overlap {
    pub path: String,
    pub tasks: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summary {
    pub files: i64,
    pub conflicts: i64,
}

/// changes: [(작업라벨, [변경 파일...])] → (겹침 목록, 요약)
pub fn find_overlaps(changes: &[(String, Vec<String>)]) -> Result<(Vec<Overlap>, Summary)> {
    let overlap_bin = require_binary("overlap")?;
    let mut input = String::new();
    for (label, files) in changes {
        input.push_str(&format!("@task {label}\n"));
        for f in files.iter().filter(|f| !f.contains('\n') && !f.contains('\r')) {
            input.push_str(f);
            input.push('\n');
        }
    }
    let mut child =
        Command::new(overlap_bin).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    {
        let mut stdin = child.stdin.take().expect("stdin");
        let data = input.into_bytes();
        // 입력이 커도 멈추지 않게 쓰기는 다른 스레드에서 한다.
        let writer = std::thread::spawn(move || stdin.write_all(&data));
        let out = child.wait_with_output()?;
        let _ = writer.join();
        if !out.status.success() {
            return Err(Error::Runner(format!("overlap 실행 실패: {}", String::from_utf8_lossy(&out.stderr).trim())));
        }
        let mut conflicts = Vec::new();
        let mut summary = Summary::default();
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let item: Value =
                serde_json::from_str(line).map_err(|e| Error::Runner(format!("overlap 출력 오류: {e}")))?;
            if item.get("type").and_then(Value::as_str) == Some("summary") {
                summary = Summary {
                    files: item["files"].as_i64().unwrap_or(0),
                    conflicts: item["conflicts"].as_i64().unwrap_or(0),
                };
            } else {
                conflicts.push(Overlap {
                    path: item["path"].as_str().unwrap_or("").to_string(),
                    tasks: item["tasks"]
                        .as_array()
                        .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
                        .unwrap_or_default(),
                });
            }
        }
        Ok((conflicts, summary))
    }
}

pub fn warning_messages(conflicts: &[Overlap]) -> Vec<String> {
    let mut msgs = Vec::new();
    for c in conflicts {
        for i in 0..c.tasks.len() {
            for j in i + 1..c.tasks.len() {
                msgs.push(format!(
                    "{} {} {} 함께 수정했습니다. 순서대로 병합하고 두 번째 병합에서 충돌을 확인하세요.",
                    josa(&c.tasks[i], "과", "와"),
                    josa(&c.tasks[j], "이", "가"),
                    josa(&c.path, "을", "를")
                ));
            }
        }
    }
    msgs
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckResult {
    pub tasks: Vec<String>,
    pub conflicts: Vec<Overlap>,
    pub summary: Summary,
    pub warnings: Vec<String>,
}

/// 프로젝트의 '완료' 작업들 사이 겹침을 검사한다.
pub fn check_project(db: &Database, project: &Project) -> Result<CheckResult> {
    let mut changes = Vec::new();
    for t in db.list_tasks(Some(project.id), Some("done"), RunFilter::Any)? {
        if let Some(branch) = t.branch.as_deref().filter(|b| !b.is_empty()) {
            changes.push((
                task_label(t.id),
                gitops::changed_files(Path::new(&project.path), &project.base_branch, branch)?,
            ));
        }
    }
    let (conflicts, summary) = find_overlaps(&changes)?;
    Ok(CheckResult {
        tasks: changes.into_iter().map(|(l, _)| l).collect(),
        warnings: warning_messages(&conflicts),
        conflicts,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn josa_rules() {
        assert_eq!(josa("t1", "은", "는"), "t1은");
        assert_eq!(josa("t2", "은", "는"), "t2는");
        assert_eq!(josa("app.py", "을", "를"), "app.py를");
        assert_eq!(josa("README.md", "을", "를"), "README.md를");
        assert_eq!(josa("main", "을", "를"), "main을");
        assert_eq!(josa("작업", "이", "가"), "작업이");
        assert_eq!(josa("파일", "을", "를"), "파일을");
        assert_eq!(josa("코드", "을", "를"), "코드를");
    }

    #[test]
    fn warnings_for_each_pair() {
        let c = vec![Overlap { path: "app.py".into(), tasks: vec!["t1".into(), "t2".into(), "t3".into()] }];
        let w = warning_messages(&c);
        assert_eq!(w.len(), 3);
        assert!(w[0].starts_with("t1과 t2가 app.py를 함께 수정했습니다."));
    }
}
