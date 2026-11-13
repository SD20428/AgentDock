//! agentrun — 명령 하나를 실행하고 감시하는 실행기 (C 버전 agentrun.c 를 옮긴 것).
//!
//!   agentrun [--timeout 초] [--cwd 경로] [--log 파일] -- 명령 [인자...]
//!
//! 하는 일
//!  1. 명령을 쉘 없이 실행한다(std::process::Command = fork + execvp).
//!     exec 실패는 Command 가 FD_CLOEXEC 보고용 파이프로 알려 준다(C 버전과 같은 방법).
//!  2. 자식을 새 프로세스 그룹(process_group(0) = setpgid(0,0))에 넣어, 손자 프로세스까지 한 번에
//!     신호를 보낼 수 있게 한다.
//!  3. 자식의 stdout/stderr 를 pipe 로 받고 poll 로 동시에 읽어 줄 단위로 처리한다.
//!  4. 모든 일을 JSON Lines(한 줄에 이벤트 하나)로 표준 출력(과 --log 파일)에 쓴다.
//!  5. 시간 초과면 그룹에 SIGTERM, agentrun 이 SIGINT/SIGTERM 을 받으면 그 신호를 그룹에 그대로
//!     전달한다. 어느 쪽이든 3초 뒤에도 살아 있으면 SIGKILL 을 보낸다.
//!
//! 종료 코드: 자식의 종료 코드 그대로. 시간 초과 124, 실행 실패 127,
//!           자식이 신호로 끝났으면 128 + 신호 번호.
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// 한 줄 최대 길이(이보다 "길면" 자른다)
const MAX_LINE: usize = 64 * 1024;
/// SIGTERM 후 SIGKILL 까지 기다리는 시간(초)
const KILL_GRACE: f64 = 3.0;
/// 자식이 끝난 뒤 남은 출력을 기다리는 시간(초)
const LEFTOVER_WAIT: f64 = 0.5;

/// 받은 SIGINT/SIGTERM 번호(시그널 핸들러는 이 값만 바꾼다 — 비동기 안전)
static STOP_SIGNAL: AtomicI32 = AtomicI32::new(0);

extern "C" fn on_signal(sig: libc::c_int) {
    STOP_SIGNAL.store(sig, Ordering::SeqCst);
}

fn now_wall() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

struct Emitter {
    log: Option<File>,
}

impl Emitter {
    /// 이벤트 한 줄을 표준 출력과 로그 파일에 쓴다.
    fn emit(&mut self, line: &str) {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(line.as_bytes());
        let _ = out.write_all(b"\n");
        let _ = out.flush();
        if let Some(f) = self.log.as_mut() {
            let _ = f.write_all(line.as_bytes());
            let _ = f.write_all(b"\n");
            let _ = f.flush();
        }
    }

    fn error(&mut self, message: &str) {
        self.emit(&format!("{{\"type\":\"error\",\"message\":{}}}", json_str(message)));
    }
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// 출력 스트림(stdout/stderr) 하나
struct Stream<R: Read + AsRawFd> {
    pipe: Option<R>,
    name: &'static str,
    /// 아직 줄바꿈이 오지 않은 바이트
    buf: Vec<u8>,
    /// 너무 긴 줄의 나머지를 버리는 중
    discarding: bool,
}

/// UTF-8 글자가 중간에서 잘리지 않도록 자를 위치를 앞으로 당긴다.
fn utf8_safe_cut(buf: &[u8], len: usize) -> usize {
    let mut i = len;
    while i > 0 && (buf[i - 1] & 0xC0) == 0x80 {
        i -= 1; // 이어지는 바이트(10xxxxxx)를 건너뛴다
    }
    if i == 0 {
        return len;
    }
    let lead = buf[i - 1];
    let need = if lead & 0xE0 == 0xC0 {
        2
    } else if lead & 0xF0 == 0xE0 {
        3
    } else if lead & 0xF8 == 0xF0 {
        4
    } else {
        1
    };
    if (i - 1) + need > len {
        return i - 1; // 마지막 글자가 덜 들어왔다
    }
    len
}

impl<R: Read + AsRawFd> Stream<R> {
    fn emit_line(&self, em: &mut Emitter, len: usize, truncated: bool) {
        let mut len = len;
        // CRLF 의 \r 은 뗀다. 잘린 조각의 끝은 줄 끝이 아니므로 그대로 둔다.
        if !truncated && len > 0 && self.buf[len - 1] == b'\r' {
            len -= 1;
        }
        let text = String::from_utf8_lossy(&self.buf[..len]);
        let mut ev = format!(
            "{{\"type\":\"out\",\"stream\":\"{}\",\"ts\":{:.3},\"line\":{}",
            self.name,
            now_wall(),
            json_str(&text)
        );
        if truncated {
            ev.push_str(",\"truncated\":true");
        }
        ev.push('}');
        em.emit(&ev);
    }

    fn feed(&mut self, em: &mut Emitter, data: &[u8]) {
        for &c in data {
            if c == b'\n' {
                if !self.discarding {
                    self.emit_line(em, self.buf.len(), false);
                }
                self.buf.clear();
                self.discarding = false;
            } else if !self.discarding {
                self.buf.push(c);
                // MAX_LINE 을 넘었다. 단, 정확히 MAX_LINE 바이트 + '\r' 이면 다음이 '\n'(CRLF)일 수
                // 있으므로 한 바이트 더 본다.
                let n = self.buf.len();
                if n > MAX_LINE && !(n == MAX_LINE + 1 && self.buf[MAX_LINE] == b'\r') {
                    let cut = utf8_safe_cut(&self.buf, MAX_LINE);
                    self.emit_line(em, cut, true);
                    self.buf.clear();
                    self.discarding = true; // 이 줄의 나머지는 버린다
                }
            }
        }
    }

    fn close(&mut self, em: &mut Emitter) {
        if self.pipe.is_none() {
            return;
        }
        if !self.buf.is_empty() && !self.discarding {
            self.emit_line(em, self.buf.len(), false); // 줄바꿈 없이 끝난 마지막 줄
        }
        self.buf.clear();
        self.pipe = None; // 파이프를 닫는다
    }
}

fn signal_group(pgid: i32, sig: i32) {
    unsafe {
        libc::kill(-pgid, sig); // 그룹이 이미 없으면(ESRCH) 무시한다
    }
}

fn group_alive(pgid: i32) -> bool {
    unsafe { libc::kill(-pgid, 0) == 0 }
}

fn usage() -> i32 {
    eprintln!("사용법: agentrun [--timeout 초] [--cwd 경로] [--log 파일] -- 명령 [인자...]");
    2
}

fn install_signal_handlers() {
    unsafe {
        // SA_RESTART 를 쓰지 않아 poll 이 EINTR 로 바로 깨어난다.
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_signal as *const () as usize;
        libc::sigemptyset(&mut sa.sa_mask);
        sa.sa_flags = 0;
        libc::sigaction(libc::SIGINT, &sa, std::ptr::null_mut());
        libc::sigaction(libc::SIGTERM, &sa, std::ptr::null_mut());
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
}

fn main() {
    std::process::exit(run());
}

fn run() -> i32 {
    let argv: Vec<String> = std::env::args().collect();
    let mut timeout = 0.0f64; // 0 이면 제한 없음
    let mut cwd: Option<String> = None;
    let mut log_path: Option<String> = None;
    let mut cmd_index: Option<usize> = None;
    let mut i = 1;
    while i < argv.len() {
        match argv[i].as_str() {
            "--" => {
                cmd_index = Some(i + 1);
                break;
            }
            "--timeout" if i + 1 < argv.len() => {
                i += 1;
                match argv[i].parse::<f64>() {
                    Ok(t) if t >= 0.0 && t.is_finite() => timeout = t,
                    _ => {
                        eprintln!("잘못된 --timeout 값: {}", argv[i]);
                        return 2;
                    }
                }
            }
            "--cwd" if i + 1 < argv.len() => {
                i += 1;
                cwd = Some(argv[i].clone());
            }
            "--log" if i + 1 < argv.len() => {
                i += 1;
                log_path = Some(argv[i].clone());
            }
            _ => return usage(),
        }
        i += 1;
    }
    let Some(ci) = cmd_index.filter(|&c| c < argv.len()) else { return usage() };
    let cmd = &argv[ci..];

    let mut em = Emitter { log: None };
    if let Some(lp) = &log_path {
        // Rust 는 파일을 O_CLOEXEC 로 연다: 실행할 명령에 로그 파일이 열린 채 넘어가지 않는다.
        match std::fs::OpenOptions::new().create(true).append(true).open(lp) {
            Ok(f) => em.log = Some(f),
            Err(e) => {
                eprintln!("로그 파일을 열 수 없습니다: {lp} ({e})");
                return 2;
            }
        }
    }
    install_signal_handlers();

    let started = Instant::now();
    let elapsed = |t: Instant| t.duration_since(started).as_secs_f64();

    if let Some(dir) = &cwd
        && let Err(e) = std::fs::read_dir(dir)
    {
        em.error(&format!("작업 폴더로 이동할 수 없습니다: {dir} ({e})"));
        em.emit(&format!(
            "{{\"type\":\"exit\",\"code\":127,\"signal\":null,\"timed_out\":false,\"duration\":{:.3}}}",
            elapsed(Instant::now())
        ));
        return 127;
    }

    let mut command = Command::new(&cmd[0]);
    command.args(&cmd[1..]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0); // 새 프로세스 그룹의 대표가 된다
    if let Some(dir) = &cwd {
        command.current_dir(Path::new(dir));
    }
    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => {
            em.error(&format!("명령을 실행할 수 없습니다: {} ({e})", cmd[0]));
            em.emit(&format!(
                "{{\"type\":\"exit\",\"code\":127,\"signal\":null,\"timed_out\":false,\"duration\":{:.3}}}",
                elapsed(Instant::now())
            ));
            return 127;
        }
    };
    let pid = child.id() as i32;
    em.emit(&format!("{{\"type\":\"start\",\"pid\":{pid},\"ts\":{:.3}}}", now_wall()));

    let mut out =
        Stream { pipe: child.stdout.take(), name: "stdout", buf: Vec::with_capacity(4096), discarding: false };
    let mut err =
        Stream { pipe: child.stderr.take(), name: "stderr", buf: Vec::with_capacity(4096), discarding: false };

    let mut status: Option<ExitStatus> = None;
    let mut child_exit_at = 0.0;
    let (mut timed_out, mut cancelled, mut leftover_term) = (false, false, false);
    let mut kill_at = 0.0; // 이 시각에 SIGKILL (0 이면 예정 없음)
    let (mut kill_sent, mut kill_sent_at) = (false, 0.0);
    let mut chunk = [0u8; 8192];

    while out.pipe.is_some() || err.pipe.is_some() || status.is_none() {
        let t = elapsed(Instant::now());
        let child_done = status.is_some();

        // 1) 취소 신호를 받았다 → 받은 신호(SIGINT/SIGTERM)를 그룹에 그대로 전달
        let sig = STOP_SIGNAL.load(Ordering::SeqCst);
        if sig != 0 && !cancelled {
            cancelled = true;
            signal_group(pid, sig);
            kill_at = t + KILL_GRACE;
        }
        // 2) 시간 초과
        if timeout > 0.0 && !timed_out && !cancelled && !child_done && t >= timeout {
            timed_out = true;
            signal_group(pid, libc::SIGTERM);
            kill_at = t + KILL_GRACE;
        }
        // 3) 자식은 끝났는데 손자가 파이프를 붙잡고 있다 → 정리
        if child_done && !leftover_term && t - child_exit_at > LEFTOVER_WAIT {
            leftover_term = true;
            signal_group(pid, libc::SIGTERM);
            if kill_at == 0.0 {
                kill_at = t + KILL_GRACE;
            }
        }
        // 4) 유예 시간이 지나도 살아 있으면 SIGKILL
        if kill_at > 0.0 && !kill_sent && t >= kill_at {
            if group_alive(pid) {
                signal_group(pid, libc::SIGKILL);
            }
            kill_sent = true;
            kill_sent_at = t;
        }
        // 5) SIGKILL 뒤에도 파이프가 안 닫히면 더 기다리지 않는다
        if kill_sent && child_done && t - kill_sent_at > 1.0 {
            out.close(&mut em);
            err.close(&mut em);
            break;
        }

        // 두 파이프를 한 번에 기다린다(100ms 마다 깨어나 시간 제한도 확인).
        let mut pfd: Vec<libc::pollfd> = Vec::with_capacity(2);
        let mut which: Vec<u8> = Vec::with_capacity(2);
        if let Some(p) = &out.pipe {
            pfd.push(libc::pollfd { fd: p.as_raw_fd(), events: libc::POLLIN, revents: 0 });
            which.push(0);
        }
        if let Some(p) = &err.pipe {
            pfd.push(libc::pollfd { fd: p.as_raw_fd(), events: libc::POLLIN, revents: 0 });
            which.push(1);
        }
        let pr = unsafe {
            if pfd.is_empty() {
                libc::poll(std::ptr::null_mut(), 0, 100)
            } else {
                libc::poll(pfd.as_mut_ptr(), pfd.len() as libc::nfds_t, 100)
            }
        };
        if pr > 0 {
            for (k, p) in pfd.iter().enumerate() {
                if p.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) == 0 {
                    continue;
                }
                macro_rules! pump {
                    ($st:expr) => {{
                        let res = $st.pipe.as_mut().map(|r| r.read(&mut chunk));
                        match res {
                            Some(Ok(n)) if n > 0 => $st.feed(&mut em, &chunk[..n]),
                            Some(Err(e))
                                if e.kind() == std::io::ErrorKind::Interrupted
                                    || e.kind() == std::io::ErrorKind::WouldBlock => {}
                            _ => $st.close(&mut em), // EOF
                        }
                    }};
                }
                if which[k] == 0 { pump!(out) } else { pump!(err) }
            }
        }

        if status.is_none()
            && let Ok(Some(st)) = child.try_wait()
        {
            status = Some(st);
            child_exit_at = elapsed(Instant::now());
        }
    }

    // 출력을 닫은 채 남아 있는 손자 프로세스도 끝낸다.
    if group_alive(pid) {
        signal_group(pid, libc::SIGTERM);
        let until = Instant::now() + std::time::Duration::from_secs_f64(KILL_GRACE);
        while group_alive(pid) && Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if group_alive(pid) {
            signal_group(pid, libc::SIGKILL);
        }
    }

    let status = match status {
        Some(s) => s,
        None => child.wait().unwrap_or_else(|_| ExitStatus::from_raw(1 << 8)),
    };
    let mut ev = String::from("{\"type\":\"exit\",");
    let mut exit_code = if let Some(code) = status.code() {
        ev.push_str(&format!("\"code\":{code},\"signal\":null,"));
        code
    } else if let Some(sig) = status.signal() {
        ev.push_str(&format!("\"code\":null,\"signal\":{sig},"));
        128 + sig
    } else {
        ev.push_str("\"code\":null,\"signal\":null,");
        1
    };
    if timed_out {
        exit_code = 124;
    }
    ev.push_str(&format!("\"timed_out\":{timed_out},"));
    if cancelled {
        ev.push_str("\"cancelled\":true,");
    }
    ev.push_str(&format!("\"duration\":{:.3}}}", elapsed(Instant::now())));
    em.emit(&ev);
    exit_code
}
