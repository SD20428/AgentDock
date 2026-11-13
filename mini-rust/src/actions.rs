//! CLI 와 GUI 가 함께 쓰는 작업 단위 기능: 프로젝트 등록, 결과(diff) 보기, 병합, 정리.
use std::path::Path;

use crate::db::{Database, Project, Task, expand_tilde, f, task_label};
use crate::error::{Error, Result};
use crate::gitops;
use crate::overlap::josa;

pub const REPO_CREATED_MSG: &str = "Git 저장소가 없어 새로 만들고 첫 커밋을 저장했습니다";

/// 프로젝트를 등록한다. Git 저장소가 아니면 기본으로 자동 준비한다(allow_init=false 면 거부).
///
/// (프로젝트, 이번에 저장소·첫 커밋을 만들었는지)를 돌려준다.
pub fn add_project(db: &Database, name: &str, path: &str, allow_init: bool) -> Result<(Project, bool)> {
    let raw = expand_tilde(path);
    if db.get_project(name)?.is_some() {
        return Err(Error::Action(format!("같은 이름의 프로젝트가 이미 있습니다: {name}")));
    }
    if !raw.is_dir() {
        return Err(Error::Git(format!("폴더가 없습니다: {}", raw.display())));
    }
    let path = std::fs::canonicalize(&raw)?;
    let (base, created) = gitops::ensure_repo(&path, allow_init)?;
    let pid = db.add_project(name, &path.to_string_lossy(), &base)?;
    let project = db.get_project_by_id(pid)?.expect("방금 넣은 프로젝트");
    Ok((project, created))
}

/// 폴더 이름을 프로젝트 이름으로 쓰되, 이미 있으면 -2, -3 ... 을 붙인다.
pub fn unique_project_name(db: &Database, base: &str) -> Result<String> {
    let base = if base.is_empty() { "project" } else { base };
    let mut name = base.to_string();
    let mut n = 2;
    while db.get_project(&name)?.is_some() {
        name = format!("{base}-{n}");
        n += 1;
    }
    Ok(name)
}

pub fn get_task_and_project(db: &Database, task_id: i64) -> Result<(Task, Project)> {
    let task =
        db.get_task(task_id)?.ok_or_else(|| Error::Action(format!("작업이 없습니다: {}", task_label(task_id))))?;
    let project = db
        .get_project_by_id(task.project_id)?
        .ok_or_else(|| Error::Action(format!("프로젝트가 없습니다: {}", task.project_id)))?;
    Ok((task, project))
}

/// (변경 파일 목록, diff 문자열). 아직 브랜치가 없으면 빈 결과.
pub fn task_changes(db: &Database, task_id: i64) -> Result<(Vec<String>, String)> {
    let (task, project) = get_task_and_project(db, task_id)?;
    let Some(branch) = task.branch.filter(|b| !b.is_empty()) else { return Ok((vec![], String::new())) };
    let path = Path::new(&project.path);
    let files = gitops::changed_files(path, &project.base_branch, &branch)?;
    let diff = gitops::diff_text(path, &project.base_branch, &branch)?;
    Ok((files, diff))
}

/// rejected: 관리 AI 가 거부했지만 사용자가 직접 병합을 승인하는 경우
pub const MERGEABLE: &[&str] = &["done", "rejected"];

/// 완료된 작업을 원본 저장소에 병합한다. 성공하면 worktree 와 브랜치를 정리하고 안내 메시지를 돌려준다.
///
/// 충돌이면 Error::MergeConflict 가 그대로 올라간다(원본은 병합 전 상태로 돌아가 있다).
pub fn merge_task(db: &Database, task_id: i64) -> Result<String> {
    let (task, project) = get_task_and_project(db, task_id)?;
    let label = task_label(task_id);
    if !MERGEABLE.contains(&task.status.as_str()) {
        return Err(Error::Action(format!(
            "{} 완료 상태가 아니어서 병합할 수 없습니다 (상태: {}).",
            josa(&label, "은", "는"),
            task.status
        )));
    }
    let path = Path::new(&project.path);
    let branch = task.branch.clone().unwrap_or_default();
    if branch.is_empty() || !gitops::branch_exists(path, &branch) {
        return Err(Error::Action(format!(
            "{label}의 작업 브랜치가 없습니다: {}",
            if branch.is_empty() { "-" } else { &branch }
        )));
    }
    gitops::merge_branch(path, &project.base_branch, &branch, &format!("mini: {label} {} 병합", task.title))?;
    db.update_task(task_id, vec![f("status", "merged"), f("merge_note", "사용자가 직접 병합")])?;
    let msg = format!("{} {} 브랜치에 병합했습니다.", josa(&label, "을", "를"), project.base_branch);
    Ok(format!("{msg} {}", cleanup(db, task_id, true)))
}

/// 작업의 worktree(병합됐으면 브랜치까지)를 정리하고 결과 문장을 돌려준다. 실패해도 오류 대신 문장.
pub fn cleanup(db: &Database, task_id: i64, merged: bool) -> String {
    let (task, project) = match get_task_and_project(db, task_id) {
        Ok(v) => v,
        Err(e) => return format!("(정리 실패: {e})"),
    };
    match gitops::cleanup_task(Path::new(&project.path), task.worktree_path.as_deref(), task.branch.as_deref(), merged)
    {
        Ok(s) => s,
        Err(e) => format!("(정리 실패: {e})"),
    }
}
