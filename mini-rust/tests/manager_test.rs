//! 관리 AI(manager) 테스트: 충돌 블록 나누기·합치기, 블록 밖 원문 보존, 분할·검토 규칙, JSON 추출,
//! claude/codex 호출(가짜 실행 파일).
mod common;

use std::path::Path;

use agentdock_mini::db::Task;
use agentdock_mini::error::Error;
use agentdock_mini::manager::*;
use agentdock_mini::mock_manager;
use common::{Env, block, git, git_ok};
use serde_json::{Value, json};

const ONE_BLOCK: &str = "line1\nline2\n<<<<<<< HEAD\nours a\n=======\ntheirs b\n>>>>>>> mini/t2\nline3\n";

fn ctx() -> ConflictContext {
    ConflictContext {
        base_branch: "main".into(),
        branch: "mini/t2".into(),
        task_title: "결제".into(),
        task_input: "app.py 에 결제 추가".into(),
    }
}

fn task() -> Task {
    Task {
        id: 1,
        title: "로그인".into(),
        prompt_or_command: "app.py 에 로그인 추가".into(),
        status: "done".into(),
        agent: "mock".into(),
        ..Default::default()
    }
}

const DIFF: &str = "--- a/app.py\n+++ b/app.py\n@@ -1 +1,2 @@\n print('app')\n+# 로그인\n";

/// 프롬프트를 모으는 가짜 AI. answer(프롬프트, 몇 번째 호출) 가 None 이면 mock 관리 AI 의 답.
struct Spy {
    prompts: Vec<String>,
}

impl Spy {
    fn new() -> Spy {
        Spy { prompts: vec![] }
    }
    fn asker<'a>(
        &'a mut self,
        answer: impl Fn(&str, usize) -> Option<String> + 'a,
    ) -> impl FnMut(&str) -> agentdock_mini::error::Result<String> + 'a {
        move |p: &str| {
            self.prompts.push(p.to_string());
            Ok(answer(p, self.prompts.len()).unwrap_or_else(|| mock_manager::respond(p)))
        }
    }
    fn data(&self, i: usize) -> Value {
        let p = &self.prompts[i];
        let at = p.find(DATA_BEGIN).unwrap() + DATA_BEGIN.len();
        mock_manager::raw_decode(p[at..].trim_start()).unwrap()
    }
}

fn resolve_mock(text: &str) -> Option<String> {
    resolve_conflict("f", text, &ctx(), "mock")
}

// ---------------- split_conflicts / apply_resolutions ----------------

#[test]
fn split_single_block() {
    let segs = split_conflicts(ONE_BLOCK).unwrap();
    assert_eq!(segs.len(), 3);
    assert_eq!(segs[0], Segment::Text("line1\nline2\n".into()));
    let Segment::Conflict(c) = &segs[1] else { panic!() };
    assert_eq!((c.ours.as_str(), c.theirs.as_str()), ("ours a\n", "theirs b\n"));
    assert_eq!((c.ours_label.as_str(), c.theirs_label.as_str()), ("HEAD", "mini/t2"));
    assert_eq!(c.base, None);
    assert_eq!(segs[2].text(), "line3\n");
    // 원문을 그대로 이어 붙이면 입력과 같다
    assert_eq!(segs.iter().map(|s| s.text()).collect::<String>(), ONE_BLOCK);
}

#[test]
fn split_multiple_adjacent_and_diff3() {
    let text = format!("{}{}", block("1\n", "2\n", None), block("3\n", "4\n", Some("b\n")));
    let segs = split_conflicts(&text).unwrap();
    assert_eq!(segs.len(), 2);
    let Segment::Conflict(c) = &segs[1] else { panic!() };
    assert_eq!(c.base.as_deref(), Some("b\n"));
    let empty = split_conflicts(&block("", "", None)).unwrap();
    let Segment::Conflict(c) = &empty[0] else { panic!() };
    assert_eq!((c.ours.as_str(), c.theirs.as_str()), ("", ""));
}

#[test]
fn split_unmatched_markers_return_none() {
    for bad in [
        "<<<<<<< HEAD\nx\n",
        ">>>>>>> b\n",
        "||||||| base\n",
        "<<<<<<< HEAD\nx\n>>>>>>> b\n",
        "<<<<<<< HEAD\n<<<<<<< HEAD\n=======\n>>>>>>> b\n",
        "<<<<<<< HEAD\n=======\n=======\n>>>>>>> b\n",
    ] {
        assert!(split_conflicts(bad).is_none(), "{bad:?}");
    }
}

#[test]
fn split_separator_outside_and_lookalikes_are_text() {
    let md = "제목\n=======\n본문\n";
    assert_eq!(split_conflicts(md).unwrap(), vec![Segment::Text(md.into())]);
    let look = "<<<<<<<HEAD\n>>>>>>>>\n";
    assert_eq!(split_conflicts(look).unwrap(), vec![Segment::Text(look.into())]);
    assert_eq!(split_conflicts("").unwrap(), vec![]);
}

#[test]
fn crlf_and_last_line_without_newline() {
    let text = "a\r\n<<<<<<< HEAD\r\no\r\n=======\r\nt\r\n>>>>>>> b\r\nz\r\n";
    let segs = split_conflicts(text).unwrap();
    let Segment::Conflict(c) = &segs[1] else { panic!() };
    assert_eq!(c.eol, "\r\n");
    assert_eq!(apply_resolutions(&segs, &["o\nt\n".into()]).unwrap(), "a\r\no\r\nt\r\nz\r\n");

    let eof = "a\n<<<<<<< HEAD\no\n=======\nt\n>>>>>>> b";
    let segs = split_conflicts(eof).unwrap();
    let Segment::Conflict(c) = &segs[1] else { panic!() };
    assert!(c.at_eof);
    assert_eq!(apply_resolutions(&segs, &["o\nt\n".into()]).unwrap(), "a\no\nt");
}

#[test]
fn apply_adds_final_newline_and_checks_count() {
    let segs = split_conflicts(ONE_BLOCK).unwrap();
    assert_eq!(apply_resolutions(&segs, &["x".into()]).unwrap(), "line1\nline2\nx\nline3\n");
    assert_eq!(apply_resolutions(&segs, &["".into()]).unwrap(), "line1\nline2\nline3\n");
    assert!(apply_resolutions(&segs, &[]).is_err());
    assert!(apply_resolutions(&segs, &["a".into(), "b".into()]).is_err());
}

// ---------------- 블록 밖 원문 보존 ----------------

#[test]
fn text_outside_blocks_is_byte_identical() {
    common::init();
    let head = "# -*- coding: utf-8 -*-\r\n\t들여쓰기  특수 공백  \n\n\n=======\n";
    let middle = "def f():\n    return '\\x00 같은 글자 아님'   \n";
    let tail = "끝 줄 개행 없음 \t";
    let text = format!("{head}{}{middle}{}{tail}", block("o1\n", "t1\n", None), block("o2\n", "t2\n", None));
    let result = resolve_conflict("app.py", &text, &ctx(), "mock").unwrap();
    assert_eq!(result, format!("{head}o1\nt1\n{middle}o2\nt2\n{tail}"));
}

#[test]
fn ai_never_receives_far_away_text() {
    let far: Vec<String> = (0..20).map(|i| format!("FAR_AWAY_{i}\n")).collect();
    let near: Vec<String> = (0..10).map(|i| format!("near_{i}\n")).collect();
    let rev = |v: &Vec<String>| v.iter().rev().cloned().collect::<String>();
    let text = format!("{}{}{}{}{}", far.concat(), near.concat(), block("o\n", "t\n", None), rev(&near), rev(&far));
    let mut spy = Spy::new();
    let r = resolve_conflict_with(&mut spy.asker(|_, _| None), "a.txt", &text, &ctx(), "mock");
    assert!(r.is_some());
    assert_eq!(spy.prompts.len(), 1);
    assert!(!spy.prompts[0].contains("FAR_AWAY"));
    let d = spy.data(0);
    assert_eq!(d["before"], near.concat());
    assert_eq!(d["after"], rev(&near));
    assert_eq!((d["ours"].as_str(), d["theirs"].as_str()), (Some("o\n"), Some("t\n")));
}

// ---------------- resolve_conflict ----------------

#[test]
fn mock_resolution_rules() {
    common::init();
    assert_eq!(resolve_mock(ONE_BLOCK).unwrap(), "line1\nline2\nours a\ntheirs b\nline3\n");
    assert_eq!(resolve_mock(&block("same\n", "same\n", None)).unwrap(), "same\n");
    assert_eq!(resolve_mock(&block("o\n", "t\n", Some("b\n"))).unwrap(), "o\nt\n");
    let text = format!("{}mid\n{}", block("1\n", "2\n", None), block("3\n", "해결불가\n", None));
    assert!(resolve_mock(&text).is_none());
    assert!(resolve_mock("<<<<<<< HEAD\nx\n").is_none());
    assert_eq!(resolve_mock("plain\n").unwrap(), "plain\n");
    assert!(resolve_conflict("f", ONE_BLOCK, &ctx(), "gpt").is_none());
}

#[test]
fn each_block_sent_separately_with_context() {
    let text = format!("a\n{}b\n{}c\n", block("1\n", "2\n", None), block("3\n", "4\n", None));
    let mut spy = Spy::new();
    let r = resolve_conflict_with(&mut spy.asker(|_, _| None), "src/app.py", &text, &ctx(), "mock");
    assert_eq!(r.unwrap(), "a\n1\n2\nb\n3\n4\nc\n");
    assert_eq!(spy.prompts.len(), 2);
    let (first, second) = (spy.data(0), spy.data(1));
    assert_eq!((first["ours"].clone(), first["theirs"].clone()), (json!("1\n"), json!("2\n")));
    assert_eq!((second["ours"].clone(), second["theirs"].clone()), (json!("3\n"), json!("4\n")));
    assert_eq!((first["before"].clone(), first["after"].clone()), (json!("a\n"), json!("b\n")));
    assert_eq!((second["before"].clone(), second["after"].clone()), (json!("b\n"), json!("c\n")));
    assert_eq!(first["base_branch"], "main");
    assert_eq!(first["task_title"], "결제");
    assert_eq!(first["path"], "src/app.py");
    assert_eq!((first["ours_label"].clone(), first["theirs_label"].clone()), (json!("HEAD"), json!("mini/t2")));
}

#[test]
fn unresolvable_first_block_stops_early_and_big_files_not_sent() {
    let text = format!("{}{}", block("해결불가\n", "2\n", None), block("3\n", "4\n", None));
    let mut spy = Spy::new();
    assert!(resolve_conflict_with(&mut spy.asker(|_, _| None), "f", &text, &ctx(), "mock").is_none());
    assert_eq!(spy.prompts.len(), 1);

    let mut spy = Spy::new();
    let big = format!("{ONE_BLOCK}{}", "x".repeat(CONFLICT_FILE_LIMIT + 1));
    {
        let mut a = spy.asker(|_, _| None);
        assert!(resolve_conflict_with(&mut a, "a.bin", &format!("x\0{ONE_BLOCK}"), &ctx(), "mock").is_none());
        assert!(resolve_conflict_with(&mut a, "big.txt", &big, &ctx(), "mock").is_none());
    }
    assert!(spy.prompts.is_empty());
}

#[test]
fn markers_left_in_answer_means_none() {
    for bad in ["<<<<<<< HEAD\nx\n", "x\n=======\ny\n", ">>>>>>> b\n", "||||||| base\n"] {
        let ans = json!({"resolved": bad}).to_string();
        let mut spy = Spy::new();
        assert!(
            resolve_conflict_with(&mut spy.asker(|_, _| Some(ans.clone())), "f", ONE_BLOCK, &ctx(), "mock").is_none()
        );
    }
}

#[test]
fn bad_format_is_retried_once() {
    let mut spy = Spy::new();
    assert!(
        resolve_conflict_with(&mut spy.asker(|_, _| Some("형식 아님".into())), "f", ONE_BLOCK, &ctx(), "mock")
            .is_none()
    );
    assert_eq!(spy.prompts.len(), 2);
    assert!(spy.prompts[1].contains("[다시 요청]"));

    let mut spy = Spy::new();
    let ans = |_: &str, n: usize| Some(if n == 1 { "형식 아님".into() } else { r#"{"resolved": "ok\n"}"#.into() });
    assert_eq!(
        resolve_conflict_with(&mut spy.asker(ans), "f", ONE_BLOCK, &ctx(), "mock").unwrap(),
        "line1\nline2\nok\nline3\n"
    );
}

#[test]
fn asker_error_means_none() {
    let mut boom =
        |_: &str| -> agentdock_mini::error::Result<String> { Err(Error::Manager("예상 못 한 오류".into())) };
    assert!(resolve_conflict_with(&mut boom, "f", ONE_BLOCK, &ctx(), "mock").is_none());
}

#[test]
fn real_git_conflict_end_to_end() {
    let env = Env::new();
    let repo = env.make_repo("conflict", &[("app.py", "print('app')\n")]);
    for (br, line) in [("t1", "# t1: 로그인 추가\n"), ("t2", "# t2: 결제 추가\n")] {
        git(&repo, &["checkout", "-qb", br, "main"]);
        let mut s = common::read(&repo.join("app.py"));
        s.push_str(line);
        std::fs::write(repo.join("app.py"), s).unwrap();
        git(&repo, &["commit", "-qam", br]);
    }
    git(&repo, &["checkout", "-q", "main"]);
    git(&repo, &["merge", "-q", "--no-ff", "t1", "-m", "m1"]);
    assert!(!git_ok(&repo, &["merge", "--no-ff", "t2", "-m", "m2"]));
    let text = common::read(&repo.join("app.py"));
    assert!(text.contains("<<<<<<<"));
    assert_eq!(
        resolve_conflict("app.py", &text, &ctx(), "mock").unwrap(),
        "print('app')\n# t1: 로그인 추가\n# t2: 결제 추가\n"
    );
    git(&repo, &["merge", "--abort"]);
}

// ---------------- JSON 추출 ----------------

#[test]
fn extract_json_cases() {
    assert_eq!(extract_json("설명\n```json\n{\"a\": 1}\n```").unwrap(), json!({"a": 1}));
    assert_eq!(extract_json("앞 [1, 2] 뒤").unwrap(), json!([1, 2]));
    assert_eq!(extract_json("{깨진 [x] {\"ok\": true}").unwrap(), json!({"ok": true}));
    assert_eq!(extract_json("{\"a\": 1} {\"b\": 2}").unwrap(), json!({"a": 1}));
    assert!(extract_json("JSON 없음").is_err());
    assert!(extract_json("   ").is_err());
}

// ---------------- 분할 ----------------

#[test]
fn plan_mock_split_example() {
    let env = Env::new();
    let proj = env.make_folder("p", &[("app.py", "x\n")]);
    let tasks =
        plan_tasks("app.py 에 로그인 추가, app.py 에 결제 추가, README.md 작성", &proj, "mock", "mock", 5).unwrap();
    let titles: Vec<&str> = tasks.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, vec!["app.py 에 로그인 추가", "app.py 에 결제 추가", "README.md 작성"]);
    assert!(tasks.iter().all(|t| t.agent == "mock" && t.input == t.title));
    assert_eq!(plan_tasks("a\nb 그리고 c, d", &proj, "mock", "mock", 2).unwrap().len(), 2);
}

#[test]
fn plan_validation_rules() {
    let data = json!({"tasks": [
        {"title": " a ", "input": " 지시 ", "agent": "codex"},
        {"title": "", "input": "x"},
        {"title": "b", "input": "  "},
        {"title": "a", "input": "중복"},
        "문자열",
        {"title": "c", "input": "y", "agent": "shell"},
        {"title": "d", "input": "z", "agent": "gpt"},
    ]});
    let tasks = clean_plan(data, "mock", 5).unwrap();
    assert_eq!(
        tasks,
        vec![
            PlannedTask { title: "a".into(), input: "지시".into(), agent: "codex".into() },
            PlannedTask { title: "c".into(), input: "y".into(), agent: "mock".into() }, // 관리 AI는 shell 을 못 고른다
            PlannedTask { title: "d".into(), input: "z".into(), agent: "mock".into() },
        ]
    );
    let shell = clean_plan(json!([{"title": "c", "input": "y", "agent": "shell"}]), "shell", 5).unwrap();
    assert_eq!(shell[0].agent, "shell"); // 사용자가 shell 을 골랐으면 허용, 배열만 와도 받음
    assert!(clean_plan(json!({"nope": 1}), "mock", 5).is_err());
}

#[test]
fn plan_errors_and_retry() {
    let env = Env::new();
    let proj = env.make_folder("p", &[]);
    let mut spy = Spy::new();
    let r = plan_tasks_with(&mut spy.asker(|_, _| Some(r#"{"tasks": []}"#.into())), "목표", &proj, "mock", "mock", 5);
    assert!(matches!(r, Err(Error::Manager(m)) if m.contains("하나도")));
    let mut spy = Spy::new();
    let r = plan_tasks_with(&mut spy.asker(|_, _| Some("답 없음".into())), "목표", &proj, "mock", "mock", 5);
    assert!(matches!(r, Err(Error::Manager(m)) if m.contains("형식")));
    assert_eq!(spy.prompts.len(), 2);
    assert!(plan_tasks("  ", &proj, "mock", "mock", 5).is_err());
    assert!(plan_tasks("a", &proj, "gpt", "mock", 5).is_err());
    assert!(plan_tasks("a", &proj, "mock", "nope", 5).is_err());
    assert!(plan_tasks("a", &proj, "mock", "mock", 0).is_err());
}

#[test]
fn plan_prompt_contains_rules_and_file_list() {
    let env = Env::new();
    let repo = env.make_repo("p", &[("app.py", "x\n"), ("src/lib.rs", "y\n")]);
    let mut spy = Spy::new();
    plan_tasks_with(&mut spy.asker(|_, _| None), "목표입니다", &repo, "mock", "mock", 3).unwrap();
    let p = &spy.prompts[0];
    assert!(p.contains("서로 다른 파일을 고치도록"));
    assert!(p.contains("최대 3개"));
    assert!(p.contains("claude|codex|mock"));
    let d = spy.data(0);
    assert_eq!(d["files"], json!(["app.py", "src/lib.rs"]));
    assert_eq!(d["file_count"], 2);
    assert_eq!(d["goal"], "목표입니다");

    // Git 저장소가 아니면 폴더를 훑는다(.git 제외, 정렬)
    let plain = env.make_folder("plain", &[("b.txt", ""), ("a/c.txt", ""), ("a.txt", "")]);
    let (files, n) = project_files(&plain);
    assert_eq!(files, vec!["a.txt", "b.txt", "a/c.txt"]);
    assert_eq!(n, 3);
}

// ---------------- 검토 ----------------

#[test]
fn review_rules() {
    common::init();
    let r = review_task(&task(), "  ", "mock").unwrap();
    assert_eq!((r.approve, r.reason.as_str()), (false, "변경 없음"));
    let r = review_task(&Task { status: "failed".into(), ..task() }, DIFF, "mock").unwrap();
    assert!(!r.approve && r.reason.contains("failed"));
    let r = review_task(&task(), DIFF, "mock").unwrap();
    assert!(r.approve && r.reason.contains("1줄"));
    let r = review_task(&Task { prompt_or_command: "거부 시연".into(), ..task() }, DIFF, "mock").unwrap();
    assert!(!r.approve);
}

#[test]
fn review_long_diff_truncated_and_bad_format() {
    let mut spy = Spy::new();
    let long = format!("{DIFF}{}", "+x\n".repeat(10_000));
    review_task_with(&mut spy.asker(|_, _| None), &task(), &long, "mock").unwrap();
    let d = spy.data(0);
    let sent = d["diff"].as_str().unwrap();
    assert!(sent.contains("생략됨"));
    assert!(sent.chars().count() < DIFF_LIMIT + 100);

    let mut spy = Spy::new();
    assert!(
        review_task_with(&mut spy.asker(|_, _| Some("{\"approve\": \"yes\"}".into())), &task(), DIFF, "mock").is_err()
    );
    let mut spy = Spy::new();
    let r =
        review_task_with(&mut spy.asker(|_, _| Some("{\"approve\": false}".into())), &task(), DIFF, "mock").unwrap();
    assert_eq!(r, Review { approve: false, reason: "거부".into() });
}

#[test]
fn template_substitution_is_single_pass() {
    assert_eq!(substitute("$a-$b $ab $c", &[("a", "$b"), ("b", "B"), ("ab", "AB")]), "$b-B AB $c");
    assert_eq!(substitute("최대 $n개", &[("n", "3")]), "최대 3개");
}

// ---------------- claude / codex 호출 (가짜 실행 파일) ----------------

/// 가짜 claude/codex: 호출마다 argv(\0 구분)·cwd·stdin 을 기록하고 ans.<n>(없으면 ans.last)을 답한다.
fn write_fake(dir: &Path) -> std::path::PathBuf {
    let d = dir.display();
    let script = format!(
        r#"#!/bin/sh
n=$(cat "{d}/count" 2>/dev/null || echo 0); n=$((n+1)); echo $n > "{d}/count"
for a in "$@"; do printf '%s\0' "$a"; done > "{d}/argv.$n"
pwd > "{d}/cwd.$n"
cat > "{d}/stdin.$n"
ans="{d}/ans.$n"; [ -f "$ans" ] || ans="{d}/ans.last"
[ -f "$ans.sleep" ] && sleep "$(cat "$ans.sleep")"
cat "$ans"
[ -f "$ans.err" ] && cat "$ans.err" >&2
exit "$(cat "$ans.exit" 2>/dev/null || echo 0)"
"#
    );
    let path = dir.join("fake_cli");
    std::fs::write(&path, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

struct Fake {
    dir: std::path::PathBuf,
}

impl Fake {
    fn new(root: &Path, name: &str) -> Fake {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = write_fake(&dir);
        unsafe {
            std::env::set_var("AGENTDOCK_MANAGER_CLAUDE", &exe);
            std::env::set_var("AGENTDOCK_MANAGER_CODEX", &exe);
        }
        Fake { dir }
    }
    fn answer(&self, n: &str, stdout: &str) -> &Self {
        std::fs::write(self.dir.join(format!("ans.{n}")), stdout).unwrap();
        self
    }
    fn extra(&self, n: &str, kind: &str, v: &str) -> &Self {
        std::fs::write(self.dir.join(format!("ans.{n}.{kind}")), v).unwrap();
        self
    }
    fn calls(&self) -> usize {
        std::fs::read_to_string(self.dir.join("count")).map(|s| s.trim().parse().unwrap()).unwrap_or(0)
    }
    fn argv(&self, n: usize) -> Vec<String> {
        let raw = std::fs::read_to_string(self.dir.join(format!("argv.{n}"))).unwrap();
        raw.split('\0').filter(|s| !s.is_empty()).map(String::from).collect()
    }
    fn file(&self, kind: &str, n: usize) -> String {
        std::fs::read_to_string(self.dir.join(format!("{kind}.{n}"))).unwrap()
    }
}

/// 환경 변수(AGENTDOCK_MANAGER_*)를 바꾸므로 시나리오를 한 테스트 안에서 차례로 돈다.
#[test]
fn cli_manager_scenarios() {
    let env = Env::new();
    let root = env.root();
    let proj = env.make_folder("proj", &[]);

    // claude 명령 모양: 쓰기 권한 없음, cwd 는 프로젝트 폴더
    let f = Fake::new(&root, "claude_shape");
    f.answer("last", "좋습니다.\n```json\n{\"tasks\":[{\"title\":\"a\",\"input\":\"b\"}]}\n```");
    let tasks = plan_tasks("목표", &proj, "claude", "mock", 5).unwrap();
    assert_eq!(tasks, vec![PlannedTask { title: "a".into(), input: "b".into(), agent: "mock".into() }]);
    let argv = f.argv(1);
    assert_eq!(argv[0], "-p");
    assert!(argv[1].contains("목표"));
    assert_eq!(&argv[2..], ["--output-format", "text"]);
    assert!(!argv.iter().any(|a| a.contains("permission")));
    assert_eq!(f.file("cwd", 1).trim(), proj.to_string_lossy());

    // codex 명령 모양: 읽기 전용 샌드박스
    let f = Fake::new(&root, "codex_shape");
    f.answer("last", "{\"approve\": true, \"reason\": \"좋음\"}");
    let r = review_task(&task(), DIFF, "codex").unwrap();
    assert_eq!(r, Review { approve: true, reason: "좋음".into() });
    let argv = f.argv(1);
    assert_eq!(&argv[..3], ["exec", "--sandbox", "read-only"]);
    assert!(argv[3].contains("로그인 추가"));

    // 형식이 틀리면 한 번 더 요청한다
    let f = Fake::new(&root, "retry_ok");
    f.answer("1", "음... 잘 모르겠어요 {깨진").answer("last", "{\"approve\": false, \"reason\": \"무관한 변경\"}");
    let r = review_task(&task(), DIFF, "claude").unwrap();
    assert_eq!(r, Review { approve: false, reason: "무관한 변경".into() });
    assert_eq!(f.calls(), 2);
    assert!(f.argv(2)[1].contains("[다시 요청]"));

    let f = Fake::new(&root, "retry_fail");
    f.answer("last", "답 없음");
    assert!(matches!(plan_tasks("목표", &proj, "claude", "mock", 5), Err(Error::Manager(_))));
    assert_eq!(f.calls(), 2);
    assert!(resolve_conflict("f", ONE_BLOCK, &ctx(), "claude").is_none());

    // 충돌 해결
    let f = Fake::new(&root, "resolve");
    f.answer("last", "```json\n{\"resolved\": \"ours a\\ntheirs b\\n\"}\n```");
    assert_eq!(resolve_conflict("f", ONE_BLOCK, &ctx(), "codex").unwrap(), "line1\nline2\nours a\ntheirs b\nline3\n");
    f.answer("last", "{\"unresolvable\": \"의도가 모순됨\"}");
    assert!(resolve_conflict("f", ONE_BLOCK, &ctx(), "codex").is_none());

    // 종료 코드가 0 이 아님
    let f = Fake::new(&root, "nonzero");
    f.answer("last", "").extra("last", "err", "인증 필요").extra("last", "exit", "3");
    let e = review_task(&task(), DIFF, "claude").unwrap_err().to_string();
    assert!(e.contains("종료 코드 3") && e.contains("인증 필요"), "{e}");

    // 시간 초과: 프로세스 그룹째 끝내고 오래 기다리지 않는다
    let f = Fake::new(&root, "timeout");
    f.answer("last", "{\"approve\": true}").extra("last", "sleep", "30");
    unsafe { std::env::set_var("AGENTDOCK_MANAGER_TIMEOUT", "0.5") };
    let start = std::time::Instant::now();
    let e = review_task(&task(), DIFF, "claude").unwrap_err().to_string();
    unsafe { std::env::remove_var("AGENTDOCK_MANAGER_TIMEOUT") };
    assert!(start.elapsed().as_secs() < 10);
    assert!(e.contains("시간"), "{e}");

    // 큰 프롬프트는 표준 입력으로
    let f = Fake::new(&root, "stdin");
    f.answer("last", "{\"approve\": true, \"reason\": \"ok\"}");
    let big = "가".repeat(40_000); // 120KB
    review_task(&Task { title: big.clone(), ..task() }, DIFF, "claude").unwrap();
    review_task(&Task { title: big.clone(), ..task() }, DIFF, "codex").unwrap();
    assert_eq!(f.argv(1), ["-p", "--output-format", "text"]);
    assert!(f.file("stdin", 1).contains(&big));
    assert_eq!(f.argv(2), ["exec", "--sandbox", "read-only", "-"]);
    assert!(f.file("stdin", 2).contains(&big));

    // 설치돼 있지 않음
    unsafe {
        std::env::set_var("AGENTDOCK_MANAGER_CLAUDE", root.join("없음"));
        std::env::set_var("AGENTDOCK_MANAGER_CODEX", root.join("없음"));
    }
    for kind in ["claude", "codex"] {
        let e = plan_tasks("목표", &proj, kind, "mock", 5).unwrap_err().to_string();
        assert!(e.contains(&format!("{kind} 가 설치돼 있지 않습니다")), "{e}");
        assert!(review_task(&task(), DIFF, kind).is_err());
        assert!(resolve_conflict("f", ONE_BLOCK, &ctx(), kind).is_none());
    }
    unsafe {
        std::env::remove_var("AGENTDOCK_MANAGER_CLAUDE");
        std::env::remove_var("AGENTDOCK_MANAGER_CODEX");
    }
}
