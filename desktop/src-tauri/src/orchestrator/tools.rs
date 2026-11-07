//! AgentDock MCP tools: the structured interface through which a manager AI
//! (or a worker) delegates, reports and asks. Each call is authenticated by
//! the run's token (see `Orchestrator::authed_run`) and validated against the
//! project policy; free-form model output is never interpreted as a command.

use serde_json::{json, Value};

use super::model::*;
use super::{now_rfc3339, Orchestrator, TaskInput};
use crate::storage::Project;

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

pub fn definitions(run: &Run, project: &Project) -> Vec<Value> {
    let policy = &project.config.policy;
    let delegate = tool(
        "delegate_task",
        "작업을 만들어 작업자에게 위임합니다. 작업자는 별도 프로세스(작업별 Git worktree)에서 실행되고 결과는 관리 AI의 다음 턴으로 전달됩니다. 같은 내용을 다시 호출하면 같은 작업이 반환됩니다.",
        json!({
            "title": {"type": "string", "description": "짧은 작업 제목"},
            "instructions": {"type": "string", "description": "작업자가 받을 구체적인 지시"},
            "acceptance": {"type": "string", "description": "완료 조건 (검증 방법 포함)"},
            "constraints": {"type": "string", "description": "제약 (수정하면 안 되는 것 등)"},
            "assignee": {"type": "string", "description": "작업자 배치 ID 또는 이름 (list_assignees). 'generic'은 범용 작업자"},
            "depends_on": strings("먼저 완료되어야 하는 작업 ID"),
            "parent_task_id": {"type": "string", "description": "상위 작업 ID (하위 작업으로 만들 때)"},
            "isolation": {"type": "string", "enum": ["worktree", "shared"], "description": "worktree(기본): 작업 전용 브랜치, shared: 프로젝트 폴더 공유(직렬 실행)"},
        }),
        &["title", "instructions"],
    );
    let list_tasks = tool(
        "list_tasks",
        "프로젝트의 작업과 상태를 조회합니다.",
        json!({}),
        &[],
    );
    let get_result = tool(
        "get_task_result",
        "작업의 최신 실행 결과(AI 보고와 AgentDock 수집 결과)를 조회합니다.",
        json!({"task_id": {"type": "string"}}),
        &["task_id"],
    );
    let ask = tool(
        "ask_user",
        "사용자에게 확인을 요청합니다. 호출 후 턴을 마치세요. 답변은 다음 턴(작업자는 새 시도)으로 전달됩니다.",
        json!({"question": {"type": "string"}}),
        &["question"],
    );
    let mut out = vec![];
    if run.kind == "manager_turn" {
        out.push(tool(
            "list_assignees",
            "위임할 수 있는 작업자(프로젝트에 배치된 에이전트)를 조회합니다.",
            json!({}),
            &[],
        ));
        if policy.auto_delegate != "off" {
            out.push(delegate);
        }
        out.push(list_tasks);
        out.push(get_result);
        out.push(tool(
            "retry_task",
            &format!(
                "실패·미확인 작업을 새 실행으로 재시도합니다 (작업당 최대 {}회).",
                policy.max_retries
            ),
            json!({"task_id": {"type": "string"}}),
            &["task_id"],
        ));
        out.push(tool(
            "cancel_task",
            "작업을 취소합니다 (하위 작업 처리는 프로젝트 정책을 따릅니다).",
            json!({"task_id": {"type": "string"}, "reason": {"type": "string"}}),
            &["task_id"],
        ));
        out.push(tool(
            "report_plan",
            "현재 계획 단계를 기록합니다 (화면에 표시).",
            json!({"steps": strings("계획 단계")}),
            &["steps"],
        ));
        out.push(ask);
    } else {
        out.push(tool(
            "report_result",
            "작업 결과를 보고합니다. 끝나기 직전에 반드시 호출하세요. 검증하지 않은 것을 검증했다고 쓰지 마세요.",
            json!({
                "summary": {"type": "string"},
                "outcome": {"type": "string", "enum": ["success", "partial", "failed"]},
                "artifacts": strings("산출물 경로"),
                "changed_files": strings("변경한 파일"),
                "verification": {"type": "array", "items": {"type": "object", "properties": {
                    "command": {"type": "string"}, "result": {"type": "string"}, "passed": {"type": "boolean"}}}},
                "remaining_issues": strings("남은 문제"),
            }),
            &["summary", "outcome"],
        ));
        out.push(ask);
        if policy.auto_delegate != "off" {
            out.push(delegate);
        }
        out.push(list_tasks);
        out.push(get_result);
    }
    out
}

fn s(args: &Value, k: &str) -> Option<String> {
    args.get(k).and_then(Value::as_str).map(str::to_string)
}

fn arr(args: &Value, k: &str, max: usize) -> Vec<String> {
    args.get(k)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.chars().take(2000).collect::<String>()))
                .take(max)
                .collect()
        })
        .unwrap_or_default()
}

fn task_view(t: &Task, placements: &[Placement]) -> Value {
    json!({
        "id": t.id,
        "title": t.title,
        "status": t.status,
        "status_reason": t.status_reason,
        "assignee": t.placement_id.as_deref().and_then(|id| placements.iter().find(|p| p.id == id)).map(|p| p.name.clone()),
        "parent_task_id": t.parent_task_id,
        "depends_on": t.depends_on,
        "branch": t.branch,
        "attempts": t.attempts,
    })
}

/// Tool call dispatcher. Returns the JSON shown to the model.
pub fn call(
    o: &Orchestrator,
    run: &Run,
    project: &Project,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    let manager = run.kind == "manager_turn";
    let placements: Vec<Placement> = o.list("placements", Some(&project.id))?;
    match name {
        "list_assignees" if manager => Ok(json!({
            "assignees": placements.iter().filter(|p| p.role == "worker" && p.retired_at.is_none()).map(|p| json!({
                "id": p.id, "name": p.name, "role": p.role_description, "runtime": p.runtime,
            })).collect::<Vec<_>>(),
            "generic_allowed": project.config.policy.allow_generic_worker,
            "policy": {
                "auto_delegate": project.config.policy.auto_delegate,
                "max_depth": project.config.policy.max_depth,
                "max_concurrency": project.config.policy.max_concurrency,
            },
        })),
        "delegate_task" => {
            let t = o.create_task_locked(
                &project.id,
                TaskInput {
                    title: s(args, "title"),
                    instructions: s(args, "instructions"),
                    acceptance: s(args, "acceptance"),
                    constraints: s(args, "constraints"),
                    placement_id: s(args, "assignee"),
                    parent_task_id: s(args, "parent_task_id"),
                    depends_on: Some(arr(args, "depends_on", 20)),
                    isolation: s(args, "isolation"),
                    base_ref: None,
                },
                Some(run),
            )?;
            Ok(json!({
                "task_id": t.id,
                "status": t.status,
                "note": match t.status.as_str() {
                    task_status::NEEDS_APPROVAL => "사용자 승인 후 실행됩니다",
                    _ => "실행 대기열에 들어갔습니다. 결과는 다음 턴에 전달됩니다",
                },
            }))
        }
        "list_tasks" => {
            let tasks: Vec<Task> = o.list("tasks", Some(&project.id))?;
            Ok(
                json!({"tasks": tasks.iter().map(|t| task_view(t, &placements)).collect::<Vec<_>>()}),
            )
        }
        "get_task_result" => {
            let t = o.task(&s(args, "task_id").unwrap_or_default())?;
            if t.project_id != project.id {
                return Err("이 프로젝트의 작업이 아닙니다".into());
            }
            let r = t.current_run_id.as_deref().and_then(|id| o.run(id).ok());
            Ok(json!({
                "task": task_view(&t, &placements),
                "run": r.as_ref().map(|r| json!({"id": r.id, "status": r.status, "attempt": r.attempt, "result": r.result})),
            }))
        }
        "retry_task" if manager => {
            let t = o.retry_task_locked(
                &s(args, "task_id").unwrap_or_default(),
                true,
                "관리 AI 재시도 요청",
            )?;
            Ok(json!({"task_id": t.id, "status": t.status}))
        }
        "cancel_task" if manager => {
            let rep = o.cancel_task_locked(
                &s(args, "task_id").unwrap_or_default(),
                &s(args, "reason").unwrap_or_else(|| "관리 AI가 취소".into()),
            )?;
            Ok(serde_json::to_value(rep).unwrap_or_default())
        }
        "report_plan" if manager => {
            let mut r = o.run(&run.id)?;
            r.plan = arr(args, "steps", 30);
            o.save_run(&r)?;
            Ok(json!({"ok": true}))
        }
        "ask_user" => {
            let q = s(args, "question").unwrap_or_default();
            let q = q.trim();
            if q.is_empty() {
                return Err("question이 필요합니다".into());
            }
            let mut r = o.run(&run.id)?;
            if r.questions.len() >= 5 {
                return Err("한 실행에서 질문은 5개까지입니다".into());
            }
            let id = uuid::Uuid::new_v4().to_string();
            r.questions.push(Question {
                id: id.clone(),
                text: q.chars().take(4000).collect(),
                asked_at: now_rfc3339(),
                ..Default::default()
            });
            o.save_run(&r)?;
            Ok(json!({"question_id": id, "note": "사용자에게 표시했습니다. 이제 턴을 마치세요."}))
        }
        "report_result" if !manager => {
            let mut r = o.run(&run.id)?;
            let outcome = s(args, "outcome").unwrap_or_else(|| "success".into());
            if !["success", "partial", "failed"].contains(&outcome.as_str()) {
                return Err("outcome은 success | partial | failed".into());
            }
            let verification = args
                .get("verification")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .take(30)
                        .map(|v| Verification {
                            command: v
                                .get("command")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .chars()
                                .take(1000)
                                .collect(),
                            result: v
                                .get("result")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .chars()
                                .take(2000)
                                .collect(),
                            passed: v.get("passed").and_then(Value::as_bool),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let mut res = r.result.clone().unwrap_or_default();
            res.reported = true;
            res.outcome = Some(outcome);
            res.summary = s(args, "summary")
                .unwrap_or_default()
                .chars()
                .take(8000)
                .collect();
            res.artifacts = arr(args, "artifacts", 50);
            res.changed_files = arr(args, "changed_files", 200);
            res.verification = verification;
            res.remaining_issues = arr(args, "remaining_issues", 30);
            res.reported_at = Some(now_rfc3339());
            r.result = Some(res);
            o.save_run(&r)?;
            Ok(
                json!({"ok": true, "note": "결과를 기록했습니다. AgentDock이 종료 코드와 변경 파일을 함께 수집합니다."}),
            )
        }
        other => Err(format!("이 실행에서 사용할 수 없는 도구입니다: {other}")),
    }
}
