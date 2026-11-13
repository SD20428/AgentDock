//! 오프라인 시연용 가짜 관리 AI (manager="mock").
//!
//! claude/codex 없이 전체 흐름을 시연하고 테스트하기 위한 결정적(항상 같은 답) 관리 AI다.
//! 실제 AI와 똑같이 manager.rs 가 만든 **프롬프트 문자열을 받아 텍스트로 답**한다.
//! 프롬프트 안의 입력 데이터(JSON)를 읽어 답을 만들고, 답은 설명문 + ```json 코드 블록으로 감싸서
//! manager.rs 의 JSON 추출·형식 검사 코드가 실제 AI 때와 같은 경로로 실행되게 한다.
//!
//! 규칙
//!   plan    : goal 을 줄바꿈, ",", " 그리고 " 로 나눠 조각마다 하위 작업 하나.
//!             {"title": 조각, "input": 조각, "agent": worker_agent}
//!   review  : diff 가 있으면 승인. 작업 지시(input)에 "거부" 가 있으면 거부(시연용).
//!   resolve : 충돌 블록을 "ours 다음에 theirs" 로 합친다. 양쪽이 같으면 하나만 남긴다.
//!             어느 쪽에든 "해결불가" 가 있으면 unresolvable(사용자 알림 시연용).
use serde_json::{Map, Value, json};

/// manager::DATA_BEGIN 과 같아야 한다
pub const DATA_BEGIN: &str = "=== 입력 데이터 (JSON) ===";

/// text 맨 앞의 JSON 값 하나를 읽는다(뒤에 다른 글이 있어도 된다). Python 의 raw_decode.
pub fn raw_decode(text: &str) -> Option<Value> {
    let mut it = serde_json::Deserializer::from_str(text).into_iter::<Value>();
    match it.next() {
        Some(Ok(v)) => Some(v),
        _ => None,
    }
}

fn read_data(prompt: &str) -> Option<Map<String, Value>> {
    let at = prompt.find(DATA_BEGIN)?;
    let rest = prompt[at + DATA_BEGIN.len()..].trim_start();
    match raw_decode(rest)? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}

fn wrap(note: &str, value: Value) -> String {
    format!("{note}\n```json\n{}\n```\n", serde_json::to_string_pretty(&value).unwrap_or_default())
}

fn s<'a>(data: &'a Map<String, Value>, key: &str) -> &'a str {
    data.get(key).and_then(Value::as_str).unwrap_or("")
}

/// goal 을 하위 작업 조각으로 나눈다(앞뒤 공백 제거, 빈 조각 제외).
pub fn split_goal(goal: &str) -> Vec<String> {
    let mut parts = Vec::new();
    for line in goal.split('\n') {
        for piece in line.split(',') {
            for p in piece.split(" 그리고 ") {
                let p = p.trim();
                if !p.is_empty() {
                    parts.push(p.to_string());
                }
            }
        }
    }
    parts
}

fn plan(data: &Map<String, Value>) -> String {
    let agent = data.get("worker_agent").and_then(Value::as_str).unwrap_or("mock");
    let tasks: Vec<Value> =
        split_goal(s(data, "goal")).into_iter().map(|p| json!({"title": p, "input": p, "agent": agent})).collect();
    wrap(&format!("[mock 관리 AI] 전체 작업을 {}개로 나눴습니다.", tasks.len()), json!({"tasks": tasks}))
}

fn review(data: &Map<String, Value>) -> String {
    let diff = s(data, "diff");
    let verdict = if s(data, "input").contains("거부") {
        json!({"approve": false, "reason": "작업 지시에 '거부'가 있어 거부합니다(mock 시연)"})
    } else if !diff.trim().is_empty() {
        let changed = diff
            .lines()
            .filter(|l| (l.starts_with('+') || l.starts_with('-')) && !l.starts_with("+++") && !l.starts_with("---"))
            .count();
        json!({"approve": true, "reason": format!("변경 {changed}줄을 확인했습니다(mock 승인)")})
    } else {
        json!({"approve": false, "reason": "변경 없음"})
    };
    wrap("[mock 관리 AI] 검토 결과입니다.", verdict)
}

fn resolve(data: &Map<String, Value>) -> String {
    let (ours, theirs) = (s(data, "ours"), s(data, "theirs"));
    if ours.contains("해결불가") || theirs.contains("해결불가") {
        return wrap(
            "[mock 관리 AI] 해결할 수 없습니다.",
            json!({"unresolvable": "충돌 내용에 '해결불가' 표시가 있습니다(mock 시연)"}),
        );
    }
    let merged = if ours == theirs { ours.to_string() } else { format!("{ours}{theirs}") };
    wrap("[mock 관리 AI] 두 변경을 차례로 합쳤습니다.", json!({"resolved": merged}))
}

/// manager.rs 의 프롬프트에 대한 답(텍스트). 알아볼 수 없는 프롬프트면 형식에 맞지 않는 답을 한다.
pub fn respond(prompt: &str) -> String {
    let Some(data) = read_data(prompt) else {
        return "[mock 관리 AI] 요청을 이해하지 못했습니다.".into();
    };
    match s(&data, "request") {
        "plan" => plan(&data),
        "review" => review(&data),
        "resolve" => resolve(&data),
        _ => "[mock 관리 AI] 요청을 이해하지 못했습니다.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_goal_rules() {
        assert_eq!(
            split_goal("app.py 에 로그인 추가, app.py 에 결제 추가, README.md 작성"),
            vec!["app.py 에 로그인 추가", "app.py 에 결제 추가", "README.md 작성"]
        );
        assert_eq!(split_goal("a\nb 그리고 c,,"), vec!["a", "b", "c"]);
    }

    #[test]
    fn unknown_prompt() {
        assert!(respond("hello").contains("이해하지 못했습니다"));
    }
}
