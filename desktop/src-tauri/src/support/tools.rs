//! Support MCP tools. Each call is authenticated (run token) and every
//! target is checked against the run's project scope here. Reads are
//! bounded and masked; what was read is recorded on the diagnosis (`accessed`)
//! so the user can see what was sent. The only writes are the diagnosis
//! itself and proposals; executing a proposal needs the user or the policy.

use serde_json::{json, Value};

use super::model::*;
use super::{clip, forward_text, short, Support};
use crate::core::event::now_rfc3339;
use crate::orchestrator::model::{run_status, Run, Task};
use crate::orchestrator::runtime;
use crate::security::{mask_json, mask_secrets, strip_ansi};

fn tool(name: &str, description: &str, props: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": props, "required": required},
    })
}

fn strings(desc: &str) -> Value {
    json!({"type": "array", "items": {"type": "string"}, "description": desc})
}

pub fn definitions(run: &SupportRun) -> Vec<Value> {
    if run.kind == "test" {
        return vec![tool(
            "connection_check",
            "연결 테스트: AgentDock 지원 도구에 접근할 수 있는지 확인합니다.",
            json!({}),
            &[],
        )];
    }
    let refs = json!({"type": "array", "items": {"type": "object", "properties": {
        "kind": {"type": "string", "enum": ["project", "task", "run", "session", "event", "log", "environment"]},
        "id": {"type": "string"}}}, "description": "근거 (조회한 대상의 kind/id)"});
    vec![
        tool(
            "system_status",
            "Supervisor 연결 상태, 실제 실행 수, 조회 가능한 프로젝트별 작업·실행 요약과 수집 시각, 누락 가능성을 조회합니다.",
            json!({}),
            &[],
        ),
        tool(
            "list_tasks",
            "프로젝트의 작업 트리(상태, 상태 사유, 시도, 현재 실행, 부모·의존 관계)를 조회합니다.",
            json!({"project_id": {"type": "string"}}),
            &["project_id"],
        ),
        tool(
            "get_task",
            "작업 하나와 모든 실행 시도(종료 상태, 종료 코드, 수집된 결과, AI 보고, 질문, 세션 ID)를 조회합니다.",
            json!({"task_id": {"type": "string"}}),
            &["task_id"],
        ),
        tool(
            "get_run",
            "실행 하나(관리 AI 턴 포함)의 상태와 수집 결과를 조회합니다.",
            json!({"run_id": {"type": "string"}}),
            &["run_id"],
        ),
        tool(
            "read_session_events",
            "세션의 이벤트를 최신순으로 최대 limit개(≤80) 조회합니다. before(RFC3339)로 더 이전 구간을 조회합니다. 비밀값은 마스킹됩니다.",
            json!({"session_id": {"type": "string"}, "limit": {"type": "integer"}, "before": {"type": "string"}}),
            &["session_id"],
        ),
        tool(
            "read_output_tail",
            "세션 터미널 출력의 마지막 부분(최대 4000자, 마스킹)을 조회합니다. 보존되지 않았으면 available=false.",
            json!({"session_id": {"type": "string"}, "max_chars": {"type": "integer"}}),
            &["session_id"],
        ),
        tool(
            "check_environment",
            "읽기 전용 환경 점검: 런타임 실행 파일, 프로젝트 폴더, Git 상태(브랜치·변경·충돌), 작업 worktree 존재 여부.",
            json!({"project_id": {"type": "string"}}),
            &["project_id"],
        ),
        tool(
            "submit_diagnosis",
            "진단 결과를 제출합니다 (끝내기 직전 한 번). facts는 조회로 확인한 사실만, hypotheses는 추정 원인, next_steps는 다음 조치입니다.",
            json!({
                "answer": {"type": "string", "description": "사용자에게 보일 짧은 답변"},
                "facts": {"type": "array", "items": {"type": "object", "properties": {
                    "text": {"type": "string"}, "evidence": refs}}},
                "hypotheses": strings("추정 원인"),
                "impact": {"type": "string", "description": "영향"},
                "next_steps": strings("다음 조치"),
                "evidence": refs,
            }),
            &["answer"],
        ),
        tool(
            "propose_action",
            "조치를 제안합니다. 실행은 사용자 승인 또는 사전 정책으로만 이루어집니다. action: recheck(읽기 전용 재점검) | retry_task(새 실행 시도) | cancel_task | stop_manager | requeue_inbox(멈춘 관리 AI 전달 재시도).",
            json!({
                "action": {"type": "string", "enum": ACTIONS},
                "task_id": {"type": "string"},
                "project_id": {"type": "string"},
                "rationale": {"type": "string", "description": "근거"},
                "expected_impact": {"type": "string", "description": "예상 영향"},
                "verify": {"type": "string", "description": "확인 방법"},
            }),
            &["action", "rationale"],
        ),
        tool(
            "forward_to_manager",
            "진단과 권고를 프로젝트 메인 관리 AI의 inbox에 전달합니다 (코드 수정이 필요할 때). 정책에 따라 바로 전달되거나 사용자 승인을 기다립니다.",
            json!({"summary": {"type": "string"}, "project_id": {"type": "string"}}),
            &["summary"],
        ),
    ]
}

fn s(args: &Value, k: &str) -> Option<String> {
    args.get(k)
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|x| !x.trim().is_empty())
}

fn arr(args: &Value, k: &str, max: usize, each: usize) -> Vec<String> {
    args.get(k)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| clip(s.trim(), each)))
                .filter(|s| !s.is_empty())
                .take(max)
                .collect()
        })
        .unwrap_or_default()
}

fn scope_err(what: &str) -> String {
    format!("{what}: 이 지원 실행의 조회 범위 밖입니다")
}

struct Ctx<'a> {
    s: &'a Support,
    run: &'a SupportRun,
    diag: Option<Diagnosis>,
}

impl Ctx<'_> {
    fn allowed(&self, project_id: &str) -> bool {
        self.run.projects.iter().any(|p| p == project_id)
    }

    fn check_project(&self, pid: &str) -> Result<(), String> {
        if self.allowed(pid) {
            Ok(())
        } else {
            Err(scope_err("프로젝트"))
        }
    }

    fn task(&self, id: &str) -> Result<Task, String> {
        let t = self.s.task_of(id)?;
        if !self.allowed(&t.project_id) {
            return Err(scope_err("작업"));
        }
        Ok(t)
    }

    fn run(&self, id: &str) -> Result<Run, String> {
        let r = self.s.orch().run(id)?;
        if !self.allowed(&r.project_id) {
            return Err(scope_err("실행"));
        }
        Ok(r)
    }

    /// Session in scope: its project is in scope.
    fn session(&self, id: &str) -> Result<crate::core::session::SessionSnapshot, String> {
        let snap = self
            .s
            .orch()
            .session(id)
            .ok_or_else(|| format!("세션을 찾을 수 없습니다: {id}"))?;
        match &snap.project_id {
            Some(p) if self.allowed(p) => Ok(snap),
            _ => Err(scope_err("세션")),
        }
    }

    fn evidence(&self, kind: &str, id: &str) -> Option<EvidenceRef> {
        let (pid, label) = match kind {
            "project" | "environment" => {
                let p = self.s.orch().project(id).ok()?;
                (p.id.clone(), p.name.clone())
            }
            "task" => {
                let t = self.task(id).ok()?;
                (t.project_id.clone(), t.title.clone())
            }
            "run" => {
                let r = self.run(id).ok()?;
                (
                    r.project_id.clone(),
                    format!("실행 {} ({})", short(&r.id), r.status),
                )
            }
            "session" | "log" => {
                let x = self.session(id).ok()?;
                (x.project_id.clone()?, x.name.clone())
            }
            "event" => {
                let (e, _) = self.s.storage().event_with_received(id).ok()??;
                let sid = e.session_id.clone();
                let x = self.session(&sid).ok()?;
                (
                    x.project_id.clone()?,
                    format!("{} · {}", e.event_type, short(&e.event_id)),
                )
            }
            _ => return None,
        };
        if !self.allowed(&pid) {
            return None;
        }
        Some(EvidenceRef {
            kind: kind.into(),
            id: id.into(),
            project_id: Some(pid),
            label: clip(&label, 80),
            available: None,
        })
    }

    fn refs(&self, v: Option<&Value>, dropped: &mut u32) -> Vec<EvidenceRef> {
        v.and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .take(20)
                    .filter_map(|x| {
                        let k = x.get("kind").and_then(Value::as_str).unwrap_or("");
                        let id = x.get("id").and_then(Value::as_str).unwrap_or("");
                        let r = self.evidence(k, id);
                        if r.is_none() {
                            *dropped += 1;
                        }
                        r
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Record what was read (send scope shown to the user).
    fn accessed(&mut self, kind: &str, id: &str) {
        let Some(d) = self.diag.as_ref() else { return };
        if d.accessed.iter().any(|r| r.kind == kind && r.id == id) || d.accessed.len() >= 60 {
            return;
        }
        if let Some(r) = self.evidence(kind, id) {
            if let Some(d) = self.diag.as_mut() {
                d.accessed.push(r);
            }
        }
    }
}

fn run_view(r: &Run, detail: bool) -> Value {
    let res = r.result.as_ref();
    let mut v = json!({
        "id": r.id,
        "kind": r.kind,
        "task_id": r.task_id,
        "attempt": r.attempt,
        "status": r.status,
        "status_reason": r.status_reason,
        "exit_code": r.exit_code,
        "session_id": r.session_id,
        "branch": r.branch,
        "cwd": r.cwd,
        "created_at": r.created_at,
        "ended_at": r.ended_at,
        "previous_run_id": r.previous_run_id,
        "open_questions": r.questions.iter().filter(|q| q.answer.is_none()).map(|q| q.text.clone()).collect::<Vec<_>>(),
    });
    if detail {
        if let Some(x) = res {
            let c = &x.collected;
            v["collected_by_agentdock"] = json!({
                "exit_code": c.exit_code,
                "session_state": c.session_state,
                "runtime_error": c.runtime_error,
                "tool_calls": c.tool_calls,
                "tool_failures": c.tool_failures,
                "changed_files": c.changed_files.iter().take(40).map(|f| format!("{} {}", f.status, f.path)).collect::<Vec<_>>(),
                "commits": c.commits.iter().take(10).collect::<Vec<_>>(),
                "commands": c.commands.iter().rev().take(12).map(|x| json!({"command": clip(&mask_secrets(&x.command), 300), "result": x.result, "passed": x.passed})).collect::<Vec<_>>(),
                "final_text": c.final_text.as_deref().map(|t| clip(&mask_secrets(t), 1500)),
            });
            v["ai_report_unverified"] = json!({
                "reported": x.reported,
                "outcome": x.outcome,
                "summary": clip(&mask_secrets(&x.summary), 1500),
                "verification": x.verification.iter().take(10).map(|y| json!({"command": clip(&y.command, 200), "result": clip(&y.result, 300), "passed": y.passed})).collect::<Vec<_>>(),
                "remaining_issues": x.remaining_issues,
            });
        }
    }
    v
}

pub fn call(
    sup: &Support,
    run: &mut SupportRun,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    let diag = run
        .diagnosis_id
        .as_deref()
        .and_then(|d| sup.diagnosis(d).ok());
    let mut cx = Ctx { s: sup, run, diag };
    let out = dispatch(&mut cx, name, args);
    if let Some(mut d) = cx.diag.take() {
        // Re-read: propose/forward may have saved the diagnosis meanwhile.
        if let Ok(cur) = sup.diagnosis(&d.id) {
            let accessed = d.accessed.clone();
            let (facts, hyp, impact, steps, answer, evidence) = (
                d.facts.clone(),
                d.hypotheses.clone(),
                d.impact.clone(),
                d.next_steps.clone(),
                d.answer.clone(),
                d.evidence.clone(),
            );
            d = cur;
            d.accessed = accessed;
            if name == "submit_diagnosis" && out.is_ok() {
                d.facts = facts;
                d.hypotheses = hyp;
                d.impact = impact;
                d.next_steps = steps;
                d.answer = answer;
                d.evidence = evidence;
            }
        }
        sup.save_diag(&mut d)?;
    }
    if name == "submit_diagnosis" && out.is_ok() {
        run.submitted = true;
    }
    out
}

fn dispatch(cx: &mut Ctx, name: &str, args: &Value) -> Result<Value, String> {
    if cx.run.kind == "test" {
        return match name {
            "connection_check" => Ok(json!({"ok": true, "at": now_rfc3339()})),
            other => Err(format!(
                "연결 테스트에서는 사용할 수 없는 도구입니다: {other}"
            )),
        };
    }
    match name {
        "system_status" => {
            let projects: Vec<Value> = cx
                .run
                .projects
                .iter()
                .filter_map(|pid| cx.s.orch().project(pid).ok())
                .map(|p| {
                    let tasks: Vec<Task> = cx.s.orch().list("tasks", Some(&p.id)).unwrap_or_default();
                    let runs: Vec<Run> = cx.s.orch().list("runs", Some(&p.id)).unwrap_or_default();
                    let mut by: std::collections::BTreeMap<String, u32> = Default::default();
                    for t in &tasks {
                        *by.entry(t.status.clone()).or_default() += 1;
                    }
                    let dead = cx
                        .s
                        .orch()
                        .deliveries(&p.id)
                        .unwrap_or_default()
                        .iter()
                        .filter(|d| d.dead && d.consumed_by.is_none())
                        .count();
                    json!({
                        "project_id": p.id,
                        "name": p.name,
                        "tasks_by_status": by,
                        "active_runs": runs.iter().filter(|r| run_status::is_active(&r.status)).map(|r| json!({"id": r.id, "kind": r.kind, "task_id": r.task_id, "session_id": r.session_id, "started_at": r.started_at})).collect::<Vec<_>>(),
                        "manager_hold": p.config.manager_hold,
                        "dead_inbox_items": dead,
                        "has_manager": p.config.manager_placement_id.is_some(),
                    })
                })
                .collect();
            let ids: Vec<String> = cx.run.projects.clone();
            for id in ids {
                cx.accessed("project", &id);
            }
            Ok(json!({
                "supervisor": {"connected": true, "pid": std::process::id(), "version": env!("CARGO_PKG_VERSION")},
                "running_sessions": cx.s.sessions().running_count(),
                "collected_at": now_rfc3339(),
                "projects": projects,
                "possible_gaps": [
                    "관찰 전용(외부에서 시작한) 세션은 훅이 보낸 이벤트만 있습니다",
                    "터미널 출력은 실행 중인 세션 또는 '출력 보존' 설정에 따라서만 남습니다",
                    "Supervisor 재시작 전 실행은 상태가 unknown일 수 있습니다",
                ],
            }))
        }
        "list_tasks" => {
            let pid = s(args, "project_id").ok_or("project_id가 필요합니다")?;
            cx.check_project(&pid)?;
            let tasks: Vec<Task> = cx.s.orch().list("tasks", Some(&pid))?;
            let runs: Vec<Run> = cx.s.orch().list("runs", Some(&pid))?;
            cx.accessed("project", &pid);
            Ok(json!({"project_id": pid, "tasks": tasks.iter().map(|t| {
                let cur = t.current_run_id.as_deref().and_then(|id| runs.iter().find(|r| r.id == id));
                json!({
                    "id": t.id, "title": t.title, "status": t.status, "status_reason": t.status_reason,
                    "parent_task_id": t.parent_task_id, "depends_on": t.depends_on,
                    "attempts": t.attempts, "branch": t.branch, "isolation": t.isolation,
                    "current_run": cur.map(|r| json!({"id": r.id, "status": r.status, "session_id": r.session_id})),
                })
            }).collect::<Vec<_>>()}))
        }
        "get_task" => {
            let id = s(args, "task_id").ok_or("task_id가 필요합니다")?;
            let t = cx.task(&id)?;
            let runs: Vec<Run> =
                cx.s.orch()
                    .list::<Run>("runs", Some(&t.project_id))?
                    .into_iter()
                    .filter(|r| r.task_id.as_deref() == Some(id.as_str()))
                    .collect();
            cx.accessed("task", &id);
            Ok(json!({
                "project_id": t.project_id,
                "task": {
                    "id": t.id, "title": t.title, "status": t.status, "status_reason": t.status_reason,
                    "instructions": clip(&t.instructions, 2000), "acceptance": clip(&t.acceptance, 1000),
                    "attempts": t.attempts, "branch": t.branch, "worktree_path": t.worktree_path,
                    "depends_on": t.depends_on, "parent_task_id": t.parent_task_id, "created_by": t.created_by,
                },
                "runs": runs.iter().map(|r| run_view(r, true)).collect::<Vec<_>>(),
            }))
        }
        "get_run" => {
            let id = s(args, "run_id").ok_or("run_id가 필요합니다")?;
            let r = cx.run(&id)?;
            cx.accessed("run", &id);
            Ok(json!({"project_id": r.project_id, "run": run_view(&r, true)}))
        }
        "read_session_events" => {
            let sid = s(args, "session_id").ok_or("session_id가 필요합니다")?;
            let snap = cx.session(&sid)?;
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(40)
                .clamp(1, 80) as usize;
            let before = s(args, "before");
            let all =
                cx.s.storage()
                    .list_events(Some(&sid), None, 2000)
                    .map_err(|e| e.to_string())?;
            let total = all.len();
            let mut evs: Vec<_> = all
                .into_iter()
                .filter(|e| before.as_deref().is_none_or(|b| e.timestamp.as_str() < b))
                .take(limit)
                .collect();
            let more = evs.len() == limit;
            evs.reverse();
            cx.accessed("session", &sid);
            Ok(json!({
                "project_id": snap.project_id,
                "session": {"id": snap.id, "name": snap.name, "state": snap.state.as_str(), "kind": snap.kind, "exit_code": snap.exit_code, "error": snap.error, "live": snap.live},
                "events": evs.into_iter().map(|e| {
                    let mut p = e.payload.clone();
                    mask_json(&mut p);
                    let text = serde_json::to_string(&p).unwrap_or_default();
                    json!({"event_id": e.event_id, "type": e.event_type, "at": e.timestamp, "payload": if text.len() > 1500 { json!(clip(&text, 1500)) } else { p }})
                }).collect::<Vec<_>>(),
                "stored_events": total,
                "older_available": more,
                "next_before": if more { json!("이 응답의 첫 이벤트 at 값을 before로 넘기세요") } else { Value::Null },
            }))
        }
        "read_output_tail" => {
            let sid = s(args, "session_id").ok_or("session_id가 필요합니다")?;
            let snap = cx.session(&sid)?;
            let max = args
                .get("max_chars")
                .and_then(Value::as_u64)
                .unwrap_or(2000)
                .clamp(100, 4000) as usize;
            cx.accessed("log", &sid);
            match cx.s.sessions().output_text(&sid) {
                Some(t) => {
                    let plain = mask_secrets(&strip_ansi(&t));
                    let chars: Vec<char> = plain.chars().collect();
                    let start = chars.len().saturating_sub(max);
                    Ok(json!({
                        "project_id": snap.project_id,
                        "available": true,
                        "truncated": start > 0,
                        "text": chars[start..].iter().collect::<String>(),
                    }))
                }
                None => Ok(json!({
                    "project_id": snap.project_id,
                    "available": false,
                    "note": "출력이 보존되지 않았습니다 (종료된 세션이며 '출력 보존' 설정이 꺼져 있음)",
                })),
            }
        }
        "check_environment" => {
            let pid = s(args, "project_id").ok_or("project_id가 필요합니다")?;
            cx.check_project(&pid)?;
            let p = cx.s.orch().project(&pid)?;
            let path_ok = Support::project_path_ok(&p);
            let git =
                path_ok.then(|| crate::workspace::git_ops::overview(std::path::Path::new(&p.path)));
            let tasks: Vec<Task> = cx.s.orch().list("tasks", Some(&pid))?;
            cx.accessed("environment", &pid);
            Ok(json!({
                "project_id": pid,
                "runtimes": crate::orchestrator::model::RUNTIMES.iter().map(|r| {
                    let x = runtime::support(r);
                    json!({"id": x.id, "available": x.available, "program": x.program, "note": x.note})
                }).collect::<Vec<_>>(),
                "project_folder": {"path": p.path, "environment": p.environment, "exists_on_this_host": path_ok},
                "git": git.map(|g| json!({
                    "is_repo": g.is_repo, "branch": g.branch, "operation": g.operation,
                    "conflicted": g.conflicted, "error": g.error,
                    "changed_files": g.changes.as_ref().map(|c| c.files.len()),
                    "remotes": g.remotes.iter().map(|r| r.name.clone()).collect::<Vec<_>>(),
                })),
                "task_worktrees": tasks.iter().filter_map(|t| t.worktree_path.as_ref().map(|w| json!({
                    "task_id": t.id, "path": w, "exists": std::path::Path::new(w).is_dir(), "branch": t.branch,
                }))).collect::<Vec<_>>(),
            }))
        }
        "submit_diagnosis" => {
            let d = cx.diag.clone().ok_or("이 실행에는 진단이 없습니다")?;
            let mut dropped = 0;
            let facts: Vec<Fact> = args
                .get("facts")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .take(20)
                        .filter_map(|f| {
                            let text = f.get("text").and_then(Value::as_str)?.trim();
                            (!text.is_empty()).then(|| Fact {
                                text: clip(text, 800),
                                source: "ai".into(),
                                refs: cx.refs(f.get("evidence"), &mut dropped),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let evidence = cx.refs(args.get("evidence"), &mut dropped);
            let answer = s(args, "answer").ok_or("answer가 필요합니다")?;
            let dg = cx.diag.as_mut().unwrap();
            // Collected facts stay; the AI's facts are added as its reading.
            dg.facts = d
                .facts
                .iter()
                .filter(|f| f.source != "ai")
                .cloned()
                .chain(facts)
                .collect();
            dg.hypotheses = arr(args, "hypotheses", 10, 800);
            dg.next_steps = arr(args, "next_steps", 10, 800);
            dg.impact = clip(&s(args, "impact").unwrap_or_default(), 1000);
            dg.answer = clip(&answer, 6000);
            dg.evidence = evidence;
            Ok(json!({
                "ok": true,
                "dropped_evidence": dropped,
                "note": if dropped > 0 { "확인할 수 없거나 범위 밖인 근거는 제외했습니다" } else { "기록했습니다" },
            }))
        }
        "propose_action" | "forward_to_manager" => {
            let mut d = cx.diag.clone().ok_or("이 실행에는 진단이 없습니다")?;
            // Keep what this call already recorded.
            if let Ok(cur) = cx.s.diagnosis(&d.id) {
                let accessed = d.accessed.clone();
                d = cur;
                d.accessed = accessed;
            }
            let action = if name == "forward_to_manager" {
                "forward_to_manager".to_string()
            } else {
                s(args, "action").ok_or("action이 필요합니다")?
            };
            if action == "forward_to_manager" && name == "propose_action" {
                return Err("관리 AI 전달은 forward_to_manager 도구를 쓰세요".into());
            }
            let task_id = s(args, "task_id");
            if let Some(t) = &task_id {
                cx.task(t)?;
            }
            if let Some(p) = s(args, "project_id") {
                cx.check_project(&p)?;
                if d.project_id.is_none() {
                    d.project_id = Some(p);
                }
            }
            if let Some(p) = &d.project_id {
                cx.check_project(p)?;
            }
            let text = if action == "forward_to_manager" {
                forward_text(&d, &s(args, "summary").unwrap_or_default())
            } else {
                String::new()
            };
            let mut a = cx.s.propose_locked(
                &mut d,
                &action,
                task_id,
                &s(args, "rationale")
                    .or_else(|| s(args, "summary"))
                    .unwrap_or_default(),
                &s(args, "expected_impact").unwrap_or_default(),
                &s(args, "verify").unwrap_or_default(),
                &text,
                "ai",
            )?;
            let cfg = cx.s.config();
            if let Some(policy) = cx.s.policy_allows(&cfg, &d, &a) {
                let key = format!("policy:{}", a.id);
                cx.s.execute_locked(
                    &mut a,
                    Approval {
                        by: "policy".into(),
                        policy: Some(policy),
                        at: now_rfc3339(),
                    },
                    Some(key),
                )?;
            }
            Ok(json!({
                "action_id": a.id,
                "status": a.status,
                "note": match a.status.as_str() {
                    action_status::PROPOSED => "사용자 승인 대기 중입니다".to_string(),
                    action_status::EXECUTED => format!("정책에 따라 실행했습니다: {}", a.execution.as_ref().map(|e| e.detail.clone()).unwrap_or_default()),
                    _ => a.status_reason.clone(),
                },
            }))
        }
        "connection_check" => Err("연결 테스트 실행에서만 사용할 수 있습니다".into()),
        other => Err(format!("사용할 수 없는 도구입니다: {other}")),
    }
}
