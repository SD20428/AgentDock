//! AgentDock Mini (Rust 버전) — 여러 AI 에이전트를 Git worktree 로 나눠 동시에 실행하는 작은 관리 도구.
//!
//! Python + C 로 만든 `mini/` 를 Rust 하나로 다시 만든 것이다. 모듈 구성은 Python 버전과 같다.
pub mod actions;
pub mod cli;
pub mod db;
pub mod error;
pub mod gitops;
#[cfg(feature = "gui")]
pub mod gui;
pub mod gui_logic;
pub mod hashset;
pub mod manager;
pub mod mock_agent;
pub mod mock_manager;
pub mod overlap;
pub mod pipeline;
pub mod runner;
pub mod scheduler;
pub mod util;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
