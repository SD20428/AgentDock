//! CLI 진입점: agentdock <명령> ...  (인자 없이 실행하면 화면을 연다)
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // 시연용 가짜 에이전트: runner 가 "agentdock mock-agent <프롬프트>" 로 실행한다.
    if args.first().map(String::as_str) == Some("mock-agent") {
        std::process::exit(agentdock_mini::mock_agent::main(&args[1..]));
    }
    std::process::exit(agentdock_mini::cli::main(args));
}
