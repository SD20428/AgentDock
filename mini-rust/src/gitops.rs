//! Git 과 worktree 처리.
//!
//! 규칙
//!  - 모든 git 호출은 인자 배열로 한다(쉘을 거치지 않는다).
//!  - reset --hard, clean, push --force 는 쓰지 않는다. worktree 도 force 없이 지운다.
//!  - 사용자 git 이름/이메일이 없으면 그 명령에만 -c user.name=... -c user.email=... 을 붙인다.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::error::{Error, Result};
use crate::util::split_lines;

pub const DEFAULT_GITIGNORE: &str = "__pycache__/\n.venv/\nnode_modules/\ntarget/\n.env\n*.log\n";
pub const SENSITIVE_PATTERNS: &[&str] = &[".env", ".env.*", "*.pem", "*.key"];
const FALLBACK_IDENTITY: &[&str] = &["-c", "user.name=AgentDock-Mini", "-c", "user.email=mini@localhost"];

/// git 명령 결과
#[derive(Debug, Clone)]
pub struct GitOutput {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl GitOutput {
    pub fn ok(&self) -> bool {
        self.code == 0
    }
}

/// git 명령을 실행한다. check=true 이고 실패하면 Error::Git.
pub fn git(args: &[&str], cwd: &Path, check: bool, identity: bool) -> Result<GitOutput> {
    let mut cmd = Command::new("git");
    if identity && !has_identity(cwd) {
        cmd.args(FALLBACK_IDENTITY);
    }
    cmd.args(args).current_dir(cwd).stdin(Stdio::null());
    let out = cmd.output().map_err(|e| Error::Git(format!("git 을 실행할 수 없습니다: {e}")))?;
    let res = GitOutput {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    };
    if check && !res.ok() {
        let detail = if res.stderr.trim().is_empty() { res.stdout.trim() } else { res.stderr.trim() };
        return Err(Error::Git(format!("git {} 실패: {}", args.join(" "), detail)));
    }
    Ok(res)
}

fn g(args: &[&str], cwd: &Path) -> Result<GitOutput> {
    git(args, cwd, true, false)
}

fn g_try(args: &[&str], cwd: &Path) -> GitOutput {
    git(args, cwd, false, false).unwrap_or(GitOutput { code: -1, stdout: String::new(), stderr: String::new() })
}

/// user.name 과 user.email 이 모두 설정돼 있는지(git 호출 한 번으로 확인).
pub fn has_identity(cwd: &Path) -> bool {
    let out = g_try(&["config", "--get-regexp", r"^user\.(name|email)$"], cwd).stdout;
    let mut keys = BTreeSet::new();
    for line in out.lines() {
        if let Some((k, v)) = line.split_once(' ')
            && !v.trim().is_empty()
        {
            keys.insert(k.to_string());
        }
    }
    keys.contains("user.name") && keys.contains("user.email")
}

/// fnmatch 의 간단한 형태: * 와 ? 만 지원한다.
fn fnmatch(name: &str, pat: &str) -> bool {
    fn go(n: &[char], p: &[char]) -> bool {
        match (p.first(), n.first()) {
            (None, None) => true,
            (None, Some(_)) => false,
            (Some('*'), _) => go(n, &p[1..]) || (!n.is_empty() && go(&n[1..], p)),
            (Some('?'), Some(_)) => go(&n[1..], &p[1..]),
            (Some(a), Some(b)) if a == b => go(&n[1..], &p[1..]),
            _ => false,
        }
    }
    let n: Vec<char> = name.chars().collect();
    let p: Vec<char> = pat.chars().collect();
    go(&n, &p)
}

pub fn is_sensitive(path: &str) -> bool {
    let name = Path::new(path).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    SENSITIVE_PATTERNS.iter().any(|pat| fnmatch(&name, pat))
}

/// path 가 속한 저장소의 최상위 폴더. 저장소가 아니면 None.
pub fn repo_root(path: &Path) -> Option<PathBuf> {
    let out = g_try(&["rev-parse", "--show-toplevel"], path);
    if !out.ok() {
        return None;
    }
    std::fs::canonicalize(out.stdout.trim()).ok()
}

pub fn has_commit(path: &Path) -> bool {
    g_try(&["rev-parse", "--verify", "-q", "HEAD"], path).ok()
}

pub fn current_branch(path: &Path) -> Result<String> {
    Ok(g(&["symbolic-ref", "--short", "HEAD"], path)?.stdout.trim().to_string())
}

fn split_z(s: &str) -> Vec<String> {
    s.split('\0').filter(|f| !f.is_empty()).map(String::from).collect()
}

pub fn staged_files(path: &Path) -> Result<Vec<String>> {
    Ok(split_z(&g(&["diff", "--cached", "--name-only", "-z"], path)?.stdout))
}

/// staging 만 되돌린다(작업 폴더의 파일은 그대로).
fn unstage(path: &Path, files: &[String]) -> Result<()> {
    let mut args: Vec<&str> =
        if has_commit(path) { vec!["reset", "-q", "--"] } else { vec!["rm", "--cached", "-q", "-r", "--"] };
    args.extend(files.iter().map(String::as_str));
    g(&args, path)?;
    Ok(())
}

// ---------- 프로젝트 등록 ----------

/// 프로젝트 폴더를 Git 저장소로 준비한다. (기준 브랜치, 새로 만들었는지)를 돌려준다.
///
/// 기본은 자동: Git 저장소가 아니면 git init -b main, 커밋이 없으면 현재 상태로 첫 커밋을 만든다.
/// allow_init=false(CLI --no-init)이면 자동으로 만들지 않고 거부한다.
/// 다른 저장소의 하위 폴더이거나 비밀 정보일 수 있는 파일이 있으면 언제나 거부한다.
pub fn ensure_repo(path: &Path, allow_init: bool) -> Result<(String, bool)> {
    if !path.is_dir() {
        return Err(Error::Git(format!("폴더가 없습니다: {}", path.display())));
    }
    let path = std::fs::canonicalize(path)?;
    let root = repo_root(&path);
    if let Some(r) = &root
        && *r != path
    {
        return Err(Error::Git(format!(
            "이 폴더는 다른 Git 저장소({})의 하위 폴더입니다. 저장소 최상위 폴더를 등록하세요.",
            r.display()
        )));
    }
    let mut created = false;
    if root.is_none() {
        if !allow_init {
            return Err(Error::Git(
                "Git 저장소가 아닙니다. 자동으로 만들려면 --no-init 을 빼고 다시 실행하세요.".into(),
            ));
        }
        g(&["init", "-q", "-b", "main"], &path)?;
        created = true;
    }
    if !has_commit(&path) {
        if !allow_init {
            return Err(Error::Git(
                "커밋이 하나도 없는 저장소입니다. 첫 커밋을 자동으로 만들려면 --no-init 을 빼세요.".into(),
            ));
        }
        make_initial_commit(&path)?; // 비밀 파일이 있으면 Error::Git (staging 은 되돌려 둔다)
        created = true;
    }
    Ok((current_branch(&path)?, created))
}

fn make_initial_commit(path: &Path) -> Result<()> {
    let gitignore = path.join(".gitignore");
    if !gitignore.exists() {
        // 기존 .gitignore 는 건드리지 않는다
        std::fs::write(&gitignore, DEFAULT_GITIGNORE)?;
    }
    g(&["add", "-A"], path)?;
    let staged = staged_files(path)?;
    let secrets: Vec<String> = staged.iter().filter(|f| is_sensitive(f)).cloned().collect();
    if !secrets.is_empty() {
        unstage(path, &staged)?;
        return Err(Error::Git(format!(
            "비밀 정보일 수 있는 파일이 있어 첫 커밋을 만들지 않았습니다: {}\n.gitignore 에 추가하거나 파일을 옮긴 뒤 다시 등록하세요.",
            secrets.join(", ")
        )));
    }
    let msg = "AgentDock Mini: 첫 커밋";
    if staged.is_empty() {
        git(&["commit", "-q", "--allow-empty", "-m", msg], path, true, true)?;
    } else {
        git(&["commit", "-q", "-m", msg], path, true, true)?;
    }
    Ok(())
}

// ---------- 작업용 worktree ----------

/// 브랜치 이름에 쓸 수 있게 영문·숫자·하이픈만 남긴다.
pub fn slugify(title: &str, limit: usize) -> String {
    let mut slug = String::new();
    let mut dash = false;
    for c in title.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if dash && !slug.is_empty() {
                slug.push('-');
            }
            dash = false;
            slug.push(c);
        } else {
            dash = true;
        }
    }
    let cut: String = slug.chars().take(limit).collect();
    let cut = cut.trim_matches('-');
    if cut.is_empty() { "task".into() } else { cut.into() }
}

/// <상위폴더>/<프로젝트폴더이름>.worktrees/t<ID> — 원본 폴더 밖에 만든다.
pub fn worktree_location(project_path: &Path, task_id: i64) -> PathBuf {
    let p = std::fs::canonicalize(project_path).unwrap_or_else(|_| project_path.to_path_buf());
    let name = p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    p.parent().unwrap_or(Path::new("/")).join(format!("{name}.worktrees")).join(format!("t{task_id}"))
}

pub fn create_worktree(project_path: &Path, base_branch: &str, task_id: i64, title: &str) -> Result<(String, PathBuf)> {
    let branch = format!("mini/t{task_id}-{}", slugify(title, 30));
    let wt = worktree_location(project_path, task_id);
    if wt.exists() {
        return Err(Error::Git(format!("worktree 폴더가 이미 있습니다: {}", wt.display())));
    }
    if let Some(parent) = wt.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let wt_s = wt.to_string_lossy().into_owned();
    g(&["worktree", "add", "-q", "-b", &branch, &wt_s, base_branch], project_path)?;
    Ok((branch, wt))
}

/// worktree 의 변경을 커밋한다. (커밋했는지, 경고 목록)을 돌려준다.
pub fn commit_worktree(wt: &Path, message: &str) -> Result<(bool, Vec<String>)> {
    let mut warnings = Vec::new();
    g(&["add", "-A"], wt)?;
    let mut staged = staged_files(wt)?;
    let secrets: Vec<String> = staged.iter().filter(|f| is_sensitive(f)).cloned().collect();
    if !secrets.is_empty() {
        unstage(wt, &secrets)?;
        warnings.push(format!("비밀 정보일 수 있는 파일은 커밋하지 않았습니다: {}", secrets.join(", ")));
        staged.retain(|f| !secrets.contains(f));
    }
    if staged.is_empty() {
        return Ok((false, warnings));
    }
    git(&["commit", "-q", "-m", message], wt, true, true)?;
    Ok((true, warnings))
}

pub fn changed_files(project_path: &Path, base_branch: &str, branch: &str) -> Result<Vec<String>> {
    let range = format!("{base_branch}...{branch}");
    Ok(split_z(&g(&["diff", "--name-only", "-z", &range], project_path)?.stdout))
}

pub fn diff_text(project_path: &Path, base_branch: &str, branch: &str) -> Result<String> {
    let range = format!("{base_branch}...{branch}");
    Ok(g(&["diff", &range], project_path)?.stdout)
}

/// worktree 를 지운다(force 없이). 브랜치는 남긴다.
pub fn remove_worktree(project_path: &Path, wt: &Path) -> Result<()> {
    if !wt.exists() {
        g_try(&["worktree", "prune"], project_path);
        return Ok(());
    }
    let wt_s = wt.to_string_lossy().into_owned();
    g(&["worktree", "remove", &wt_s], project_path)?;
    Ok(())
}

// ---------- 병합 ----------

pub fn is_clean(project_path: &Path) -> Result<bool> {
    Ok(g(&["status", "--porcelain", "--untracked-files=no"], project_path)?.stdout.trim().is_empty())
}

/// 원본이 기준 브랜치에 있고 커밋하지 않은 변경이 없는지 git status 한 번으로 확인한다.
fn check_mergeable(project_path: &Path, base_branch: &str) -> Result<()> {
    let out = g(&["status", "--porcelain=v2", "--branch", "--untracked-files=no"], project_path)?.stdout;
    let mut head = None;
    let mut dirty = false;
    for line in out.lines() {
        if let Some(h) = line.strip_prefix("# branch.head ") {
            head = Some(h.to_string());
        } else if !line.starts_with('#') {
            dirty = true;
        }
    }
    if head.as_deref() != Some(base_branch) {
        return Err(Error::Git(format!(
            "원본 저장소가 기준 브랜치({base_branch})에 있지 않습니다. 먼저 git switch {base_branch} 를 실행하세요."
        )));
    }
    if dirty {
        return Err(Error::Git(
            "원본 저장소에 커밋하지 않은 변경이 있어 병합하지 않습니다. 먼저 커밋하거나 정리하세요.".into(),
        ));
    }
    Ok(())
}

fn merging(project_path: &Path) -> bool {
    g_try(&["rev-parse", "-q", "--verify", "MERGE_HEAD"], project_path).ok()
}

fn out_detail(o: &GitOutput) -> String {
    if o.stderr.trim().is_empty() { o.stdout.trim().to_string() } else { o.stderr.trim().to_string() }
}

/// 원본 저장소에서 branch 를 --no-ff 로 병합한다. 충돌이면 되돌리고 Error::MergeConflict.
pub fn merge_branch(project_path: &Path, base_branch: &str, branch: &str, message: &str) -> Result<()> {
    check_mergeable(project_path, base_branch)?;
    let proc = git(&["merge", "--no-ff", "-m", message, branch], project_path, false, true)?;
    if proc.ok() {
        return Ok(());
    }
    let conflicts: Vec<String> = g_try(&["diff", "--name-only", "--diff-filter=U"], project_path)
        .stdout
        .split_whitespace()
        .map(String::from)
        .collect();
    if merging(project_path) {
        g(&["merge", "--abort"], project_path)?;
    }
    if !conflicts.is_empty() {
        return Err(Error::MergeConflict(conflicts));
    }
    Err(Error::Git(format!("병합 실패: {}", out_detail(&proc))))
}

/// 줄 맨 앞에 충돌 표시(<<<<<<< 또는 >>>>>>>)가 있는지.
///
/// '=======' 한 줄은 마크다운 제목 밑줄 등으로도 쓰이므로 이것만으로는 충돌로 보지 않는다.
pub fn has_conflict_markers(text: &str) -> bool {
    split_lines(text).iter().any(|l| l.starts_with("<<<<<<<") || l.starts_with(">>>>>>>"))
}

/// 충돌 파일별로 있는 stage 번호 집합. {경로: {1, 2, 3}}  (1=공통 조상, 2=ours, 3=theirs)
pub fn unmerged_stages(project_path: &Path) -> Result<BTreeMap<String, BTreeSet<u8>>> {
    let out = g(&["ls-files", "-u", "-z"], project_path)?.stdout;
    let mut stages: BTreeMap<String, BTreeSet<u8>> = BTreeMap::new();
    for entry in out.split('\0').filter(|e| !e.is_empty()) {
        let Some((info, path)) = entry.split_once('\t') else { continue };
        if let Some(stage) = info.split_whitespace().nth(2).and_then(|s| s.parse().ok()) {
            stages.entry(path.to_string()).or_default().insert(stage);
        }
    }
    Ok(stages)
}

/// resolver 에 넘길 수 있는 '내용 충돌'이면 파일 내용, 아니면 None.
///
/// 삭제·수정 충돌, 이름 바꾸기 충돌(어느 한쪽 stage 가 없음), 바이너리, 충돌 표시가 없는 파일은 제외한다.
fn read_text_conflict(project_path: &Path, rel: &str, stages: &BTreeSet<u8>) -> Option<String> {
    if !(stages.contains(&2) && stages.contains(&3)) {
        return None;
    }
    let target = project_path.join(rel);
    let meta = std::fs::symlink_metadata(&target).ok()?;
    if !meta.is_file() {
        return None;
    }
    let data = std::fs::read(&target).ok()?;
    if data.contains(&0) {
        return None;
    }
    let text = String::from_utf8(data).ok()?;
    has_conflict_markers(&text).then_some(text)
}

/// merge_with_resolver 의 결과
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MergeResult {
    pub merged: bool,
    pub resolved_files: Vec<String>,
    pub unresolved_files: Vec<String>,
}

/// branch 를 --no-ff 로 병합하되, 충돌이 나면 resolver 로 파일별 해결을 시도한다.
///
/// resolver(path, text) -> Ok(Some(해결한 전체 내용)) | Ok(None)(불가) | Err(중단)
///
/// 원본 저장소는 끝나면 언제나 '병합 전 상태' 또는 '정상 병합 커밋 상태' 둘 중 하나다.
/// 하나라도 해결하지 못하면(또는 resolver 가 Err 를 내면) git merge --abort 로 완전히 되돌린다.
pub fn merge_with_resolver(
    project_path: &Path,
    base_branch: &str,
    branch: &str,
    message: &str,
    resolver: &mut dyn FnMut(&str, &str) -> Result<Option<String>>,
) -> Result<MergeResult> {
    check_mergeable(project_path, base_branch)?;
    let mut result = MergeResult::default();
    let proc = git(&["merge", "--no-ff", "--no-commit", "-m", message, branch], project_path, false, true)?;
    if !merging(project_path) {
        if proc.ok() {
            // 이미 최신(병합할 것이 없음)
            result.merged = true;
            return Ok(result);
        }
        return Err(Error::Git(format!("병합 실패: {}", out_detail(&proc))));
    }

    let attempt = (|| -> Result<Option<Vec<String>>> {
        let stages = unmerged_stages(project_path)?;
        let mut resolved: Vec<(String, String)> = Vec::new();
        let mut unresolved = Vec::new();
        for (rel, st) in &stages {
            let new = match read_text_conflict(project_path, rel, st) {
                Some(text) => resolver(rel, &text)?,
                None => None,
            };
            match new {
                Some(n) if !has_conflict_markers(&n) => resolved.push((rel.clone(), n)),
                _ => unresolved.push(rel.clone()),
            }
        }
        if !unresolved.is_empty() {
            g(&["merge", "--abort"], project_path)?;
            result.unresolved_files = unresolved;
            return Ok(None);
        }
        let mut msg = message.to_string();
        for (rel, new) in &resolved {
            std::fs::write(project_path.join(rel), new.as_bytes())?;
        }
        let names: Vec<String> = resolved.iter().map(|(r, _)| r.clone()).collect();
        if !names.is_empty() {
            let mut args = vec!["add", "--"];
            args.extend(names.iter().map(String::as_str));
            g(&args, project_path)?;
            msg.push_str(&format!("\n\n관리 AI가 충돌 해결: {}", names.join(", ")));
        }
        git(&["commit", "-q", "--no-verify", "-m", &msg], project_path, true, true)?;
        Ok(Some(names))
    })();

    match attempt {
        Ok(Some(names)) => {
            result.merged = true;
            result.resolved_files = names;
            Ok(result)
        }
        Ok(None) => Ok(result),
        Err(e) => {
            // 어떤 실패에도 원본을 병합 전 상태로 되돌린다
            if merging(project_path) {
                g_try(&["merge", "--abort"], project_path);
            }
            Err(e)
        }
    }
}

// ---------- 정리 ----------

pub fn branch_exists(project_path: &Path, branch: &str) -> bool {
    g_try(&["rev-parse", "-q", "--verify", &format!("refs/heads/{branch}")], project_path).ok()
}

/// 병합된 브랜치만 지운다(git branch -d, 안전 삭제). 병합 안 된 브랜치면 Error::Git.
pub fn delete_branch(project_path: &Path, branch: &str) -> Result<()> {
    if !branch.is_empty() && branch_exists(project_path, branch) {
        g(&["branch", "-d", branch], project_path)?;
    }
    Ok(())
}

/// 사용이 끝난 작업을 정리하고 무엇을 했는지 한 문장으로 돌려준다.
///
/// merged=true : worktree 와 브랜치를 모두 지운다(worktree remove 는 force 없이, branch -d 는 안전 삭제).
/// merged=false: worktree 만 지우고 브랜치는 남긴다(거부·충돌·실패 — 사용자가 직접 볼 수 있게).
pub fn cleanup_task(project_path: &Path, wt: Option<&str>, branch: Option<&str>, merged: bool) -> Result<String> {
    if let Some(wt) = wt.filter(|w| !w.is_empty()) {
        let wt = Path::new(wt);
        remove_worktree(project_path, wt)?;
        // 마지막 worktree 였으면 비어 있는 <프로젝트>.worktrees 폴더도 지운다(비어 있을 때만 지워짐)
        if let Some(parent) = wt.parent() {
            let _ = std::fs::remove_dir(parent);
        }
    }
    let branch = branch.filter(|b| !b.is_empty());
    if merged {
        if let Some(b) = branch {
            delete_branch(project_path, b)?;
        }
        return Ok("worktree 와 브랜치를 정리했습니다.".into());
    }
    Ok(match branch {
        Some(b) => format!("worktree 를 정리했습니다(브랜치 {b} 는 남김)."),
        None => "worktree 를 정리했습니다.".into(),
    })
}

pub fn head_commit(path: &Path) -> Result<String> {
    Ok(g(&["rev-parse", "HEAD"], path)?.stdout.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug() {
        assert_eq!(slugify("Add Login Page!", 30), "add-login-page");
        assert_eq!(slugify("app.py 에 로그인 추가", 30), "app-py");
        assert_eq!(slugify("한글만", 30), "task");
        assert_eq!(slugify(&"a".repeat(50), 30).len(), 30);
        assert_eq!(slugify("abc---def", 4), "abc");
    }

    #[test]
    fn sensitive() {
        assert!(is_sensitive(".env"));
        assert!(is_sensitive("config/.env.local"));
        assert!(is_sensitive("server.pem"));
        assert!(is_sensitive("a/b/id.key"));
        assert!(!is_sensitive("env.py"));
        assert!(!is_sensitive("keys.txt"));
    }

    #[test]
    fn markers() {
        assert!(has_conflict_markers("a\n<<<<<<< HEAD\nb\n"));
        assert!(!has_conflict_markers("제목\n=======\n"));
    }
}
