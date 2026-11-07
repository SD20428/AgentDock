// In-memory MOCK of the computer's Remote API v1, speaking the same wire format and rules as
// desktop/src-tauri/src/remote (envelope, pairing, scopes, idempotent writes, expected_run_id,
// change feed with resync). For UI development and client tests only — all data is fabricated
// and the UI labels a mock computer as "목업" everywhere.

import type { FetchLike } from "./client";
import type { WireFeed, WireProject, WireQuestion, WireRequest, WireRun, WireTask } from "./wire";

export const MOCK_BASE_URL = "mock://demo-computer";

interface Device {
  id: string;
  name: string;
  secret: string;
  permission: "read" | "operate";
  revoked: boolean;
}

interface Project {
  id: string;
  name: string;
  description: string;
  manager_placement_id: string | null;
  manager_hold: string | null;
}

type Placement = WireProject["placements"][number] & { project_id: string };
type Task = Omit<WireTask, "version"> & { project_id: string };
type Run = WireRun & { project_id: string };
type Stored = WireRequest & { hash: string; http: number; device: string };

class HttpErr extends Error {
  constructor(readonly status: number, readonly code: string, msg: string, readonly current?: unknown) {
    super(msg);
  }
}

export interface MockOptions {
  pairingCode?: string;
  /** Feed items kept for cursor resume. */
  retention?: number;
  now?: () => Date;
  offline?: boolean;
  permission?: "read" | "operate";
}

export class MockComputer {
  pairingCode: string;
  pairingExpiresAt: number;
  offline: boolean;
  /** Process the next N requests but lose the response (phone never sees it). */
  dropResponses = 0;
  /** After an announced shutdown: answer the feed once more, then stop answering. */
  private goingDown = false;
  permission: "read" | "operate";
  readonly devices: Device[] = [];
  readonly projects: Project[] = [];
  readonly placements: Placement[] = [];
  readonly tasks: Task[] = [];
  readonly runs: Run[] = [];
  readonly inbox: (WireProject["inbox"][number] & { project_id: string })[] = [];
  readonly logs = new Map<string, { event_id: string; type: string; at: string; payload: Record<string, unknown> }[]>();
  readonly requests = new Map<string, Stored>();
  /** request key → number of times the effect actually ran (duplicate checks). */
  readonly executions = new Map<string, number>();
  epoch = "e1";
  private feed: WireFeed["items"] = [];
  private seq = 0;
  private idn = 0;
  private readonly retention: number;
  private readonly now: () => Date;

  constructor(opts: MockOptions = {}) {
    this.pairingCode = opts.pairingCode ?? "ABCD2345";
    this.retention = opts.retention ?? 2000;
    this.now = opts.now ?? (() => new Date());
    this.pairingExpiresAt = this.now().getTime() + 5 * 60_000;
    this.offline = opts.offline ?? false;
    this.permission = opts.permission ?? "operate";
    this.seed();
  }

  readonly fetch: FetchLike = async (input, init) => {
    if (this.offline) throw new TypeError("Failed to fetch");
    const url = new URL(input.replace(/^[a-z]+:\/\/[^/]+/, "http://mock"));
    const method = init?.method ?? "GET";
    let status = 200;
    let body: unknown;
    try {
      const r = this.route(method, url.pathname.split("/").filter(Boolean), url.searchParams, init);
      status = r.status;
      body = { api_version: 1, data: r.data };
    } catch (e) {
      if (!(e instanceof HttpErr)) throw e;
      status = e.status;
      body = { api_version: 1, error: { code: e.code, message: e.message, ...(e.current ? { current: e.current } : {}) } };
    }
    if (this.dropResponses > 0) {
      this.dropResponses--;
      throw new TypeError("Failed to fetch");
    }
    if (this.goingDown && url.pathname === "/v1/events") {
      this.goingDown = false;
      this.offline = true;
    }
    return new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json", "agentdock-api": "1" } });
  };

  // ---------------- routing ----------------

  private route(method: string, seg: string[], q: URLSearchParams, init?: RequestInit): { status: number; data: unknown } {
    const ok = (data: unknown) => ({ status: 200, data });
    const body = () => {
      try {
        const v = JSON.parse(String(init?.body ?? ""));
        if (v && typeof v === "object" && !Array.isArray(v)) return v as Record<string, unknown>;
      } catch {
        /* fallthrough */
      }
      throw new HttpErr(400, "bad_request", "JSON 객체 본문이 필요합니다");
    };
    const path = seg.join("/");
    if (method === "GET" && path === "v1/hello") return ok({ app: "agentdock", api_versions: [1] });
    if (method === "POST" && path === "v1/pair") return this.pair(body());

    const dev = this.auth(init);
    const [, a, id, b, c] = seg;
    if (method === "GET" && path === "v1/status") return ok(this.status(dev));
    if (method === "GET" && a === "projects" && id && !b) return ok(this.project(id));
    if (method === "GET" && a === "runs" && b === "log") return ok(this.log(id, q));
    if (method === "GET" && path === "v1/events") return ok(this.since(q.get("cursor")));
    if (method === "GET" && a === "requests" && id) {
      const r = this.requests.get(`${dev.id}:${id}`);
      if (!r) throw new HttpErr(404, "not_found", "이 기기에서 받은 적 없는 요청 ID입니다");
      return { status: r.status === "unknown" ? 202 : r.http, data: view(r) };
    }
    if (method === "POST") {
      const bd = body();
      if (a === "projects" && b === "messages") return this.write(dev, "send_message", id, bd, () => this.sendGoal(id, bd));
      if (a === "projects" && b === "tasks") return this.write(dev, "create_task", id, bd, () => this.createTask(id, bd));
      if (a === "projects" && b === "manager" && c === "stop") return this.write(dev, "stop_manager", id, bd, () => this.stopManager(id));
      if (a === "tasks" && b === "approve") return this.write(dev, "approve_task", id, bd, () => this.approve(id));
      if (a === "tasks" && b === "cancel") return this.write(dev, "cancel_task", id, bd, () => this.cancel(id, bd));
      if (a === "tasks" && b === "retry") return this.write(dev, "retry_task", id, bd, () => this.retry(id, bd));
      if (a === "runs" && b === "answer") return this.write(dev, "answer_question", id, bd, () => this.answer(id, bd));
    }
    throw new HttpErr(404, "not_found", "알 수 없는 경로입니다");
  }

  private auth(init?: RequestInit): Device {
    const h = new Headers(init?.headers).get("Authorization") ?? "";
    const tok = h.startsWith("Bearer ") ? h.slice(7) : "";
    const [id, secret] = tok.split(".");
    const dev = this.devices.find((d) => d.id === id && d.secret === secret);
    if (!dev) throw new HttpErr(401, "unauthorized", "인증이 필요합니다");
    if (dev.revoked) throw new HttpErr(401, "device_revoked", "이 기기의 연결 권한이 취소되었습니다");
    return dev;
  }

  private pair(b: Record<string, unknown>) {
    const code = String(b.code ?? "").replace(/[\s-]/g, "").toUpperCase();
    if (code !== this.pairingCode || this.now().getTime() > this.pairingExpiresAt)
      throw new HttpErr(403, "pairing_invalid", "등록 코드가 잘못되었거나 만료되었습니다 — 컴퓨터에서 새 코드를 만드세요");
    const dev: Device = { id: `dev${++this.idn}`, name: String(b.device_name ?? "핸드폰"), secret: Math.random().toString(36).slice(2), permission: this.permission, revoked: false };
    this.devices.push(dev);
    this.pairingCode = `${Math.random().toString(36).slice(2, 10).toUpperCase()}`; // one-time
    return {
      status: 201,
      data: { device_id: dev.id, token: `${dev.id}.${dev.secret}`, permission: dev.permission, project_scope: "all", project_ids: [], computer: { host_id: "mock-pc", name: "데모 컴퓨터 (목업)" } },
    };
  }

  private status(dev: Device) {
    return {
      computer: { host_id: "mock-pc", name: "데모 컴퓨터 (목업)", os: "mock", app_version: "0.0.0-mock", running_sessions: this.runs.filter((r) => r.status === "running").length, server_time: this.iso() },
      device: { id: dev.id, name: dev.name, permission: dev.permission, project_scope: "all" },
      projects: this.projects.map((p) => {
        const tasks = this.tasks.filter((t) => t.project_id === p.id);
        const runs = this.runs.filter((r) => r.project_id === p.id);
        const by: Record<string, number> = {};
        for (const t of tasks) by[t.status] = (by[t.status] ?? 0) + 1;
        const mgr = this.placements.find((x) => x.id === p.manager_placement_id);
        return {
          id: p.id,
          name: p.name,
          description: p.description,
          manager: mgr ? { id: mgr.id, name: mgr.name, runtime: mgr.runtime } : null,
          manager_busy: runs.some((r) => r.kind === "manager_turn" && active(r.status)),
          manager_hold: p.manager_hold,
          tasks_by_status: by,
          active_runs: runs.filter((r) => active(r.status)).length,
          open_questions: runs.reduce((n, r) => n + r.questions.filter((x) => x.answer === null).length, 0),
          needs_approval: tasks.filter((t) => t.status === "needs_approval").length,
        };
      }),
      cursor: this.cursor(),
    };
  }

  project(pid: string): WireProject {
    const p = this.projects.find((x) => x.id === pid);
    if (!p) throw new HttpErr(404, "not_found", "프로젝트를 찾을 수 없습니다");
    const cursor = this.cursor();
    const runs = this.runs.filter((r) => r.project_id === pid);
    return {
      project: { id: p.id, name: p.name, description: p.description, default_runtime: "claude_code", manager_placement_id: p.manager_placement_id, manager_hold: p.manager_hold, git_root: null },
      manager_busy: runs.some((r) => r.kind === "manager_turn" && active(r.status)),
      placements: this.placements.filter((x) => x.project_id === pid).map(({ project_id: _, ...x }) => x),
      tasks: this.tasks.filter((t) => t.project_id === pid).map(({ project_id: _, ...t }) => ({ ...t, version: { current_run_id: t.current_run_id, updated_at: t.updated_at } })),
      runs: runs.map(({ project_id: _, ...r }) => ({ ...r, questions: r.questions.map((x) => ({ ...x })) })),
      omitted_runs: 0,
      inbox: this.inbox.filter((d) => d.project_id === pid).map(({ project_id: _, ...d }) => d),
      cursor,
    };
  }

  private log(rid: string, q: URLSearchParams) {
    const r = this.runs.find((x) => x.id === rid);
    if (!r) throw new HttpErr(404, "not_found", "실행을 찾을 수 없습니다");
    if (!r.session_id) return { run_id: rid, available: false, note: "실행 세션이 없습니다", events: [] };
    const limit = Math.min(Math.max(Number(q.get("limit") ?? 50), 1), 100);
    const before = q.get("before");
    const newestFirst = [...(this.logs.get(rid) ?? [])].reverse().filter((e) => !before || e.at < before);
    const page = newestFirst.slice(0, limit);
    return {
      run_id: rid,
      session_id: r.session_id,
      events: page.reverse(),
      stored_events: this.logs.get(rid)?.length ?? 0,
      older_available: page.length === limit,
      retention: "이벤트는 설정한 보존 기간 동안만 남습니다",
      output_tail: q.get("tail") === "1" ? { available: true, truncated: false, text: `$ ${r.agent} 출력 (목업)\n…마지막 출력 줄` } : null,
    };
  }

  private cursor() {
    return `${this.epoch}.${this.seq}`;
  }

  private since(cursor: string | null): WireFeed {
    const now = this.cursor();
    const m = cursor?.match(/^(.+)\.(\d+)$/);
    if (!m || m[1] !== this.epoch || Number(m[2]) > this.seq) return { cursor: now, resync: true, items: [] };
    const seq = Number(m[2]);
    const oldest = this.feed[0]?.seq ?? this.seq + 1;
    if (seq + 1 < oldest && seq < this.seq) return { cursor: now, resync: true, items: [] };
    return { cursor: now, resync: false, items: this.feed.filter((i) => i.seq > seq) };
  }

  private push(projectId: string | null) {
    this.feed.push({ seq: ++this.seq, at: this.iso(), kind: "project", project_id: projectId, id: null, state: null });
    if (this.feed.length > this.retention) this.feed.splice(0, this.feed.length - this.retention);
  }

  // ---------------- writes ----------------

  private write(dev: Device, action: string, target: string, body: Record<string, unknown>, f: () => Record<string, unknown>) {
    if (dev.permission !== "operate") throw new HttpErr(403, "forbidden", "이 기기는 조회 전용입니다");
    const rid = typeof body.request_id === "string" ? body.request_id : "";
    if (!/^[A-Za-z0-9_-]{8,100}$/.test(rid)) throw new HttpErr(400, "bad_request", "request_id(8–100자, 영문·숫자·-·_)가 필요합니다");
    const { request_id: _, ...canon } = body;
    const hash = `${action}\n${target}\n${stableStringify(canon)}`;
    const key = `${dev.id}:${rid}`;
    const old = this.requests.get(key);
    if (old) {
      if (old.hash !== hash) throw new HttpErr(409, "request_id_conflict", "같은 request_id로 다른 요청을 보냈습니다 — 새 요청에는 새 ID를 쓰세요");
      return { status: old.status === "unknown" ? 202 : old.http, data: view(old) };
    }
    const rec: Stored = { request_id: rid, action, target, status: "accepted", accepted: false, result: null, error: null, message: "", created_at: this.iso(), finished_at: null, hash, http: 202, device: dev.id };
    this.requests.set(key, rec);
    try {
      rec.result = f();
      rec.status = "completed";
      rec.accepted = true;
      rec.http = 200;
      rec.message = "접수되어 처리했습니다 — 실제 실행 결과는 작업·실행 상태로 확인하세요";
      this.executions.set(key, (this.executions.get(key) ?? 0) + 1);
    } catch (e) {
      if (!(e instanceof HttpErr)) throw e;
      rec.status = "rejected";
      rec.http = e.status;
      rec.error = { code: e.code, message: e.message };
      rec.message = e.message;
    }
    rec.finished_at = this.iso();
    return { status: rec.http, data: view(rec) };
  }

  private sendGoal(pid: string, b: Record<string, unknown>) {
    const p = this.projectOr404(pid);
    if (!b.text) throw new HttpErr(400, "bad_request", "text가 필요합니다");
    const d: MockComputer["inbox"][number] = { id: `dlv${++this.idn}`, project_id: pid, kind: "message", task_id: null, run_id: null, text: String(b.text), from_user: true, dead: false, created_at: this.iso(), consumed_by: null, consumed_at: null };
    this.inbox.push(d);
    // The supervisor starts a manager turn that consumes it.
    if (p.manager_placement_id) {
      const run = this.newRun(pid, null, p.manager_placement_id, "manager_turn");
      d.consumed_by = run.id;
    }
    this.push(pid);
    return { delivery_id: d.id, note: "관리 AI inbox에 전달했습니다. 관리 AI 턴은 Supervisor가 시작합니다" };
  }

  private createTask(pid: string, b: Record<string, unknown>) {
    this.projectOr404(pid);
    const pl = this.placements.find((x) => x.id === b.placement_id);
    if (!b.placement_id) throw new HttpErr(400, "bad_request", "placement_id(등록된 작업자)가 필요합니다");
    if (!pl) throw new HttpErr(404, "not_found", "작업자를 찾을 수 없습니다");
    if (pl.project_id !== pid || pl.role !== "worker" || pl.retired) throw new HttpErr(422, "rejected", "이 프로젝트에 배치된 작업자가 아닙니다");
    const t = this.newTask(pid, String(b.title ?? ""), String(b.instructions ?? ""), pl.id, (b.parent_task_id as string) ?? null, "user");
    const run = this.newRun(pid, t.id, pl.id, "task");
    t.current_run_id = run.id;
    t.status = "running";
    this.push(pid);
    return { task_id: t.id, status: t.status };
  }

  private approve(tid: string) {
    const t = this.taskOr404(tid);
    if (t.status !== "needs_approval") throw new HttpErr(409, "already_handled", `승인 대기 상태가 아닙니다 (현재 ${t.status})`);
    t.status = "pending";
    this.touch(t);
    return { task_id: t.id, status: t.status };
  }

  private checkVersion(t: Task, b: Record<string, unknown>) {
    if (!("expected_run_id" in b)) throw new HttpErr(400, "bad_request", "expected_run_id(조회한 작업의 current_run_id, 없으면 null)가 필요합니다");
    if ((b.expected_run_id ?? null) !== t.current_run_id)
      throw new HttpErr(409, "stale_state", "그사이 작업의 실행이 바뀌었습니다 — 새로 조회한 뒤 다시 요청하세요", { status: t.status, current_run_id: t.current_run_id, updated_at: t.updated_at });
  }

  private cancel(tid: string, b: Record<string, unknown>) {
    const t = this.taskOr404(tid);
    this.checkVersion(t, b);
    if (["completed", "failed", "cancelled"].includes(t.status)) throw new HttpErr(409, "already_handled", `이미 종료된 작업입니다 (${t.status})`);
    const run = this.runs.find((r) => r.id === t.current_run_id);
    if (run && active(run.status)) this.endRun(run, "cancelled");
    t.status = "cancelled";
    t.status_reason = String(b.reason ?? "핸드폰에서 취소");
    t.ended_at = this.iso();
    this.touch(t);
    return { cancelled: [t.id], stopped_runs: run ? [run.id] : [], kept: [], already_finished: [] };
  }

  private retry(tid: string, b: Record<string, unknown>) {
    const t = this.taskOr404(tid);
    this.checkVersion(t, b);
    if (!["failed", "cancelled", "unknown"].includes(t.status)) throw new HttpErr(422, "rejected", `재시도할 수 없는 상태입니다 (${t.status})`);
    const run = this.newRun(t.project_id, t.id, t.placement_id ?? "", "task", t.current_run_id);
    t.attempts++;
    t.current_run_id = run.id;
    t.status = "running";
    this.touch(t);
    return { task_id: t.id, status: t.status, note: "새 실행 시도가 대기열에 들어갔습니다" };
  }

  private answer(rid: string, b: Record<string, unknown>) {
    const r = this.runs.find((x) => x.id === rid);
    if (!r) throw new HttpErr(404, "not_found", "실행을 찾을 수 없습니다");
    const q = r.questions.find((x) => x.id === b.question_id);
    if (!q) throw new HttpErr(404, "not_found", "질문을 찾을 수 없습니다");
    if (q.answer !== null) throw new HttpErr(409, "already_handled", "이미 답변한 질문입니다");
    q.answer = String(b.answer ?? "");
    q.answered_at = this.iso();
    const t = this.tasks.find((x) => x.id === r.task_id);
    if (t && t.status === "needs_input") {
      t.status = "running";
      this.touch(t);
    } else this.push(r.project_id);
    return { run_id: rid, question_id: q.id };
  }

  private stopManager(pid: string) {
    this.projectOr404(pid);
    const turns = this.runs.filter((r) => r.project_id === pid && r.kind === "manager_turn" && active(r.status));
    for (const r of turns) this.endRun(r, "cancelled");
    this.push(pid);
    return { stopped_turns: turns.length };
  }

  // ---------------- simulation helpers (also used by tests) ----------------

  /** Advance demo work: starting runs start, running runs log and eventually finish. */
  tick() {
    for (const r of this.runs) {
      if (r.status === "starting") {
        r.status = "running";
        r.started_at = this.iso();
        this.push(r.project_id);
        continue;
      }
      if (r.status !== "running") continue;
      const n = this.logs.get(r.id)?.length ?? 0;
      this.appendLog(r.id, n % 4 === 3 ? "agent.tool.started" : "agent.message", n % 4 === 3 ? { command: `npm test (목업 ${n})` } : { text: `단계 ${n + 1} 진행 중 (목업)` });
      if ((r.kind === "task" && n > 12) || (r.kind === "manager_turn" && n > 6)) this.finishRun(r.id, "completed");
    }
  }

  finishRun(runId: string, status: "completed" | "failed") {
    const r = this.runs.find((x) => x.id === runId)!;
    this.endRun(r, status);
    r.exit_code = status === "completed" ? 0 : 1;
    r.ai_report = {
      outcome: status === "completed" ? "success" : "failed",
      summary: status === "completed" ? "요청한 변경을 구현하고 테스트를 실행했습니다. (목업)" : "테스트 2개가 실패했습니다. (목업)",
      artifacts: [],
      changed_files: ["src/auth/login.ts", "src/auth/login.test.ts"],
      verification: [{ command: "npm test", result: status === "completed" ? "12 passed" : "10 passed, 2 failed", passed: status === "completed" }],
      remaining_issues: status === "completed" ? ["E2E 테스트는 실행하지 않음"] : ["비밀번호 길이 검증 실패"],
    };
    r.collected = {
      exit_code: r.exit_code,
      session_state: status === "completed" ? "COMPLETED" : "FAILED",
      runtime_error: false,
      changed_files: [
        { status: "M", path: "src/auth/login.ts" },
        { status: "A", path: "src/auth/login.test.ts" },
      ],
      commits: [],
      tool_calls: 14,
      tool_failures: status === "failed" ? 2 : 0,
      commands: [{ command: "npm test", result: status === "completed" ? "exit 0" : "exit 1", passed: status === "completed" }],
      final_text: null,
    };
    const t = this.tasks.find((x) => x.id === r.task_id);
    if (t) {
      t.status = status;
      t.ended_at = this.iso();
      t.status_reason = status === "failed" ? "검증 실패" : "";
      this.touch(t);
    } else this.push(r.project_id);
  }

  /** An operator on the desktop retried the task meanwhile (new current run). */
  retryOnDesktop(taskId: string) {
    const t = this.tasks.find((x) => x.id === taskId)!;
    const run = this.newRun(t.project_id, t.id, t.placement_id ?? "", "task", t.current_run_id);
    t.current_run_id = run.id;
    t.attempts++;
    t.status = "running";
    this.touch(t);
  }

  /** The supervisor announces it is going away (shutdown / remote_off / restart), then stops answering. */
  announceOffline(state: "shutdown" | "remote_off" | "restart") {
    this.feed.push({ seq: ++this.seq, at: this.iso(), kind: "offline", project_id: null, id: null, state });
    this.goingDown = true;
  }

  revokeAll() {
    for (const d of this.devices) d.revoked = true;
  }

  /** Supervisor restart: new feed epoch, every cursor answers resync. */
  restart() {
    this.epoch = `e${++this.idn}`;
    this.feed = [];
    this.seq = 0;
  }

  appendLog(runId: string, type: string, payload: Record<string, unknown>) {
    const l = this.logs.get(runId) ?? [];
    // Strictly increasing timestamps so `before` paging is exact.
    const at = new Date(this.now().getTime() + l.length).toISOString();
    l.push({ event_id: `${runId}-ev${l.length + 1}`, type, at, payload });
    this.logs.set(runId, l);
  }

  private endRun(r: Run, status: string) {
    r.status = status;
    r.ended_at = this.iso();
    this.push(r.project_id);
  }

  private newTask(pid: string, title: string, instructions: string, placementId: string | null, parent: string | null, by: string): Task {
    const t: Task = {
      id: `task${++this.idn}`, project_id: pid, parent_task_id: parent, depends_on: [], placement_id: placementId, title, instructions, acceptance: "", constraints: "",
      status: "pending", status_reason: "", created_by: by, isolation: "worktree", branch: null, depth: 0, attempts: 1, current_run_id: null,
      created_at: this.iso(), updated_at: this.iso(), started_at: null, ended_at: null,
    };
    this.tasks.push(t);
    this.push(pid);
    return t;
  }

  private newRun(pid: string, taskId: string | null, placementId: string, kind: Run["kind"], previous: string | null = null): Run {
    const pl = this.placements.find((x) => x.id === placementId);
    const r: Run = {
      id: `run${++this.idn}`, project_id: pid, kind, task_id: taskId, placement_id: placementId, agent: pl?.name ?? "?", runtime: pl?.runtime ?? "claude_code",
      attempt: this.runs.filter((x) => x.task_id === taskId && taskId).length + 1, previous_run_id: previous, trigger: "remote", status: "starting", status_reason: "",
      exit_code: null, session_id: `sess-${this.idn}`, branch: null, created_at: this.iso(), started_at: null, ended_at: null, plan: [], questions: [], created_tasks: [],
      ai_report: null, collected: null,
    };
    this.runs.push(r);
    this.push(pid);
    return r;
  }

  private touch(t: Task) {
    t.updated_at = new Date(Math.max(this.now().getTime(), Date.parse(t.updated_at) + 1)).toISOString();
    this.push(t.project_id);
  }

  private projectOr404(pid: string) {
    const p = this.projects.find((x) => x.id === pid);
    if (!p) throw new HttpErr(404, "not_found", "프로젝트를 찾을 수 없습니다");
    return p;
  }

  private taskOr404(tid: string) {
    const t = this.tasks.find((x) => x.id === tid);
    if (!t) throw new HttpErr(404, "not_found", "작업을 찾을 수 없습니다");
    return t;
  }

  private iso() {
    return this.now().toISOString();
  }

  // ---------------- demo data ----------------

  private seed() {
    this.projects.push(
      { id: "proj-web", name: "웹 서비스 리뉴얼", description: "로그인·결제 개편 (목업 데이터)", manager_placement_id: "pl-mgr-web", manager_hold: null },
      { id: "proj-ml", name: "학습 파이프라인", description: "모델 학습 자동화 (목업 데이터)", manager_placement_id: "pl-mgr-ml", manager_hold: null },
    );
    const pl = (id: string, project_id: string, role: "manager" | "worker", name: string, runtime: string): Placement => ({
      id, project_id, role, name, role_description: role === "manager" ? "작업 분배와 검토" : "구현 담당", runtime, model: null, generic: false, retired: false,
    });
    this.placements.push(
      pl("pl-mgr-web", "proj-web", "manager", "메인 관리 AI", "claude_code"),
      pl("pl-fe", "proj-web", "worker", "프론트엔드 작업자", "claude_code"),
      pl("pl-be", "proj-web", "worker", "백엔드 작업자", "codex"),
      pl("pl-mgr-ml", "proj-ml", "manager", "메인 관리 AI", "codex"),
    );
    const root = this.newTask("proj-web", "로그인 개편", "로그인 화면과 API를 개편", "pl-mgr-web", null, "user");
    root.status = "running";
    const fe = this.newTask("proj-web", "로그인 폼 검증", "비밀번호 최소 8자 검증 추가", "pl-fe", root.id, "manager");
    const feRun = this.newRun("proj-web", fe.id, "pl-fe", "task");
    feRun.status = "running";
    feRun.started_at = this.iso();
    fe.current_run_id = feRun.id;
    fe.status = "running";
    for (let i = 0; i < 130; i++) this.appendLog(feRun.id, i % 9 === 8 ? "agent.error" : "agent.message", { text: `로그 ${i + 1}: 파일 분석 중 (목업)` });
    const sub = this.newTask("proj-web", "폼 컴포넌트 테스트 작성", "서브에이전트가 만든 하위 작업", "pl-fe", fe.id, "agent");
    sub.status = "pending";

    const be = this.newTask("proj-web", "로그인 API 오류 코드 정리", "401/403 구분", "pl-be", root.id, "manager");
    const beRun = this.newRun("proj-web", be.id, "pl-be", "task");
    be.current_run_id = beRun.id;
    for (let i = 0; i < 8; i++) this.appendLog(beRun.id, "agent.message", { text: `테스트 실행 ${i + 1} (목업)` });
    this.finishRun(beRun.id, "failed");

    const qt = this.newTask("proj-web", "세션 만료 정책", "세션 유지 시간 결정", "pl-be", root.id, "manager");
    const qRun = this.newRun("proj-web", qt.id, "pl-be", "task");
    qRun.status = "running";
    qt.current_run_id = qRun.id;
    qt.status = "needs_input";
    const question: WireQuestion = { id: "q1", text: "로그인 세션을 며칠 유지할까요? (목업 질문)", asked_at: this.iso(), answer: null, answered_at: null };
    qRun.questions.push(question);

    const ap = this.newTask("proj-web", "DB 마이그레이션 실행", "개발 DB에 users.password_changed_at 컬럼 추가 (목업)", "pl-be", root.id, "manager");
    ap.status = "needs_approval";

    const ml = this.newTask("proj-ml", "데이터 전처리", "결측치 정리", null, null, "user");
    ml.status = "completed";
  }
}

const active = (s: string) => s === "starting" || s === "running";

function view(r: Stored): WireRequest {
  const { hash: _h, http: _s, device: _d, ...v } = r;
  return { ...v };
}

export function stableStringify(v: unknown): string {
  if (v === null || typeof v !== "object") return JSON.stringify(v) ?? "null";
  if (Array.isArray(v)) return `[${v.map(stableStringify).join(",")}]`;
  const o = v as Record<string, unknown>;
  return `{${Object.keys(o)
    .sort()
    .filter((k) => o[k] !== undefined)
    .map((k) => `${JSON.stringify(k)}:${stableStringify(o[k])}`)
    .join(",")}}`;
}
