//! 크레이트 공용 오류. 메시지는 사용자에게 그대로 보여 준다.
//!
//! Python 버전의 예외 종류(GitError, MergeConflict, ActionError, RunnerError, ManagerError,
//! ValueError, RunStopped)를 하나의 열거형으로 모았다.
use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// git 작업 실패
    Git(String),
    /// 병합 충돌(되돌린 뒤). 충돌 파일 목록
    MergeConflict(Vec<String>),
    /// 사용자에게 보여 줄 일반 오류
    Action(String),
    /// 실행 준비 실패(agentrun 없음, 명령 오류 등)
    Runner(String),
    /// 관리 AI 호출 실패(설치 안 됨, 시간 초과, 응답 형식 오류)
    Manager(String),
    /// 잘못된 입력 값
    Value(String),
    /// 사용자가 중단함(Ctrl+C 또는 GUI 중단)
    Stopped(String),
    /// DB 오류
    Db(String),
    /// 파일·프로세스 입출력 오류
    Io(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::MergeConflict(files) => write!(
                f,
                "병합 충돌이 났습니다. 병합을 취소하고 원래 상태로 되돌렸습니다.\n충돌 파일: {}",
                files.join(", ")
            ),
            Error::Git(m)
            | Error::Action(m)
            | Error::Runner(m)
            | Error::Manager(m)
            | Error::Value(m)
            | Error::Stopped(m)
            | Error::Db(m)
            | Error::Io(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Db(format!("DB 오류: {e}"))
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e.to_string())
    }
}

impl Error {
    /// 사용자 오류(화면에 그대로 보여 주는 종류)인지. 예상 못 한 오류(Db, Io)는 false.
    pub fn is_user_error(&self) -> bool {
        !matches!(self, Error::Db(_) | Error::Io(_))
    }
}
