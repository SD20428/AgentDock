//! 여러 모듈이 함께 쓰는 작은 도구: 현재 시각, PATH 에서 실행 파일 찾기, 숫자 표시.
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// 유닉스 시각(초, 소수점 포함). Python 의 time.time() 과 같다.
pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// 실행 가능한 일반 파일인지
pub fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(path) {
        Ok(m) => m.is_file() && m.permissions().mode() & 0o111 != 0,
        Err(_) => false,
    }
}

/// shutil.which 와 같다: 이름에 / 가 있으면 그 경로, 없으면 PATH 에서 찾는다.
pub fn which(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        let p = PathBuf::from(name);
        return is_executable(&p).then_some(p);
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|dir| dir.join(name)).find(|p| is_executable(p))
}

/// Python 의 f"{x:g}" 처럼 쓸데없는 소수점 0 을 빼고 보여 준다. 600.0 → "600", 0.5 → "0.5"
pub fn fmt_g(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        format!("{}", x as i64)
    } else {
        let s = format!("{x:.6}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// Python 의 str.splitlines(keepends=True): \n, \r\n, \r 로 나누고 줄바꿈을 남긴다.
pub fn split_lines_keepends(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                out.push(&text[start..=i]);
                start = i + 1;
            }
            b'\r' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                    i += 1;
                }
                out.push(&text[start..=i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start < bytes.len() {
        out.push(&text[start..]);
    }
    out
}

/// Python 의 str.splitlines(): 줄바꿈을 뗀 줄 목록
pub fn split_lines(text: &str) -> Vec<&str> {
    split_lines_keepends(text).into_iter().map(|l| l.trim_end_matches(['\n', '\r'])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitlines_like_python() {
        assert_eq!(split_lines_keepends("a\nb\r\nc\rd"), vec!["a\n", "b\r\n", "c\r", "d"]);
        assert_eq!(split_lines_keepends(""), Vec::<&str>::new());
        assert_eq!(split_lines("a\n\nb\n"), vec!["a", "", "b"]);
    }

    #[test]
    fn fmt_g_like_python() {
        assert_eq!(fmt_g(600.0), "600");
        assert_eq!(fmt_g(0.5), "0.5");
        assert_eq!(fmt_g(1.25), "1.25");
    }
}
