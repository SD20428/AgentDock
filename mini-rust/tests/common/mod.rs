//! 테스트 공용 도구: 임시 데이터 폴더, 임시 Git 저장소, git 도우미.
#![allow(dead_code)]
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Once};

use agentdock_mini::db::Database;

static INIT: Once = Once::new();

/// 모든 테스트가 맨 처음 부른다. 환경 변수는 여기서 한 번만 바꾼다(다른 테스트가 시작하기 전).
pub fn init() {
    INIT.call_once(|| {
        // 데이터 폴더(로그)는 target/ 안에 둔다(cargo clean 으로 지워진다).
        let home = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("test-home");
        std::fs::create_dir_all(&home).unwrap();
        unsafe {
            std::env::set_var("AGENTDOCK_MINI_HOME", &home);
            std::env::set_var("AGENTDOCK_MOCK_DELAY", "0.2");
            std::env::set_var("AGENTDOCK_DEFAULT_AI", "mock"); // 테스트는 실제 AI 를 부르지 않는다
            // 사용자 git 설정(서명 등)의 영향을 받지 않게 한다. 이름/이메일이 없으므로 프로그램은
            // 대체 이름(AgentDock-Mini)을 쓰고, 테스트 도우미의 git 커밋은 아래 환경 변수를 쓴다.
            std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
            std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
            std::env::set_var("GIT_AUTHOR_NAME", "tester");
            std::env::set_var("GIT_AUTHOR_EMAIL", "tester@localhost");
            std::env::set_var("GIT_COMMITTER_NAME", "tester");
            std::env::set_var("GIT_COMMITTER_EMAIL", "tester@localhost");
        }
    });
}

pub struct Env {
    pub dir: tempfile::TempDir,
    pub db: Arc<Database>,
}

impl Env {
    pub fn new() -> Env {
        init();
        let dir = tempfile::Builder::new().prefix("agentdock-rust-test-").tempdir().unwrap();
        let db = Arc::new(Database::open(&dir.path().join("data.db")).unwrap());
        Env { dir, db }
    }

    pub fn root(&self) -> PathBuf {
        std::fs::canonicalize(self.dir.path()).unwrap()
    }

    /// 폴더를 만들고 파일을 쓴다.
    pub fn make_folder(&self, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let path = self.root().join(name);
        std::fs::create_dir_all(&path).unwrap();
        for (rel, text) in files {
            let p = path.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        path
    }

    /// 첫 커밋까지 있는 저장소
    pub fn make_repo(&self, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let path = self.make_folder(name, files);
        git(&path, &["init", "-q", "-b", "main"]);
        git(&path, &["add", "-A"]);
        git(&path, &["commit", "-qm", "init"]);
        path
    }
}

/// git 을 실행하고 표준 출력을 돌려준다(실패하면 패닉).
pub fn git(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git").args(args).current_dir(cwd).output().unwrap();
    assert!(out.status.success(), "git {args:?} 실패: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

pub fn git_ok(cwd: &Path, args: &[&str]) -> bool {
    Command::new("git").args(args).current_dir(cwd).output().unwrap().status.success()
}

pub fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap()
}

/// 한 블록짜리 충돌 표시
pub fn block(ours: &str, theirs: &str, base: Option<&str>) -> String {
    let mut s = format!("<<<<<<< HEAD\n{ours}");
    if let Some(b) = base {
        s.push_str(&format!("||||||| base\n{b}"));
    }
    s.push_str(&format!("=======\n{theirs}>>>>>>> mini/t2\n"));
    s
}
