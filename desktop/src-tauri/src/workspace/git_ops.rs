//! Git write operations started explicitly by the user (project screen).
//!
//! Every command gets structured arguments (`Command::args`, never a shell
//! string) and a `--` separator before user paths. Remote URLs are validated
//! (no credentials in the URL, no `ext::` transport, no option injection) and
//! shown with any user-info masked. Authentication relies on the user's Git
//! credential helper / SSH agent: prompts are disabled (`GIT_TERMINAL_PROMPT=0`,
//! SSH `BatchMode`) so a missing credential fails with guidance instead of
//! hanging, and AgentDock never stores a token or password.
//!
//! Never: force push, `reset --hard`, `clean`, discarding uncommitted changes,
//! merging into a dirty working tree, overwriting a non-empty clone target.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;

use super::git::{self, git};
use super::hidden_command;

/// Upper bound for network operations (fetch/pull/push/ls-remote).
pub const NETWORK_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_DIFF_BYTES: usize = 512 * 1024;

/// `https://user:token@host/x` → `https://***@host/x` (also in error texts).
pub fn mask_url(s: &str) -> String {
    let re = regex::Regex::new(r"([A-Za-z][A-Za-z0-9+.-]*://)[^/@\s]+@").unwrap();
    crate::security::mask_secrets(&re.replace_all(s, "${1}***@"))
}

/// Accepts `https://…`, `http://…`, `ssh://…`, `git://…`, `file://…`,
/// scp-like `user@host:path` and absolute local paths (e.g. a local bare repo).
pub fn validate_remote_url(url: &str) -> Result<String, String> {
    let u = url.trim();
    if u.is_empty() || u.len() > 2048 {
        return Err("원격 URL이 비어 있거나 너무 깁니다".into());
    }
    if u.starts_with('-') || u.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("원격 URL에 공백·제어 문자나 '-'로 시작하는 값은 사용할 수 없습니다".into());
    }
    let lower = u.to_ascii_lowercase();
    if lower.starts_with("ext::") || lower.contains("::") {
        return Err("지원하지 않는 Git 전송 방식입니다 (ext:: 등은 허용하지 않습니다)".into());
    }
    if let Some(rest) = ["https://", "http://", "ssh://", "git://"]
        .iter()
        .find_map(|p| lower.strip_prefix(p).map(|_| &u[p.len()..]))
    {
        let authority = rest.split('/').next().unwrap_or("");
        if authority.contains('@') && !lower.starts_with("ssh://") {
            return Err(
                "URL에 사용자 이름·토큰을 넣지 마세요. Git credential helper(예: Git Credential Manager)나 SSH 키를 사용하세요"
                    .into(),
            );
        }
        if authority.is_empty() {
            return Err("원격 URL에 호스트가 없습니다".into());
        }
        if lower.starts_with("ssh://") && authority.split('@').next().unwrap_or("").contains(':') {
            return Err("SSH URL에 비밀번호를 넣지 마세요 (SSH 키를 사용하세요)".into());
        }
        return Ok(u.to_string());
    }
    if lower.starts_with("file://") {
        return Ok(u.to_string());
    }
    if Path::new(u).is_absolute() {
        return Ok(u.to_string());
    }
    // scp-like: [user@]host:path (no "://", a ':' before any '/').
    if let Some((host, path)) = u.split_once(':') {
        if !host.is_empty() && !host.contains('/') && !path.is_empty() && host.len() > 1 {
            return Ok(u.to_string());
        }
    }
    Err(
        "인식할 수 없는 원격 URL입니다 (https://, ssh://, git@host:path, 로컬 절대 경로 지원)"
            .into(),
    )
}

fn valid_remote_name(n: &str) -> Result<(), String> {
    if n.is_empty()
        || n.len() > 100
        || n.starts_with('-')
        || !n
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(format!("remote 이름이 올바르지 않습니다: {n}"));
    }
    Ok(())
}

pub fn valid_branch(repo: &Path, b: &str) -> Result<(), String> {
    let b = b.trim();
    if b.is_empty() || b.len() > 200 || b.starts_with('-') {
        return Err("브랜치 이름이 올바르지 않습니다".into());
    }
    git(repo, &["check-ref-format", "--branch", b])
        .map(|_| ())
        .map_err(|_| format!("브랜치 이름이 올바르지 않습니다: {b}"))
}

/// Relative path inside the work tree, no `..`, not an option.
pub fn valid_rel_path(rel: &str) -> Result<String, String> {
    let r = rel.trim().trim_matches('"');
    let r = r.rsplit(" -> ").next().unwrap_or(r);
    if r.is_empty()
        || Path::new(r).is_absolute()
        || r.starts_with('-')
        || r.split(['/', '\\']).any(|c| c == "..")
        || r.contains('\0')
    {
        return Err(format!("허용되지 않는 경로입니다: {rel}"));
    }
    Ok(r.to_string())
}

/// Hint appended to authentication / network failures.
pub fn auth_hint(err: &str) -> Option<&'static str> {
    let e = err.to_ascii_lowercase();
    if e.contains("authentication failed")
        || e.contains("could not read username")
        || e.contains("terminal prompts disabled")
        || e.contains("permission denied (publickey")
        || e.contains("access denied")
        || e.contains("403")
        || e.contains("401")
    {
        Some("인증 실패: Git credential helper(예: Git Credential Manager) 로그인 또는 SSH 키(ssh-agent)를 설정한 뒤 다시 시도하세요. AgentDock은 토큰·비밀번호를 저장하거나 입력받지 않습니다.")
    } else if e.contains("could not resolve host")
        || e.contains("connection timed out")
        || e.contains("connection refused")
        || e.contains("network is unreachable")
    {
        Some("네트워크 오류: 원격 주소와 네트워크 연결을 확인하세요.")
    } else if e.contains("repository not found")
        || e.contains("does not appear to be a git repository")
        || e.contains("not found")
    {
        Some("원격 저장소를 찾을 수 없습니다: URL과 접근 권한을 확인하세요.")
    } else {
        None
    }
}

fn with_hint(err: String) -> String {
    let err = mask_url(&err);
    match auth_hint(&err) {
        Some(h) => format!("{err}\n→ {h}"),
        None => err,
    }
}

/// Run git with a timeout (network commands). Output is UTF-8 lossy; errors
/// are masked and get an authentication/network hint.
pub fn git_timeout(dir: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    let mut cmd = hidden_command("git");
    cmd.arg("-C")
        .arg(dir)
        .args(["-c", "protocol.ext.allow=never"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("git을 실행할 수 없습니다: {e}"))?;
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let t_out = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = out.read_to_end(&mut b);
        b
    });
    let t_err = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = err.read_to_end(&mut b);
        b
    });
    let t0 = Instant::now();
    let status = loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            break st;
        }
        if t0.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "git {} 이(가) {}초 안에 끝나지 않아 중단했습니다",
                args.first().unwrap_or(&""),
                timeout.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let o = t_out.join().unwrap_or_default();
    let e = t_err.join().unwrap_or_default();
    if status.success() {
        Ok(String::from_utf8_lossy(&o).into_owned())
    } else {
        let text = String::from_utf8_lossy(&e).trim().to_string();
        let text = if text.is_empty() {
            String::from_utf8_lossy(&o).trim().to_string()
        } else {
            text
        };
        Err(with_hint(if text.is_empty() {
            format!("git {} failed ({status})", args.first().unwrap_or(&""))
        } else {
            text.chars().take(1500).collect()
        }))
    }
}

fn local(dir: &Path, args: &[&str]) -> Result<String, String> {
    git_timeout(dir, args, Duration::from_secs(60))
}

// ---------------------------------------------------------------- init / clone

/// `git init` in a folder the user chose. The folder is created when missing;
/// an existing repository is refused (nothing is re-initialised).
pub fn init(dir: &Path, branch: Option<&str>) -> Result<(), String> {
    if !dir.is_absolute() {
        return Err("절대 경로를 입력하세요".into());
    }
    if dir.join(".git").exists() {
        return Err("이미 Git 저장소입니다 (기존 저장소 연결을 사용하세요)".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("폴더를 만들 수 없습니다: {e}"))?;
    let b = branch
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .unwrap_or("main");
    if b.starts_with('-') || b.len() > 200 || b.chars().any(|c| c.is_whitespace()) {
        return Err("초기 브랜치 이름이 올바르지 않습니다".into());
    }
    local(dir, &["init", "-b", b]).map(|_| ())
}

#[derive(Debug, Clone, Serialize)]
pub struct CloneJobView {
    pub id: String,
    pub url: String,
    pub target: String,
    /// running | completed | failed | cancelled
    pub status: String,
    pub progress: String,
    pub error: Option<String>,
    pub project_id: Option<String>,
    pub started_at: String,
    pub ended_at: Option<String>,
}

pub struct CloneJob {
    pub view: Mutex<CloneJobView>,
    cancel: AtomicBool,
}

impl CloneJob {
    pub fn view(&self) -> CloneJobView {
        self.view.lock().unwrap().clone()
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}

/// Target of a clone: must not exist, or be an empty folder. Returns whether it existed.
pub fn check_clone_target(target: &Path) -> Result<bool, String> {
    if !target.is_absolute() {
        return Err("clone 대상은 절대 경로여야 합니다".into());
    }
    if target.exists() {
        let empty = target.is_dir()
            && std::fs::read_dir(target)
                .map(|mut d| d.next().is_none())
                .unwrap_or(false);
        if !empty {
            return Err(format!(
                "대상 폴더가 이미 존재하고 비어 있지 않습니다 (덮어쓰지 않습니다): {}",
                target.display()
            ));
        }
        return Ok(true);
    }
    Ok(false)
}

/// Start `git clone --progress -- <url> <target>` on a thread. `on_done` runs
/// after a successful clone (registers the project); its error fails the job.
pub fn start_clone(
    url: &str,
    target: &Path,
    on_done: Box<dyn FnOnce() -> Result<String, String> + Send>,
) -> Result<Arc<CloneJob>, String> {
    let url = validate_remote_url(url)?;
    let existed = check_clone_target(target)?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("폴더 생성 실패: {e}"))?;
    }
    let job = Arc::new(CloneJob {
        view: Mutex::new(CloneJobView {
            id: uuid::Uuid::new_v4().to_string(),
            url: mask_url(&url),
            target: target.display().to_string(),
            status: "running".into(),
            progress: "clone 시작".into(),
            error: None,
            project_id: None,
            started_at: crate::core::event::now_rfc3339(),
            ended_at: None,
        }),
        cancel: AtomicBool::new(false),
    });
    let mut cmd = hidden_command("git");
    cmd.args([
        "-c",
        "protocol.ext.allow=never",
        "clone",
        "--progress",
        "--",
    ])
    .arg(&url)
    .arg(target)
    .env("GIT_TERMINAL_PROMPT", "0")
    .env("LC_ALL", "C")
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("git을 실행할 수 없습니다: {e}"))?;
    let stderr = child.stderr.take().unwrap();
    let j = job.clone();
    let target = target.to_path_buf();
    std::thread::Builder::new()
        .name("agentdock-git-clone".into())
        .spawn(move || {
            let log = Arc::new(Mutex::new(String::new()));
            let log2 = log.clone();
            let j2 = j.clone();
            let reader = std::thread::spawn(move || {
                let mut r = stderr;
                let mut buf = [0u8; 4096];
                loop {
                    match r.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let chunk = String::from_utf8_lossy(&buf[..n]).into_owned();
                            let mut l = log2.lock().unwrap();
                            l.push_str(&chunk);
                            if l.len() > 64 * 1024 {
                                let cut = l.len() - 32 * 1024;
                                let cut =
                                    (cut..l.len()).find(|i| l.is_char_boundary(*i)).unwrap_or(0);
                                *l = l[cut..].to_string();
                            }
                            if let Some(last) =
                                l.split(['\r', '\n']).rfind(|x| !x.trim().is_empty())
                            {
                                j2.view.lock().unwrap().progress = mask_url(last.trim());
                            }
                        }
                    }
                }
            });
            let status = loop {
                if j.cancel.load(Ordering::Acquire) {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                match child.try_wait() {
                    Ok(Some(st)) => break Some(st),
                    Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                    Err(_) => break None,
                }
            };
            let _ = reader.join();
            let cleanup = |t: &PathBuf| {
                // Only what this clone created: the folder did not exist (or was
                // empty) before, so removing it / its contents loses nothing.
                if existed {
                    if let Ok(rd) = std::fs::read_dir(t) {
                        for e in rd.flatten() {
                            let p = e.path();
                            let _ = if p.is_dir() {
                                std::fs::remove_dir_all(&p)
                            } else {
                                std::fs::remove_file(&p)
                            };
                        }
                    }
                } else {
                    let _ = std::fs::remove_dir_all(t);
                }
            };
            let finish = |status: &str, err: Option<String>| {
                let mut v = j.view.lock().unwrap();
                v.status = status.into();
                v.error = err;
                v.ended_at = Some(crate::core::event::now_rfc3339());
            };
            match status {
                None => {
                    cleanup(&target);
                    finish(
                        "cancelled",
                        Some("사용자가 clone을 취소했습니다 (만든 폴더는 정리했습니다)".into()),
                    );
                }
                Some(st) if !st.success() => {
                    cleanup(&target);
                    let text = log.lock().unwrap().clone();
                    let last: Vec<&str> = text
                        .lines()
                        .filter(|l| !l.trim().is_empty())
                        .rev()
                        .take(4)
                        .collect();
                    let msg = last.into_iter().rev().collect::<Vec<_>>().join("\n");
                    finish(
                        "failed",
                        Some(with_hint(if msg.is_empty() {
                            format!("git clone 실패 ({st})")
                        } else {
                            msg
                        })),
                    );
                }
                Some(_) => match on_done() {
                    Ok(pid) => {
                        j.view.lock().unwrap().project_id = Some(pid);
                        finish("completed", None);
                    }
                    Err(e) => finish(
                        "failed",
                        Some(format!("clone은 완료됐지만 프로젝트 등록 실패: {e}")),
                    ),
                },
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(job)
}

// ---------------------------------------------------------------- overview

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RemoteInfo {
    pub name: String,
    /// Masked (no credentials).
    pub fetch_url: String,
    pub push_url: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BranchInfo {
    pub name: String,
    pub upstream: Option<String>,
    pub current: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RepoOverview {
    pub toplevel: String,
    pub is_repo: bool,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub remotes: Vec<RemoteInfo>,
    pub branches: Vec<BranchInfo>,
    pub changes: Option<git::GitChanges>,
    /// merge | rebase | cherry-pick | None
    pub operation: Option<String>,
    pub conflicted: Vec<String>,
    pub error: Option<String>,
}

pub fn parse_remotes(text: &str) -> Vec<RemoteInfo> {
    let mut out: Vec<RemoteInfo> = vec![];
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let (Some(name), Some(url), Some(kind)) = (it.next(), it.next(), it.next()) else {
            continue;
        };
        let url = mask_url(url);
        let r = match out.iter_mut().find(|r| r.name == name) {
            Some(r) => r,
            None => {
                out.push(RemoteInfo {
                    name: name.into(),
                    fetch_url: String::new(),
                    push_url: String::new(),
                });
                out.last_mut().unwrap()
            }
        };
        if kind.contains("fetch") {
            r.fetch_url = url;
        } else {
            r.push_url = url;
        }
    }
    out
}

pub fn branches(repo: &Path) -> Result<Vec<BranchInfo>, String> {
    let out = local(
        repo,
        &[
            "for-each-ref",
            "--format=%(refname:short)%09%(upstream:short)%09%(HEAD)",
            "refs/heads",
        ],
    )?;
    Ok(out
        .lines()
        .filter_map(|l| {
            let mut p = l.split('\t');
            let name = p.next()?.to_string();
            let up = p.next().filter(|x| !x.is_empty()).map(str::to_string);
            let cur = p.next() == Some("*");
            Some(BranchInfo {
                name,
                upstream: up,
                current: cur,
            })
        })
        .collect())
}

/// In-progress merge/rebase and its conflicted files.
pub fn operation_state(repo: &Path) -> (Option<String>, Vec<String>) {
    let exists = |name: &str| {
        git(repo, &["rev-parse", "--git-path", name])
            .ok()
            .map(|p| {
                let p = PathBuf::from(p.trim());
                if p.is_absolute() {
                    p
                } else {
                    repo.join(p)
                }
            })
            .is_some_and(|p| p.exists())
    };
    let op = if exists("MERGE_HEAD") {
        Some("merge")
    } else if exists("rebase-merge") || exists("rebase-apply") {
        Some("rebase")
    } else if exists("CHERRY_PICK_HEAD") {
        Some("cherry-pick")
    } else {
        None
    };
    let conflicted = git(repo, &["diff", "--name-only", "--diff-filter=U"])
        .map(|o| o.lines().map(str::to_string).collect())
        .unwrap_or_default();
    (op.map(str::to_string), conflicted)
}

pub fn overview(dir: &Path) -> RepoOverview {
    let mut ov = RepoOverview {
        toplevel: dir.display().to_string(),
        is_repo: false,
        branch: None,
        head: None,
        remotes: vec![],
        branches: vec![],
        changes: None,
        operation: None,
        conflicted: vec![],
        error: None,
    };
    if !dir.is_dir() {
        ov.error = Some(format!("폴더가 존재하지 않습니다: {}", dir.display()));
        return ov;
    }
    let top = match git::toplevel(dir) {
        Ok(t) => t,
        Err(e) => {
            ov.error = Some(if e.contains("not a git repository") {
                "Git 저장소가 아닙니다 (init 또는 기존 저장소 연결 필요)".into()
            } else {
                e
            });
            return ov;
        }
    };
    ov.is_repo = true;
    ov.toplevel = top.display().to_string();
    ov.head = git(&top, &["rev-parse", "--verify", "-q", "--short", "HEAD"])
        .ok()
        .map(|h| h.trim().to_string());
    ov.remotes = git(&top, &["remote", "-v"])
        .map(|t| parse_remotes(&t))
        .unwrap_or_default();
    ov.branches = branches(&top).unwrap_or_default();
    match git::changes(&top, git::MAX_CHANGED_FILES) {
        Ok(c) => {
            ov.branch = c.branch.clone();
            ov.changes = Some(c);
        }
        Err(e) => ov.error = Some(e),
    }
    let (op, conflicted) = operation_state(&top);
    ov.operation = op;
    ov.conflicted = conflicted;
    ov
}

// ---------------------------------------------------------------- remotes

pub fn add_remote(repo: &Path, name: &str, url: &str) -> Result<(), String> {
    valid_remote_name(name)?;
    let url = validate_remote_url(url)?;
    local(repo, &["remote", "add", "--", name, &url]).map(|_| ())
}

pub fn set_remote_url(repo: &Path, name: &str, url: &str) -> Result<(), String> {
    valid_remote_name(name)?;
    let url = validate_remote_url(url)?;
    local(repo, &["remote", "set-url", "--", name, &url]).map(|_| ())
}

/// Reachability of a remote (`ls-remote --heads`), separate from the local registration.
pub fn check_remote(repo: &Path, name: &str) -> Result<usize, String> {
    valid_remote_name(name)?;
    let out = git_timeout(
        repo,
        &["ls-remote", "--heads", name],
        Duration::from_secs(30),
    )?;
    Ok(out.lines().count())
}

pub fn fetch(repo: &Path, remote: &str) -> Result<String, String> {
    valid_remote_name(remote)?;
    git_timeout(repo, &["fetch", "--prune", remote], NETWORK_TIMEOUT).map(|o| {
        if o.trim().is_empty() {
            "fetch 완료".into()
        } else {
            o
        }
    })
}

// ---------------------------------------------------------------- branches

pub fn create_branch(
    repo: &Path,
    name: &str,
    base: Option<&str>,
    switch: bool,
) -> Result<(), String> {
    valid_branch(repo, name)?;
    let base = base.map(str::trim).filter(|b| !b.is_empty());
    if let Some(b) = base {
        if b.starts_with('-') {
            return Err("기준이 올바르지 않습니다".into());
        }
    }
    let mut args = vec!["branch", "--", name];
    if let Some(b) = base {
        args.push(b);
    }
    // `branch` refuses an existing name (no -f): nothing is overwritten.
    local(repo, &args)?;
    if switch {
        switch_branch(repo, name)?;
    }
    Ok(())
}

/// `git switch <branch>` (no --force / --discard-changes: git refuses when
/// uncommitted changes would be overwritten, and carries the others along).
pub fn switch_branch(repo: &Path, name: &str) -> Result<(), String> {
    valid_branch(repo, name)?;
    local(repo, &["switch", "--no-guess", name]).map(|_| ())
}

// ---------------------------------------------------------------- index / commit

pub fn stage(repo: &Path, paths: &[String]) -> Result<(), String> {
    if paths.is_empty() {
        return Err("선택한 파일이 없습니다".into());
    }
    let paths: Vec<String> = paths
        .iter()
        .map(|p| valid_rel_path(p))
        .collect::<Result<_, _>>()?;
    let mut args = vec!["add", "--"];
    args.extend(paths.iter().map(String::as_str));
    local(repo, &args).map(|_| ())
}

/// Remove from the index only; the working-tree files are not touched.
pub fn unstage(repo: &Path, paths: &[String]) -> Result<(), String> {
    if paths.is_empty() {
        return Err("선택한 파일이 없습니다".into());
    }
    let paths: Vec<String> = paths
        .iter()
        .map(|p| valid_rel_path(p))
        .collect::<Result<_, _>>()?;
    let has_head = git(repo, &["rev-parse", "--verify", "-q", "HEAD"]).is_ok();
    let mut args: Vec<&str> = if has_head {
        vec!["restore", "--staged", "--"]
    } else {
        vec!["rm", "--cached", "-q", "--"]
    };
    args.extend(paths.iter().map(String::as_str));
    local(repo, &args).map(|_| ())
}

#[derive(Debug, Clone, Serialize)]
pub struct DiffText {
    pub text: String,
    pub truncated: bool,
}

fn clip(t: String) -> DiffText {
    if t.len() > MAX_DIFF_BYTES {
        let mut cut = MAX_DIFF_BYTES;
        while !t.is_char_boundary(cut) {
            cut -= 1;
        }
        DiffText {
            text: t[..cut].to_string(),
            truncated: true,
        }
    } else {
        DiffText {
            text: t,
            truncated: false,
        }
    }
}

/// Staged (`cached = true`) or unstaged diff, optionally of one file.
pub fn diff(repo: &Path, cached: bool, path: Option<&str>) -> Result<DiffText, String> {
    let mut args = vec!["--no-optional-locks", "diff", "--no-color", "--no-ext-diff"];
    if cached {
        args.push("--cached");
    }
    let p;
    if let Some(x) = path {
        p = valid_rel_path(x)?;
        args.push("--");
        args.push(&p);
    }
    Ok(clip(local(repo, &args)?))
}

pub fn commit(repo: &Path, message: &str) -> Result<String, String> {
    let msg = message.trim();
    if msg.is_empty() || msg.len() > 10_000 || msg.contains('\0') {
        return Err("커밋 메시지를 입력하세요".into());
    }
    let staged = local(repo, &["diff", "--cached", "--name-only"])?;
    if staged.trim().is_empty() {
        return Err("stage된 변경이 없습니다 — 커밋할 파일을 먼저 stage하세요".into());
    }
    local(repo, &["commit", "-m", msg]).map_err(|e| {
        if e.contains("Please tell me who you are") || e.contains("user.email") {
            format!(
                "{e}\n→ Git 사용자 정보가 없습니다: git config user.name / user.email을 설정하세요"
            )
        } else {
            e
        }
    })?;
    Ok(git(repo, &["rev-parse", "--short", "HEAD"])?
        .trim()
        .to_string())
}

// ---------------------------------------------------------------- pull / push

/// `mode`: ff-only (default) | merge | rebase. Conflicts leave the operation in
/// progress (shown with its files); nothing is aborted automatically.
pub fn pull(repo: &Path, remote: &str, branch: &str, mode: &str) -> Result<String, String> {
    valid_remote_name(remote)?;
    valid_branch(repo, branch)?;
    let flag = match mode {
        "ff-only" | "" => "--ff-only",
        "merge" => "--no-rebase",
        "rebase" => "--rebase",
        other => return Err(format!("알 수 없는 pull 방식: {other}")),
    };
    if mode == "rebase" {
        let c = git::changes(repo, 0)?;
        if c.total > 0 {
            return Err(format!(
                "커밋되지 않은 변경 {}개가 있어 rebase pull을 하지 않습니다 (커밋하거나 ff-only/merge를 사용하세요)",
                c.total
            ));
        }
    }
    match git_timeout(
        repo,
        &["pull", flag, "--no-edit", remote, branch],
        NETWORK_TIMEOUT,
    ) {
        Ok(o) => Ok(if o.trim().is_empty() {
            "pull 완료".into()
        } else {
            o
        }),
        Err(e) => {
            let (op, files) = operation_state(repo);
            if op.is_some() || !files.is_empty() {
                Err(format!(
                    "{e}\n→ 충돌로 {} 중단 상태입니다. 충돌 파일: {}. 해결 후 stage·commit 하거나 '진행 중 작업 중단'을 선택하세요.",
                    op.unwrap_or_else(|| "pull".into()),
                    files.join(", ")
                ))
            } else if e.contains("Not possible to fast-forward")
                || e.contains("not possible to fast-forward")
            {
                Err(format!("{e}\n→ fast-forward가 불가능합니다. merge 또는 rebase 방식을 명시해 다시 pull하세요."))
            } else {
                Err(e)
            }
        }
    }
}

/// Push without force. `set_upstream` adds `-u`.
pub fn push(repo: &Path, remote: &str, branch: &str, set_upstream: bool) -> Result<String, String> {
    valid_remote_name(remote)?;
    valid_branch(repo, branch)?;
    let mut args = vec!["push"];
    if set_upstream {
        args.push("-u");
    }
    args.extend(["--", remote, branch]);
    git_timeout(repo, &args, NETWORK_TIMEOUT).map(|o| {
        if o.trim().is_empty() {
            "push 완료".into()
        } else {
            o
        }
    })
    .map_err(|e| {
        if e.contains("rejected") || e.contains("non-fast-forward") {
            format!("{e}\n→ 원격에 새 커밋이 있어 거부되었습니다. pull로 통합한 뒤 다시 push하세요 (force push는 지원하지 않습니다).")
        } else {
            e
        }
    })
}

/// Abort an in-progress merge/rebase (explicit user action only).
pub fn abort_operation(repo: &Path) -> Result<String, String> {
    match operation_state(repo).0.as_deref() {
        Some("merge") => local(repo, &["merge", "--abort"]),
        Some("rebase") => local(repo, &["rebase", "--abort"]),
        Some("cherry-pick") => local(repo, &["cherry-pick", "--abort"]),
        _ => Err("진행 중인 merge/rebase가 없습니다".into()),
    }
}

// ---------------------------------------------------------------- task branch integration

#[derive(Debug, Clone, Serialize)]
pub struct MergePreview {
    pub branch: String,
    pub target: String,
    pub commits: Vec<String>,
    /// `git diff --name-status target...branch`
    pub files: Vec<git::ChangedFile>,
    /// None: could not be predicted (git < 2.38).
    pub conflicts: Option<Vec<String>>,
    pub target_dirty: usize,
    pub target_checked_out: bool,
    pub note: Option<String>,
}

pub fn merge_preview(repo: &Path, branch: &str, target: &str) -> Result<MergePreview, String> {
    valid_branch(repo, branch)?;
    valid_branch(repo, target)?;
    let commits = local(
        repo,
        &[
            "log",
            "--oneline",
            "--no-decorate",
            "-n",
            "100",
            &format!("{target}..{branch}"),
        ],
    )?
    .lines()
    .map(str::to_string)
    .collect();
    let files = local(
        repo,
        &[
            "diff",
            "--name-status",
            "--no-renames",
            &format!("{target}...{branch}"),
        ],
    )?
    .lines()
    .filter_map(|l| {
        let (st, p) = l.split_once('\t')?;
        Some(git::ChangedFile {
            status: st.to_string(),
            path: p.to_string(),
        })
    })
    .collect();
    let conflicts = match git_timeout(
        repo,
        &[
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            target,
            branch,
        ],
        Duration::from_secs(60),
    ) {
        Ok(_) => Some(vec![]),
        Err(e) if e.contains("usage:") || e.contains("unknown option") => None,
        Err(e) => {
            // Exit 1 with "<tree>\n<conflicted files…>" on conflicts.
            let lines: Vec<String> = e
                .lines()
                .skip(1)
                .filter(|l| !l.trim().is_empty() && !l.starts_with('→'))
                .map(str::to_string)
                .collect();
            Some(lines)
        }
    };
    let current = git::changes(repo, 0)?;
    let checked_out = current.branch.as_deref() == Some(target);
    Ok(MergePreview {
        branch: branch.into(),
        target: target.into(),
        commits,
        files,
        conflicts,
        target_dirty: current.total,
        target_checked_out: checked_out,
        note: None,
    })
}

/// Merge `branch` into the checked-out `target` of `repo` (`--no-ff`). Refused
/// when the working tree has uncommitted changes (the user's work is never at
/// risk) or `target` is not checked out. On conflict the merge stays in
/// progress and the conflicted files are returned in the error.
pub fn merge_branch(repo: &Path, branch: &str, target: &str) -> Result<String, String> {
    valid_branch(repo, branch)?;
    valid_branch(repo, target)?;
    let c = git::changes(repo, 0)?;
    if c.branch.as_deref() != Some(target) {
        return Err(format!(
            "통합 대상 브랜치 '{target}'가 체크아웃되어 있지 않습니다 (현재: {}). 먼저 전환하세요.",
            c.branch.unwrap_or_else(|| "detached".into())
        ));
    }
    if c.total > 0 {
        return Err(format!(
            "커밋되지 않은 변경 {}개가 있어 통합하지 않습니다 (사용자 변경 보호). 먼저 커밋하세요.",
            c.total
        ));
    }
    match local(repo, &["merge", "--no-ff", "--no-edit", "--", branch]) {
        Ok(o) => Ok(o),
        Err(e) => {
            let (op, files) = operation_state(repo);
            if op.as_deref() == Some("merge") {
                Err(format!(
                    "{e}\n→ 충돌 파일: {}. 해결 후 stage·commit 하거나 '진행 중 작업 중단'으로 merge를 취소하세요.",
                    files.join(", ")
                ))
            } else {
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn url_validation_and_masking() {
        for ok in [
            "https://github.com/o/r.git",
            "ssh://git@github.com/o/r.git",
            "git@github.com:o/r.git",
            // Git runs on the host: a local path must be absolute there.
            if cfg!(windows) {
                r"C:\tmp\remote.git"
            } else {
                "/tmp/remote.git"
            },
            "file:///tmp/remote.git",
        ] {
            assert!(validate_remote_url(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "-uhttps://x",
            "https://user:tok@github.com/o/r",
            "https://tok@github.com/o/r",
            "ext::sh -c touch% /tmp/pwned",
            "https://github.com/o/r --upload-pack=x",
            "relative/path",
        ] {
            assert!(validate_remote_url(bad).is_err(), "{bad}");
        }
        assert_eq!(
            mask_url("fatal: https://me:secret@host/x failed"),
            "fatal: https://***@host/x failed"
        );
        assert!(auth_hint("fatal: Authentication failed for 'https://x'").is_some());
        assert!(valid_rel_path("../x").is_err());
        assert!(valid_rel_path("-x").is_err());
        assert_eq!(valid_rel_path("a/b.txt").unwrap(), "a/b.txt");
    }

    fn sh(dir: &Path, args: &[&str]) -> String {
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
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn wait_job(j: &CloneJob) -> CloneJobView {
        let t0 = Instant::now();
        while j.view().status == "running" && t0.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(50));
        }
        j.view()
    }

    /// Full user flow against a temporary local bare remote: init, remote,
    /// stage/unstage, commit, push, clone (+ refusal of a non-empty target),
    /// fetch, pull (ff-only refusal, merge with conflict), merge preview and
    /// task-branch merge with dirty-tree protection.
    #[test]
    fn git_ops_against_local_bare_remote() {
        if Command::new("git").arg("--version").output().is_err() {
            eprintln!("SKIPPED: git not found");
            return;
        }
        let base = std::env::temp_dir().join(format!("agentdock-gitops-{}", uuid::Uuid::new_v4()));
        let bare = base.join("remote.git");
        std::fs::create_dir_all(&bare).unwrap();
        sh(&bare, &["init", "-q", "--bare", "-b", "main"]);
        let a = base.join("a");
        init(&a, Some("main")).unwrap();
        assert!(init(&a, None).is_err(), "re-init refused");
        sh(&a, &["config", "user.email", "t@example.com"]);
        sh(&a, &["config", "user.name", "t"]);
        add_remote(&a, "origin", &bare.to_string_lossy()).unwrap();
        assert!(add_remote(&a, "origin", &bare.to_string_lossy()).is_err());
        assert_eq!(check_remote(&a, "origin").unwrap(), 0);
        assert!(check_remote(&a, "nope").is_err());

        std::fs::write(a.join("f.txt"), "1\n").unwrap();
        std::fs::write(a.join("g.txt"), "g\n").unwrap();
        assert!(commit(&a, "empty").is_err(), "nothing staged");
        stage(&a, &["f.txt".into(), "g.txt".into()]).unwrap();
        unstage(&a, &["g.txt".into()]).unwrap(); // no HEAD yet: rm --cached
        assert!(a.join("g.txt").is_file(), "unstage keeps the file");
        assert!(diff(&a, true, None).unwrap().text.contains("f.txt"));
        let h = commit(&a, "first").unwrap();
        assert!(!h.is_empty());
        let ov = overview(&a);
        assert!(ov.is_repo);
        assert_eq!(ov.branch.as_deref(), Some("main"));
        assert_eq!(ov.remotes[0].name, "origin");
        assert_eq!(ov.changes.as_ref().unwrap().total, 1, "g.txt untracked");
        push(&a, "origin", "main", true).unwrap();

        // Clone into a fresh folder; a non-empty target is refused.
        let b = base.join("b");
        let job = start_clone(&bare.to_string_lossy(), &b, Box::new(|| Ok("pid".into()))).unwrap();
        let v = wait_job(&job);
        assert_eq!(v.status, "completed", "{:?}", v.error);
        assert_eq!(v.project_id.as_deref(), Some("pid"));
        // The clone follows the user's git config (core.autocrlf=true on
        // Windows checks out CRLF), so compare content, not line endings.
        assert_eq!(
            std::fs::read_to_string(b.join("f.txt"))
                .unwrap()
                .replace("\r\n", "\n"),
            "1\n"
        );
        assert!(start_clone(&bare.to_string_lossy(), &b, Box::new(|| Ok(String::new()))).is_err());
        let bad = start_clone(
            &base.join("missing.git").to_string_lossy(),
            &base.join("c"),
            Box::new(|| Ok(String::new())),
        )
        .unwrap();
        let v = wait_job(&bad);
        assert_eq!(v.status, "failed");
        assert!(!base.join("c").exists(), "failed clone cleaned up");
        sh(&b, &["config", "user.email", "t@example.com"]);
        sh(&b, &["config", "user.name", "t"]);

        // Diverge: both edit f.txt.
        std::fs::write(a.join("f.txt"), "from a\n").unwrap();
        stage(&a, &["f.txt".into()]).unwrap();
        commit(&a, "a edit").unwrap();
        push(&a, "origin", "main", false).unwrap();
        std::fs::write(b.join("f.txt"), "from b\n").unwrap();
        stage(&b, &["f.txt".into()]).unwrap();
        commit(&b, "b edit").unwrap();
        assert!(
            push(&b, "origin", "main", false)
                .unwrap_err()
                .contains("pull"),
            "non-ff push rejected"
        );
        fetch(&b, "origin").unwrap();
        assert!(pull(&b, "origin", "main", "ff-only").is_err());
        let e = pull(&b, "origin", "main", "merge").unwrap_err();
        assert!(e.contains("f.txt"), "{e}");
        let (op, files) = operation_state(&b);
        assert_eq!(op.as_deref(), Some("merge"));
        assert_eq!(files, vec!["f.txt".to_string()]);
        abort_operation(&b).unwrap();
        assert_eq!(operation_state(&b).0, None);
        // Checked-out content may be CRLF on Windows (core.autocrlf).
        assert_eq!(
            std::fs::read_to_string(b.join("f.txt"))
                .unwrap()
                .replace("\r\n", "\n"),
            "from b\n"
        );

        // Task branch integration.
        create_branch(&a, "agent/t1", None, false).unwrap();
        assert!(
            create_branch(&a, "agent/t1", None, false).is_err(),
            "existing branch kept"
        );
        switch_branch(&a, "agent/t1").unwrap();
        std::fs::write(a.join("new.txt"), "task\n").unwrap();
        stage(&a, &["new.txt".into()]).unwrap();
        commit(&a, "task work").unwrap();
        switch_branch(&a, "main").unwrap();
        let pv = merge_preview(&a, "agent/t1", "main").unwrap();
        assert_eq!(pv.commits.len(), 1);
        assert!(pv.files.iter().any(|f| f.path == "new.txt"));
        if let Some(c) = &pv.conflicts {
            assert!(c.is_empty(), "{c:?}");
        }
        // Untracked g.txt makes the tree dirty: refused, nothing changed.
        assert!(merge_branch(&a, "agent/t1", "main")
            .unwrap_err()
            .contains("커밋되지 않은"));
        stage(&a, &["g.txt".into()]).unwrap();
        commit(&a, "g").unwrap();
        merge_branch(&a, "agent/t1", "main").unwrap();
        assert!(a.join("new.txt").is_file());
        let log = sh(&a, &["log", "--oneline", "-n", "1"]);
        assert!(log.contains("Merge"), "{log}");
        let _ = std::fs::remove_dir_all(&base);
    }
}
