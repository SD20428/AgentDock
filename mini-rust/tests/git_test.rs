//! Git 처리 테스트: 저장소 자동 준비, worktree, 커밋·diff, 병합과 충돌 해결, 정리.
mod common;

use std::path::Path;

use agentdock_mini::actions::add_project;
use agentdock_mini::error::{Error, Result};
use agentdock_mini::gitops::*;
use common::{Env, git, read};

#[test]
fn non_repo_is_prepared_automatically() {
    let env = Env::new();
    let p = env.make_folder("demo", &[("app.py", "print(1)\n")]);
    let (branch, created) = ensure_repo(&p, true).unwrap();
    assert_eq!(branch, "main");
    assert!(created);
    assert!(p.join(".gitignore").exists());
    assert!(git(&p, &["log", "--format=%s"]).contains("AgentDock Mini: 첫 커밋"));
    assert!(git(&p, &["ls-files"]).contains("app.py"));
    // 두 번째는 아무것도 만들지 않는다
    assert_eq!(ensure_repo(&p, true).unwrap(), ("main".into(), false));
}

#[test]
fn empty_folder_and_repo_without_commit_get_first_commit() {
    let env = Env::new();
    let empty = env.make_folder("empty", &[]);
    assert!(ensure_repo(&empty, true).unwrap().1);
    assert!(has_commit(&empty));
    let nocommit = env.make_folder("nocommit", &[("a.txt", "a")]);
    git(&nocommit, &["init", "-q", "-b", "trunk"]);
    assert_eq!(ensure_repo(&nocommit, true).unwrap(), ("trunk".into(), true));
}

#[test]
fn no_init_and_subfolder_are_refused() {
    let env = Env::new();
    let p = env.make_folder("plain", &[("a.txt", "a")]);
    assert!(matches!(ensure_repo(&p, false), Err(Error::Git(m)) if m.contains("--no-init")));
    assert!(!p.join(".git").exists());
    let repo = env.make_repo("repo", &[("sub/a.txt", "a")]);
    assert!(matches!(ensure_repo(&repo.join("sub"), true), Err(Error::Git(m)) if m.contains("하위 폴더")));
}

#[test]
fn sensitive_files_block_first_commit() {
    let env = Env::new();
    let p = env.make_folder("secret", &[("app.py", "x"), ("server.pem", "KEY")]);
    let e = ensure_repo(&p, true).unwrap_err().to_string();
    assert!(e.contains("server.pem"), "{e}");
    assert!(!has_commit(&p));
    assert!(staged_files(&p).unwrap().is_empty()); // staging 은 되돌려 둔다
}

#[test]
fn duplicate_project_name_refused() {
    let env = Env::new();
    let p = env.make_folder("dup", &[("a", "a")]);
    let (proj, created) = add_project(&env.db, "dup", &p.to_string_lossy(), true).unwrap();
    assert!(created && proj.base_branch == "main");
    assert!(add_project(&env.db, "dup", &p.to_string_lossy(), true).is_err());
}

#[test]
fn worktree_commit_diff_and_cleanup() {
    let env = Env::new();
    let repo = env.make_repo("wt", &[("app.py", "print(1)\n")]);
    let (branch, wt) = create_worktree(&repo, "main", 7, "Add Login!").unwrap();
    assert_eq!(branch, "mini/t7-add-login");
    assert_eq!(wt, env.root().join("wt.worktrees").join("t7"));
    assert!(create_worktree(&repo, "main", 7, "again").is_err());

    std::fs::write(wt.join("app.py"), "print(1)\nprint(2)\n").unwrap();
    std::fs::write(wt.join(".env"), "SECRET=1").unwrap();
    let (committed, warnings) = commit_worktree(&wt, "mini: 로그인").unwrap();
    assert!(committed);
    assert!(warnings[0].contains(".env"));
    assert_eq!(changed_files(&repo, "main", &branch).unwrap(), vec!["app.py"]);
    assert!(diff_text(&repo, "main", &branch).unwrap().contains("+print(2)"));
    assert!(!commit_worktree(&wt, "again").unwrap().0);

    // 병합 안 된 작업 정리: worktree 만 지우고 브랜치는 남김
    std::fs::remove_file(wt.join(".env")).unwrap();
    let msg = cleanup_task(&repo, Some(&wt.to_string_lossy()), Some(&branch), false).unwrap();
    assert!(msg.contains("남김"));
    assert!(!wt.exists());
    assert!(!env.root().join("wt.worktrees").exists()); // 빈 .worktrees 폴더도 지움
    assert!(branch_exists(&repo, &branch));
    // 병합 안 된 브랜치는 안전 삭제(-d)가 거부한다
    assert!(delete_branch(&repo, &branch).is_err());
}

#[test]
fn merge_refused_when_dirty_or_wrong_branch() {
    let env = Env::new();
    let repo = env.make_repo("dirty", &[("app.py", "1\n")]);
    git(&repo, &["branch", "feature"]);
    std::fs::write(repo.join("app.py"), "changed\n").unwrap();
    assert!(matches!(merge_branch(&repo, "main", "feature", "m"), Err(Error::Git(m)) if m.contains("커밋하지 않은")));
    git(&repo, &["checkout", "-q", "--", "app.py"]);
    git(&repo, &["checkout", "-q", "feature"]);
    assert!(matches!(merge_branch(&repo, "main", "feature", "m"), Err(Error::Git(m)) if m.contains("기준 브랜치")));
}

/// main 과 브랜치 t2 가 app.py 의 같은 줄을 서로 다르게 고친 저장소
fn conflict_repo(env: &Env, name: &str, base: &str, ours: &str, theirs: &str) -> std::path::PathBuf {
    let repo = env.make_repo(name, &[("app.py", base), ("other.txt", "o\n")]);
    git(&repo, &["checkout", "-qb", "t2"]);
    std::fs::write(repo.join("app.py"), theirs).unwrap();
    git(&repo, &["commit", "-qam", "theirs"]);
    git(&repo, &["checkout", "-q", "main"]);
    std::fs::write(repo.join("app.py"), ours).unwrap();
    git(&repo, &["commit", "-qam", "ours"]);
    repo
}

#[test]
fn merge_without_conflict_does_not_call_resolver() {
    let env = Env::new();
    let repo = env.make_repo("clean", &[("a.txt", "a\n")]);
    git(&repo, &["checkout", "-qb", "t1"]);
    std::fs::write(repo.join("b.txt"), "b\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "b"]);
    git(&repo, &["checkout", "-q", "main"]);
    let mut called = 0;
    let mut resolver = |_: &str, _: &str| -> Result<Option<String>> {
        called += 1;
        Ok(None)
    };
    let r = merge_with_resolver(&repo, "main", "t1", "병합", &mut resolver).unwrap();
    assert!(r.merged && r.resolved_files.is_empty());
    assert_eq!(called, 0);
    assert!(repo.join("b.txt").exists());
}

#[test]
fn resolver_fixes_conflict() {
    let env = Env::new();
    let repo = conflict_repo(&env, "fix", "x\n", "ours\n", "theirs\n");
    let mut seen = Vec::new();
    let mut resolver = |rel: &str, text: &str| -> Result<Option<String>> {
        seen.push(rel.to_string());
        assert!(text.contains("<<<<<<<"));
        Ok(Some("ours\ntheirs\n".into()))
    };
    let r = merge_with_resolver(&repo, "main", "t2", "mini: t2 병합", &mut resolver).unwrap();
    assert!(r.merged);
    assert_eq!(r.resolved_files, vec!["app.py"]);
    assert_eq!(seen, vec!["app.py"]);
    assert_eq!(read(&repo.join("app.py")), "ours\ntheirs\n");
    assert!(git(&repo, &["log", "-1", "--format=%B"]).contains("관리 AI가 충돌 해결: app.py"));
    assert!(is_clean(&repo).unwrap());
}

#[test]
fn unresolved_conflict_restores_original_exactly() {
    let env = Env::new();
    let repo = conflict_repo(&env, "keep", "x\n", "ours\n", "theirs\n");
    let before = head_commit(&repo).unwrap();
    for answer in [None, Some("still <<<<<<< HEAD\n".to_string())] {
        let mut resolver =
            |_: &str, _: &str| -> Result<Option<String>> { Ok(answer.clone().map(|a| a.replacen("still ", "", 1))) };
        let r = merge_with_resolver(&repo, "main", "t2", "m", &mut resolver).unwrap();
        assert!(!r.merged);
        assert_eq!(r.unresolved_files, vec!["app.py"]);
        assert_eq!(head_commit(&repo).unwrap(), before);
        assert_eq!(read(&repo.join("app.py")), "ours\n");
        assert!(is_clean(&repo).unwrap());
    }
}

#[test]
fn resolver_error_restores_original() {
    let env = Env::new();
    let repo = conflict_repo(&env, "err", "x\n", "ours\n", "theirs\n");
    let before = head_commit(&repo).unwrap();
    let mut resolver = |_: &str, _: &str| -> Result<Option<String>> { Err(Error::Stopped("중단".into())) };
    assert!(merge_with_resolver(&repo, "main", "t2", "m", &mut resolver).is_err());
    assert_eq!(head_commit(&repo).unwrap(), before);
    assert!(is_clean(&repo).unwrap());
    assert!(!repo.join(".git/MERGE_HEAD").exists());
}

#[test]
fn delete_modify_conflict_does_not_call_resolver() {
    let env = Env::new();
    let repo = env.make_repo("delmod", &[("app.py", "x\n")]);
    git(&repo, &["checkout", "-qb", "t2"]);
    git(&repo, &["rm", "-q", "app.py"]);
    git(&repo, &["commit", "-qm", "delete"]);
    git(&repo, &["checkout", "-q", "main"]);
    std::fs::write(repo.join("app.py"), "changed\n").unwrap();
    git(&repo, &["commit", "-qam", "modify"]);
    let mut called = false;
    let mut resolver = |_: &str, _: &str| -> Result<Option<String>> {
        called = true;
        Ok(Some("x".into()))
    };
    let r = merge_with_resolver(&repo, "main", "t2", "m", &mut resolver).unwrap();
    assert!(!r.merged && !called);
    assert_eq!(r.unresolved_files, vec!["app.py"]);
    assert!(is_clean(&repo).unwrap());
}

#[test]
fn crlf_conflict_keeps_crlf_via_manager() {
    let env = Env::new();
    let repo = conflict_repo(&env, "crlf", "a\r\nx\r\n", "a\r\nours\r\n", "a\r\ntheirs\r\n");
    let ctx = agentdock_mini::manager::ConflictContext::default();
    let mut resolver = |rel: &str, text: &str| -> Result<Option<String>> {
        Ok(agentdock_mini::manager::resolve_conflict(rel, text, &ctx, "mock"))
    };
    let r = merge_with_resolver(&repo, "main", "t2", "m", &mut resolver).unwrap();
    assert!(r.merged);
    assert_eq!(std::fs::read(repo.join("app.py")).unwrap(), b"a\r\nours\r\ntheirs\r\n");
}

#[test]
fn merged_cleanup_removes_branch() {
    let env = Env::new();
    let repo = env.make_repo("mc", &[("a.txt", "a\n")]);
    let (branch, wt) = create_worktree(&repo, "main", 1, "x").unwrap();
    std::fs::write(wt.join("a.txt"), "b\n").unwrap();
    commit_worktree(&wt, "c").unwrap();
    merge_branch(&repo, "main", &branch, "m").unwrap();
    let msg = cleanup_task(&repo, Some(&wt.to_string_lossy()), Some(&branch), true).unwrap();
    assert_eq!(msg, "worktree 와 브랜치를 정리했습니다.");
    assert!(!branch_exists(&repo, &branch));
    assert!(!Path::new(&wt).exists());
}
