//! Git workspace safety (PRD FR-09, Phase 5).
//!
//! What AgentDock does with Git — and nothing else:
//! * read: `rev-parse`, `status --porcelain`, `worktree list --porcelain`,
//!   `show-ref`, `check-ref-format`;
//! * create a worktree on a **new** branch: `git worktree add -b <new> <path> <base>`
//!   (existing branches, files and worktrees are never touched);
//! * remove a linked worktree with `git worktree remove <path>` **without**
//!   `--force`, only when it has no changes (git itself refuses otherwise).
//!   Its branch is kept.
//!
//! Write operations the user starts explicitly in the project screen (init,
//! clone, remote, fetch, branch, stage, commit, pull, push, task-branch merge)
//! live in `git_ops`. Never, anywhere: reset --hard, clean, force push,
//! discarding uncommitted changes, `--force` worktree removal.

use std::path::{Path, PathBuf};

use serde::Serialize;

use super::hidden_command;

/// Max changed files returned by [`changes`].
pub const MAX_CHANGED_FILES: usize = 500;

pub(crate) fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let o = hidden_command("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| format!("git을 실행할 수 없습니다: {e}"))?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
        Err(if err.is_empty() {
            format!("git {} failed ({})", args.join(" "), o.status)
        } else {
            err.chars().take(500).collect()
        })
    }
}

/// Normalised path for comparisons (case-insensitive on Windows paths).
pub fn norm(p: &str) -> String {
    let s = p.trim().replace('\\', "/");
    let s = s.trim_end_matches('/').to_string();
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s
    }
}

/// Host path as the filesystem sees it, for comparisons: symlinks and (Windows)
/// 8.3 short names such as `C:\Users\RUNNER~1` are resolved, so two spellings of
/// one folder compare equal. A path that does not exist yet (a worktree target)
/// resolves its longest existing ancestor and keeps the rest. Paths that are not
/// absolute on this host (e.g. WSL paths `/home/...` seen from Windows) and paths
/// without any existing ancestor are returned unchanged.
pub fn resolve(p: &str) -> String {
    let path = Path::new(p.trim());
    if p.trim().is_empty() || !path.is_absolute() {
        return p.to_string();
    }
    let mut rest: Vec<&std::ffi::OsStr> = vec![];
    let mut cur = Some(path);
    while let Some(c) = cur {
        if let Ok(real) = std::fs::canonicalize(c) {
            let mut out = real;
            for part in rest.iter().rev() {
                out.push(part);
            }
            return strip_verbatim(&out.to_string_lossy());
        }
        match c.file_name() {
            Some(name) => rest.push(name),
            // `..` / root component: give up rather than guess.
            None => break,
        }
        cur = c.parent();
    }
    p.to_string()
}

/// `\\?\C:\x` → `C:\x`, `\\?\UNC\srv\share` → `\\srv\share` (canonicalize on Windows).
fn strip_verbatim(s: &str) -> String {
    if let Some(r) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{r}")
    } else if let Some(r) = s.strip_prefix(r"\\?\") {
        r.to_string()
    } else {
        s.to_string()
    }
}

/// Same folder (after `resolve`).
pub fn same_path(a: &str, b: &str) -> bool {
    norm(a) == norm(b) || norm(&resolve(a)) == norm(&resolve(b))
}

/// `inner` equals `outer` or lies inside it (after `resolve`, so an alias of
/// `outer` cannot get around the check).
pub fn path_within(inner: &str, outer: &str) -> bool {
    let within =
        |i: String, o: String| !o.is_empty() && (i == o || i.starts_with(&format!("{o}/")));
    within(norm(inner), norm(outer)) || within(norm(&resolve(inner)), norm(&resolve(outer)))
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct WorktreeInfo {
    pub path: String,
    pub head: Option<String>,
    /// Short branch name; None when detached.
    pub branch: Option<String>,
    pub detached: bool,
    /// The main working tree (the repository itself).
    pub is_main: bool,
    pub locked: bool,
    pub prunable: bool,
    pub bare: bool,
    pub exists: bool,
    /// Uncommitted changes (None if the status could not be read).
    pub changed_files: Option<usize>,
}

/// Parse `git worktree list --porcelain`.
pub fn parse_worktree_list(text: &str) -> Vec<WorktreeInfo> {
    let mut out: Vec<WorktreeInfo> = vec![];
    for line in text.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            out.push(WorktreeInfo {
                path: p.to_string(),
                head: None,
                branch: None,
                detached: false,
                is_main: out.is_empty(),
                locked: false,
                prunable: false,
                bare: false,
                exists: true,
                changed_files: None,
            });
            continue;
        }
        let Some(w) = out.last_mut() else { continue };
        if let Some(h) = line.strip_prefix("HEAD ") {
            w.head = Some(h.to_string());
        } else if let Some(b) = line.strip_prefix("branch ") {
            w.branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
        } else if line == "detached" {
            w.detached = true;
        } else if line == "bare" {
            w.bare = true;
        } else if line == "locked" || line.starts_with("locked ") {
            w.locked = true;
        } else if line == "prunable" || line.starts_with("prunable ") {
            w.prunable = true;
        }
    }
    out
}

/// Top level of the working tree that contains `dir`.
pub fn toplevel(dir: &Path) -> Result<PathBuf, String> {
    Ok(PathBuf::from(
        git(dir, &["rev-parse", "--show-toplevel"])?.trim(),
    ))
}

pub fn list_worktrees(repo: &Path, with_status: bool) -> Result<Vec<WorktreeInfo>, String> {
    let mut list = parse_worktree_list(&git(repo, &["worktree", "list", "--porcelain"])?);
    for w in list.iter_mut() {
        w.exists = Path::new(&w.path).is_dir();
        if with_status && w.exists && !w.bare {
            w.changed_files = changes(Path::new(&w.path), 0).ok().map(|c| c.total);
        }
    }
    Ok(list)
}

#[derive(Debug, Clone, Serialize, serde::Deserialize, PartialEq)]
pub struct ChangedFile {
    /// Two-letter porcelain status, e.g. " M", "??", "A ".
    pub status: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GitChanges {
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub total: usize,
    pub files: Vec<ChangedFile>,
    pub truncated: bool,
}

/// Parse `git status --porcelain=v1 -b`.
pub fn parse_status(text: &str, limit: usize) -> GitChanges {
    let mut c = GitChanges {
        branch: None,
        upstream: None,
        ahead: 0,
        behind: 0,
        total: 0,
        files: vec![],
        truncated: false,
    };
    for line in text.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            let (refs, track) = match h.find(" [") {
                Some(i) => (&h[..i], Some(h[i + 2..].trim_end_matches(']'))),
                None => (h, None),
            };
            let (b, up) = match refs.split_once("...") {
                Some((b, u)) => (b, Some(u)),
                None => (refs, None),
            };
            let b = b.strip_prefix("No commits yet on ").unwrap_or(b);
            if !b.starts_with("HEAD (no branch)") {
                c.branch = Some(b.to_string());
            }
            c.upstream = up.map(str::to_string);
            for part in track.unwrap_or("").split(", ") {
                if let Some(n) = part.strip_prefix("ahead ") {
                    c.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = part.strip_prefix("behind ") {
                    c.behind = n.parse().unwrap_or(0);
                }
            }
            continue;
        }
        if line.len() < 4 {
            continue;
        }
        c.total += 1;
        if c.files.len() < limit {
            c.files.push(ChangedFile {
                status: line[..2].to_string(),
                path: line[3..].to_string(),
            });
        } else {
            c.truncated = true;
        }
    }
    c
}

/// Uncommitted changes of the working tree at `dir` (read-only).
pub fn changes(dir: &Path, limit: usize) -> Result<GitChanges, String> {
    if !dir.is_dir() {
        return Err(format!("폴더가 존재하지 않습니다: {}", dir.display()));
    }
    // --no-optional-locks: a status query must not rewrite the index.
    let text = git(
        dir,
        &["--no-optional-locks", "status", "--porcelain=v1", "-b"],
    )?;
    Ok(parse_status(&text, limit.min(MAX_CHANGED_FILES)))
}

/// Working-tree state when a session started: the reference point for result
/// review ("changed since the start" vs "already changed before").
#[derive(Debug, Clone, Serialize, serde::Deserialize, PartialEq)]
pub struct GitBaseline {
    pub toplevel: String,
    pub head: Option<String>,
    pub branch: Option<String>,
    /// Paths that already had uncommitted changes (incl. untracked) at the start.
    pub dirty: Vec<String>,
    /// More dirty files than recorded.
    pub truncated: bool,
    pub captured_at: String,
}

/// Capture a baseline for `dir` if it is inside a Git work tree (read-only).
pub fn baseline(dir: &Path) -> Option<GitBaseline> {
    if !dir.is_dir() {
        return None;
    }
    let top = git(dir, &["rev-parse", "--show-toplevel"]).ok()?;
    let top = top.trim().to_string();
    let head = git(dir, &["rev-parse", "--verify", "-q", "HEAD"])
        .ok()
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty());
    let st = changes(Path::new(&top), MAX_CHANGED_FILES).ok()?;
    Some(GitBaseline {
        toplevel: top,
        head,
        branch: st.branch,
        dirty: st.files.into_iter().map(|f| f.path).collect(),
        truncated: st.truncated,
        captured_at: crate::core::event::now_rfc3339(),
    })
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FileDiff {
    pub path: String,
    /// "diff" (tracked file vs HEAD), "untracked" (new file preview) or "none".
    pub mode: String,
    pub text: String,
    pub truncated: bool,
}

const MAX_DIFF_BYTES: usize = 256 * 1024;

/// Read-only diff of one file of the work tree at `dir` against HEAD
/// (staged + unstaged). Untracked files get a content preview. Never writes
/// to the repository (no index refresh, no checkout).
pub fn diff_file(dir: &Path, rel: &str) -> Result<FileDiff, String> {
    let rel = rel.trim().trim_matches('"');
    if rel.is_empty()
        || Path::new(rel).is_absolute()
        || rel.split(['/', '\\']).any(|c| c == "..")
        || rel.starts_with('-')
    {
        return Err(format!("허용되지 않는 경로입니다: {rel}"));
    }
    // Renames are shown as "old -> new" by porcelain v1.
    let rel = rel.rsplit(" -> ").next().unwrap_or(rel);
    let top = PathBuf::from(git(dir, &["rev-parse", "--show-toplevel"])?.trim());
    let has_head = git(&top, &["rev-parse", "--verify", "-q", "HEAD"]).is_ok();
    let tracked = git(
        &top,
        &[
            "--no-optional-locks",
            "ls-files",
            "--error-unmatch",
            "--",
            rel,
        ],
    )
    .is_ok();
    let clip = |t: String| -> (String, bool) {
        if t.len() > MAX_DIFF_BYTES {
            let mut cut = MAX_DIFF_BYTES;
            while !t.is_char_boundary(cut) {
                cut -= 1;
            }
            (t[..cut].to_string(), true)
        } else {
            (t, false)
        }
    };
    if tracked {
        let args: Vec<&str> = if has_head {
            vec![
                "--no-optional-locks",
                "diff",
                "--no-color",
                "--no-ext-diff",
                "HEAD",
                "--",
                rel,
            ]
        } else {
            vec![
                "--no-optional-locks",
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--cached",
                "--",
                rel,
            ]
        };
        let (text, truncated) = clip(git(&top, &args)?);
        return Ok(FileDiff {
            path: rel.to_string(),
            mode: if text.trim().is_empty() {
                "none"
            } else {
                "diff"
            }
            .into(),
            text,
            truncated,
        });
    }
    let full = top.join(rel);
    if !full.is_file() {
        return Ok(FileDiff {
            path: rel.to_string(),
            mode: "none".into(),
            text: String::new(),
            truncated: false,
        });
    }
    let bytes = std::fs::read(&full).map_err(|e| e.to_string())?;
    let text = match String::from_utf8(bytes) {
        Ok(t) => t,
        Err(_) => "(바이너리 파일 — 내용 미리보기 없음)".into(),
    };
    let (text, truncated) = clip(text);
    Ok(FileDiff {
        path: rel.to_string(),
        mode: "untracked".into(),
        text,
        truncated,
    })
}

/// Commits reachable from HEAD but not from `base` (oldest last), at most 50.
pub fn commits_since(dir: &Path, base: &str) -> Result<Vec<String>, String> {
    if base.is_empty() || !base.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("invalid base commit".into());
    }
    let out = git(
        dir,
        &[
            "log",
            "--oneline",
            "--no-decorate",
            "-n",
            "50",
            &format!("{base}..HEAD"),
        ],
    )?;
    Ok(out.lines().map(str::to_string).collect())
}

fn valid_branch_name(repo: &Path, branch: &str) -> Result<(), String> {
    if branch.is_empty() || branch.len() > 200 || branch.starts_with('-') {
        return Err("브랜치 이름이 올바르지 않습니다".into());
    }
    git(repo, &["check-ref-format", "--branch", branch])
        .map(|_| ())
        .map_err(|_| format!("브랜치 이름이 올바르지 않습니다: {branch}"))
}

fn branch_exists(repo: &Path, branch: &str) -> bool {
    git(
        repo,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .is_ok()
}

/// Default location of a new worktree: `<repo parent>/<repo name>.worktrees/<branch>`.
pub fn suggest_worktree_path(repo: &Path, branch: &str) -> PathBuf {
    let name = repo
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".into());
    let safe: String = branch
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '-'
            }
        })
        .collect();
    repo.parent()
        .unwrap_or(repo)
        .join(format!("{name}.worktrees"))
        .join(safe.trim_matches('.'))
}

/// Create a linked worktree on a **new** branch. Nothing existing is modified:
/// the branch must not exist and the target folder must not exist (or be empty).
pub fn create_worktree(
    repo: &Path,
    branch: &str,
    path: Option<&Path>,
    base: Option<&str>,
) -> Result<WorktreeInfo, String> {
    let repo = toplevel(repo)?;
    let branch = branch.trim();
    valid_branch_name(&repo, branch)?;
    if branch_exists(&repo, branch) {
        return Err(format!(
            "브랜치 '{branch}'가 이미 존재합니다. 기존 브랜치는 보호를 위해 사용하지 않습니다 — 새 이름을 입력하세요"
        ));
    }
    let base = base
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .unwrap_or("HEAD");
    if base.starts_with('-') || base.len() > 200 {
        return Err("기준 커밋이 올바르지 않습니다".into());
    }
    git(
        &repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{base}^{{commit}}"),
        ],
    )
    .map_err(|_| format!("기준 커밋을 찾을 수 없습니다: {base}"))?;
    let target = match path {
        Some(p) => p.to_path_buf(),
        None => suggest_worktree_path(&repo, branch),
    };
    if !target.is_absolute() {
        return Err("Worktree 경로는 절대 경로여야 합니다".into());
    }
    if target.exists() {
        let empty = target.is_dir()
            && std::fs::read_dir(&target)
                .map(|mut d| d.next().is_none())
                .unwrap_or(false);
        if !empty {
            return Err(format!(
                "대상 폴더가 이미 존재합니다 (덮어쓰지 않습니다): {}",
                target.display()
            ));
        }
    }
    if path_within(&target.to_string_lossy(), &repo.to_string_lossy()) {
        return Err("Worktree는 원본 저장소 폴더 밖에 만들어야 합니다".into());
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("폴더 생성 실패: {e}"))?;
    }
    let target_s = target.to_string_lossy().into_owned();
    git(&repo, &["worktree", "add", "-b", branch, &target_s, base])?;
    list_worktrees(&repo, true)?
        .into_iter()
        // The branch is new, so it identifies the worktree (paths may differ by symlinks).
        .find(|w| w.branch.as_deref() == Some(branch))
        .ok_or_else(|| "worktree was created but is not listed".into())
}

/// Remove a linked (non-main) worktree that has no uncommitted changes.
/// Uses `git worktree remove` without `--force`; the branch is kept.
pub fn remove_worktree(repo: &Path, path: &str) -> Result<(), String> {
    let repo = toplevel(repo)?;
    let list = list_worktrees(&repo, false)?;
    let Some(w) = list.iter().find(|w| same_path(&w.path, path)) else {
        return Err("이 저장소의 Worktree가 아닙니다".into());
    };
    if w.is_main {
        return Err("원본 작업 공간(main worktree)은 제거할 수 없습니다".into());
    }
    if w.locked {
        return Err("잠긴 Worktree는 제거하지 않습니다".into());
    }
    if w.exists {
        let c = changes(Path::new(&w.path), 0)?;
        if c.total > 0 {
            return Err(format!(
                "커밋되지 않은 변경 사항 {}개가 있어 제거하지 않습니다",
                c.total
            ));
        }
    }
    git(&repo, &["worktree", "remove", &w.path]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn parses_worktree_porcelain() {
        let text = "worktree /r/main\nHEAD abc\nbranch refs/heads/main\n\nworktree /r/wt\nHEAD def\nbranch refs/heads/feature/x\nlocked reason\n\nworktree /r/old\nHEAD 123\ndetached\nprunable gitdir file points to non-existent location\n";
        let l = parse_worktree_list(text);
        assert_eq!(l.len(), 3);
        assert!(l[0].is_main && !l[1].is_main);
        assert_eq!(l[1].branch.as_deref(), Some("feature/x"));
        assert!(l[1].locked);
        assert!(l[2].detached && l[2].prunable && l[2].branch.is_none());
    }

    #[test]
    fn parses_status() {
        let c = parse_status(
            "## main...origin/main [ahead 2, behind 1]\n M src/a.rs\n?? new.txt\nR  old -> new\n",
            2,
        );
        assert_eq!(c.branch.as_deref(), Some("main"));
        assert_eq!(c.upstream.as_deref(), Some("origin/main"));
        assert_eq!((c.ahead, c.behind), (2, 1));
        assert_eq!(c.total, 3);
        assert_eq!(c.files.len(), 2);
        assert!(c.truncated);
        assert_eq!(
            c.files[0],
            ChangedFile {
                status: " M".into(),
                path: "src/a.rs".into()
            }
        );
        let c = parse_status("## No commits yet on main\n", 10);
        assert_eq!(c.branch.as_deref(), Some("main"));
        assert_eq!(c.total, 0);
        assert!(parse_status("## HEAD (no branch)\n", 10).branch.is_none());
    }

    #[test]
    fn path_helpers() {
        assert!(path_within("/a/b/c", "/a/b"));
        assert!(path_within("/a/b/", "/a/b"));
        assert!(!path_within("/a/bc", "/a/b"));
        let p = suggest_worktree_path(Path::new("/src/app"), "feature/login x");
        assert_eq!(p, Path::new("/src/app.worktrees/feature-login-x"));
    }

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

    /// TC-07 building blocks on a real repository: create/list/remove worktrees,
    /// original branch and uncommitted files are never touched.
    #[test]
    fn worktree_lifecycle_protects_original() {
        if Command::new("git").arg("--version").output().is_err() {
            eprintln!("SKIPPED: git not found");
            return;
        }
        let base = std::env::temp_dir().join(format!("agentdock-git-{}", uuid::Uuid::new_v4()));
        let repo = base.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        sh(&repo, &["init", "-q", "-b", "main"]);
        sh(&repo, &["config", "user.email", "t@example.com"]);
        sh(&repo, &["config", "user.name", "t"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        sh(&repo, &["add", "."]);
        sh(&repo, &["commit", "-q", "-m", "init"]);
        // Uncommitted work in the original checkout must survive everything below.
        std::fs::write(repo.join("a.txt"), "one\nlocal edit\n").unwrap();
        std::fs::write(repo.join("untracked.txt"), "keep me\n").unwrap();

        let c = changes(&repo, 10).unwrap();
        assert_eq!(c.branch.as_deref(), Some("main"));
        assert_eq!(c.total, 2);

        let wt = create_worktree(&repo, "agent/one", None, None).unwrap();
        assert_eq!(wt.branch.as_deref(), Some("agent/one"));
        assert!(!wt.is_main);
        assert_eq!(wt.changed_files, Some(0));
        assert!(Path::new(&wt.path).join("a.txt").is_file());
        assert!(path_within(
            &wt.path,
            &base.join("repo.worktrees").to_string_lossy()
        ));
        let wt2 =
            create_worktree(&repo, "agent/two", Some(&base.join("two")), Some("main")).unwrap();

        // Refusals: existing branch, existing non-empty folder, folder inside the repo, bad names.
        assert!(create_worktree(&repo, "main", Some(&base.join("x")), None).is_err());
        assert!(create_worktree(&repo, "agent/one", Some(&base.join("y")), None).is_err());
        assert!(create_worktree(&repo, "agent/three", Some(&base.join("two")), None).is_err());
        assert!(create_worktree(&repo, "agent/four", Some(&repo.join("inner")), None).is_err());
        assert!(create_worktree(&repo, "-bad", None, None).is_err());
        assert!(create_worktree(&repo, "bad..name", None, None).is_err());
        assert!(create_worktree(&repo, "ok", None, Some("--orphan")).is_err());

        let list = list_worktrees(&repo, true).unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].changed_files, Some(2));

        // An agent edits its own worktree: original files unchanged.
        std::fs::write(Path::new(&wt.path).join("a.txt"), "agent change\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.join("a.txt")).unwrap(),
            "one\nlocal edit\n"
        );

        // Dirty worktree and main worktree are not removed; clean one is.
        assert!(remove_worktree(&repo, &wt.path).is_err());
        assert!(Path::new(&wt.path).is_dir());
        assert!(remove_worktree(&repo, &repo.to_string_lossy()).is_err());
        remove_worktree(&repo, &wt2.path).unwrap();
        assert!(!Path::new(&wt2.path).exists());
        assert!(branch_exists(&repo, "agent/two"), "branch is kept");

        let c = changes(&repo, 10).unwrap();
        assert_eq!(c.branch.as_deref(), Some("main"));
        assert_eq!(c.total, 2, "original uncommitted work intact");
        assert_eq!(
            std::fs::read_to_string(repo.join("untracked.txt")).unwrap(),
            "keep me\n"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The same folder spelled differently (symlink here; 8.3 short names such as
    /// `C:\Users\RUNNER~1` on Windows) is still the same folder: the "outside the
    /// repository" guard and worktree lookups must not be bypassed by an alias.
    #[cfg(unix)]
    #[test]
    fn path_aliases_do_not_bypass_checks() {
        if Command::new("git").arg("--version").output().is_err() {
            eprintln!("SKIPPED: git not found");
            return;
        }
        let base = std::env::temp_dir().join(format!("agentdock-alias-{}", uuid::Uuid::new_v4()));
        let repo = base.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        sh(&repo, &["init", "-q", "-b", "main"]);
        sh(&repo, &["config", "user.email", "t@example.com"]);
        sh(&repo, &["config", "user.name", "t"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        sh(&repo, &["add", "."]);
        sh(&repo, &["commit", "-q", "-m", "init"]);
        let alias = base.join("alias");
        std::os::unix::fs::symlink(&repo, &alias).unwrap();

        // Not yet existing target below an alias of the repository: refused.
        let inner = alias.join("inner-wt");
        assert!(create_worktree(&repo, "agent/alias", Some(&inner), None).is_err());
        assert!(
            !repo.join("inner-wt").exists(),
            "nothing created inside the repo"
        );
        assert!(path_within(
            &alias.join("sub").to_string_lossy(),
            &repo.to_string_lossy()
        ));
        assert!(path_within(
            &repo.to_string_lossy(),
            &alias.to_string_lossy()
        ));

        // A worktree is found by an alias of its path (removal by alias works).
        let wt = create_worktree(&repo, "agent/ok", Some(&base.join("wt")), None).unwrap();
        let wt_alias = base.join("wt-alias");
        std::os::unix::fs::symlink(&wt.path, &wt_alias).unwrap();
        remove_worktree(&repo, &wt_alias.to_string_lossy()).unwrap();
        assert!(!Path::new(&wt.path).exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
