// In-memory MOCK of the computer side of Remote API v1.
// Purpose: UI development and client tests only. Everything it returns is fabricated demo data;
// the UI labels a mock computer as "목업" everywhere. It is also a readable reference of the
// server rules the client relies on (idempotency, versions, retention, revocation).

import {
  API_PREFIX,
  API_VERSION,
  type AttentionItem,
  type Board,
  type Capabilities,
  type ErrorCode,
  type LogLine,
  type Placement,
  type ProjectSummary,
  type RemoteEvent,
  type RemoteRequest,
  type RequestStatus,
  type Run,
  type Task,
} from "./contract";
import type { FetchLike } from "./client";

export const MOCK_BASE_URL = "mock://demo-computer";

interface Device {
  id: string;
  name: string;
  token: string;
  revoked: boolean;
  paired_at: string;
  scopes: ("read" | "control")[];
}

type Dist<T> = T extends unknown ? Omit<T, "seq" | "at"> : never;

class HttpErr extends Error {
  constructor(readonly status: number, readonly code: ErrorCode, msg: string) {
    super(msg);
  }
}

export interface MockOptions {
  pairingCode?: string;
  /** Number of events kept for cursor resume. */
  retention?: number;
  now?: () => Date;
  /** Simulate the computer being off / unreachable. */
  offline?: boolean;
}

export class MockComputer {
  pairingCode: string;
  pairingExpiresAt: number;
  offline: boolean;
  /** Drop the next N responses after the server processed the request (response lost). */
  dropResponses = 0;
  readonly devices: Device[] = [];
  readonly projects: ProjectSummary[] = [];
  readonly placements: Placement[] = [];
  readonly tasks: Task[] = [];
  readonly runs: Run[] = [];
  readonly attention: AttentionItem[] = [];
  readonly logs = new Map<string, LogLine[]>();
  readonly requests = new Map<string, { hash: string; status: RequestStatus }>();
  /** How many times each request actually produced work (for duplicate checks in tests). */
  readonly executions = new Map<string, number>();
  private events: RemoteEvent[] = [];
  private seq = 0;
  private idn = 0;
  private readonly retention: number;
  private readonly now: () => Date;

  constructor(opts: MockOptions = {}) {
    this.pairingCode = opts.pairingCode ?? "483921";
    this.retention = opts.retention ?? 500;
    this.now = opts.now ?? (() => new Date());
    this.pairingExpiresAt = this.now().getTime() + 10 * 60_000;
    this.offline = opts.offline ?? false;
    this.seed();
  }

  /** fetch-compatible entry point used by RemoteClient. */
  readonly fetch: FetchLike = async (input, init) => {
    if (this.offline) throw new TypeError("Failed to fetch");
    const url = new URL(input.replace(/^mock:\/\/[^/]+/, "http://mock"));
    const method = init?.method ?? "GET";
    let status = 200;
    let body: unknown;
    try {
      if (!url.pathname.startsWith(API_PREFIX)) throw new HttpErr(404, "not_found", "unknown path");
      const ver = new Headers(init?.headers).get("AgentDock-Api-Version");
      if (ver !== API_VERSION) throw new HttpErr(400, "unsupported_version", `api version ${ver}`);
      body = this.route(method, url.pathname.slice(API_PREFIX.length), url.searchParams, init);
    } catch (e) {
      if (!(e instanceof HttpErr)) throw e;
      status = e.status;
      body = { error: { code: e.code, message: e.message, retryable: e.status >= 500 || e.status === 429 } };
    }
    if (this.dropResponses > 0) {
      this.dropResponses--;
      throw new TypeError("Failed to fetch"); // processed, but the phone never sees the answer
    }
    return new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
  };

  // ---------------- routing ----------------

  private route(method: string, path: string, q: URLSearchParams, init?: RequestInit): unknown {
    const json = () => (init?.body ? JSON.parse(String(init.body)) : {});
    if (method === "GET" && path === "/info")
      return { api_versions: [API_VERSION], computer_id: "mock-pc", computer_name: "데모 컴퓨터 (목업)", pairing_open: true, network: "lan" };
    if (method === "POST" && path === "/pair") return this.pair(json());

    const dev = this.auth(init);
    let m: RegExpMatchArray | null;
    if (method === "DELETE" && path === "/device") {
      dev.revoked = true;
      return { revoked: true };
    }
    if (method === "GET" && path === "/capabilities") return this.capabilities(dev);
    if (method === "GET" && path === "/projects")
      return { cursor: String(this.seq), generated_at: this.iso(), projects: this.projects };
    if (method === "GET" && (m = path.match(/^\/projects\/([^/]+)\/board$/))) return this.board(decodeURIComponent(m[1]));
    if (method === "GET" && path === "/events") return this.eventPage(q.get("cursor") ?? "0");
    if (method === "GET" && (m = path.match(/^\/runs\/([^/]+)\/log$/))) return this.logPage(decodeURIComponent(m[1]), q);
    if (method === "GET" && (m = path.match(/^\/runs\/([^/]+)\/result$/))) return this.resultView(decodeURIComponent(m[1]));
    if (method === "GET" && (m = path.match(/^\/runs\/([^/]+)\/diff$/))) return this.diffChunk(decodeURIComponent(m[1]), q);
    if (method === "POST" && path === "/requests") {
      if (!dev.scopes.includes("control")) throw new HttpErr(403, "forbidden_scope", "read-only device");
      return this.submit(json());
    }
    if (method === "GET" && (m = path.match(/^\/requests\/([^/]+)$/))) {
      const r = this.requests.get(decodeURIComponent(m[1]));
      if (!r) throw new HttpErr(404, "not_found", "request not received");
      return r.status;
    }
    throw new HttpErr(404, "not_found", `${method} ${path}`);
  }

  private auth(init?: RequestInit): Device {
    const h = new Headers(init?.headers).get("Authorization") ?? "";
    const dev = this.devices.find((d) => `Bearer ${d.token}` === h);
    if (!dev) throw new HttpErr(401, "unauthorized", "invalid token");
    if (dev.revoked) throw new HttpErr(401, "device_revoked", "device revoked");
    return dev;
  }

  private pair(req: { code?: string; device_name?: string }) {
    if (this.now().getTime() > this.pairingExpiresAt) throw new HttpErr(400, "pairing_code_expired", "code expired");
    if (req.code !== this.pairingCode) throw new HttpErr(400, "pairing_code_invalid", "wrong code");
    const dev: Device = {
      id: `dev-${++this.idn}`,
      name: req.device_name || "phone",
      token: `tok-${Math.random().toString(36).slice(2)}${Math.random().toString(36).slice(2)}`,
      revoked: false,
      paired_at: this.iso(),
      scopes: ["read", "control"],
    };
    this.devices.push(dev);
    this.pairingCode = `${Math.floor(100000 + Math.random() * 900000)}`; // one-time
    return {
      device_id: dev.id,
      token: dev.token,
      token_expires_at: null,
      computer_id: "mock-pc",
      computer_name: "데모 컴퓨터 (목업)",
      scopes: dev.scopes,
      projects: "all",
    };
  }

  private capabilities(dev: Device): Capabilities {
    return {
      api_version: API_VERSION,
      computer_id: "mock-pc",
      computer_name: "데모 컴퓨터 (목업)",
      device: { id: dev.id, name: dev.name, scopes: dev.scopes, projects: "all", paired_at: dev.paired_at },
      features: { goal: true, start_task: true, stop: true, retry: true, answer: true, approve: true, diff: true, support_diagnosis: true },
      runtimes: [
        { id: "claude_code", label: "Claude Code", available: true, delegation: true, note: "" },
        { id: "codex", label: "Codex", available: true, delegation: true, note: "" },
      ],
      limits: { max_log_page: 200, max_diff_bytes: 4000, max_goal_chars: 8000, event_retention: this.retention },
      server_time: this.iso(),
    };
  }

  board(projectId: string): Board {
    const project = this.projects.find((p) => p.id === projectId);
    if (!project) throw new HttpErr(404, "not_found", "project");
    return {
      cursor: String(this.seq),
      generated_at: this.iso(),
      project,
      placements: this.placements.filter((p) => p.project_id === projectId),
      tasks: this.tasks.filter((t) => t.project_id === projectId),
      runs: this.runs.filter((r) => r.project_id === projectId),
      attention: this.attention.filter((a) => a.project_id === projectId),
    };
  }

  private eventPage(cursor: string) {
    const c = Number(cursor);
    const oldest = this.events[0]?.seq ?? this.seq + 1;
    if (!Number.isFinite(c) || c > this.seq || (c < oldest - 1 && this.events.length > 0))
      return { events: [], next_cursor: String(this.seq), reset: true };
    const events = this.events.filter((e) => e.seq > c);
    return { events, next_cursor: String(this.seq), reset: false };
  }

  private logPage(runId: string, q: URLSearchParams) {
    const run = this.runs.find((r) => r.id === runId);
    if (!run) throw new HttpErr(404, "not_found", "run");
    const all = this.logs.get(runId) ?? [];
    const limit = Math.min(Number(q.get("limit") ?? 100), 200);
    let lines: LogLine[];
    if (q.has("after")) lines = all.filter((l) => l.seq > Number(q.get("after"))).slice(0, limit);
    else if (q.has("before")) lines = all.filter((l) => l.seq < Number(q.get("before"))).slice(-limit);
    else lines = all.slice(-limit);
    const first = lines[0]?.seq ?? 0;
    return {
      run_id: runId,
      lines,
      first_seq: first,
      last_seq: lines[lines.length - 1]?.seq ?? (q.has("after") ? Number(q.get("after")) : 0),
      has_more_before: all.length > 0 && first > all[0].seq,
      gap: false,
      live: run.status === "running" || run.status === "starting",
      retention: "memory",
    };
  }

  private resultView(runId: string) {
    const run = this.runs.find((r) => r.id === runId);
    if (!run) throw new HttpErr(404, "not_found", "run");
    const done = run.status === "completed" || run.status === "failed";
    return {
      run_id: runId,
      task_id: run.task_id,
      status: run.status,
      result: done
        ? {
            reported: true,
            outcome: run.status === "completed" ? "success" : "failed",
            summary: run.status === "completed" ? "로그인 폼 검증 로직을 추가하고 테스트를 작성했습니다. (목업)" : "테스트 2개가 실패했습니다. (목업)",
            changed_files: [
              { status: "M", path: "src/auth/login.ts" },
              { status: "A", path: "src/auth/login.test.ts" },
            ],
            verification: [
              { command: "npm test", result: run.status === "completed" ? "12 passed" : "10 passed, 2 failed", passed: run.status === "completed" },
            ],
            remaining_issues: run.status === "completed" ? ["E2E 테스트는 실행하지 않음"] : ["비밀번호 길이 검증 실패"],
            collected: { exit_code: run.exit_code, commits: [], tool_failures: run.status === "failed" ? 2 : 0, runtime_error: false },
          }
        : null,
      diagnosis:
        run.status === "failed"
          ? { summary: "테스트 기대값과 구현이 다릅니다. (목업 진단)", evidence: ["login.test.ts:42 expected 8, got 6"], suggestions: ["최소 길이 상수를 확인하고 재시도"] }
          : null,
    };
  }

  private diffChunk(runId: string, q: URLSearchParams) {
    const path = q.get("path") ?? "";
    const full =
      `--- a/${path}\n+++ b/${path}\n@@ -1,6 +1,14 @@\n import { api } from "../api";\n-export function login(u, p) {\n+export function login(u: string, p: string) {\n+  if (p.length < 8) throw new Error("password too short");\n   return api.post("/login", { u, p });\n }\n` +
      Array.from({ length: 120 }, (_, i) => `+// line ${i + 1} (목업 diff)`).join("\n");
    const offset = Number(q.get("offset") ?? 0);
    const max = 4000;
    const text = full.slice(offset, offset + max);
    const next = offset + max < full.length ? offset + max : null;
    return { run_id: runId, path, text, offset, next_offset: next, total_bytes: full.length };
  }

  // ---------------- requests ----------------

  private submit(req: RemoteRequest): RequestStatus {
    const hash = stableHash({ kind: req.kind, project_id: req.project_id, expected_version: req.expected_version, body: req.body });
    const prev = this.requests.get(req.request_id);
    if (prev) {
      if (prev.hash !== hash) throw new HttpErr(409, "request_id_conflict", "request_id reused with another body");
      return prev.status;
    }
    if (!this.projects.some((p) => p.id === req.project_id)) throw new HttpErr(403, "forbidden_project", "project");
    const st: RequestStatus = {
      request_id: req.request_id,
      kind: req.kind,
      project_id: req.project_id,
      state: "accepted",
      reason: "컴퓨터가 요청을 접수했습니다",
      error_code: null,
      task_id: null,
      run_id: null,
      received_at: this.iso(),
      updated_at: this.iso(),
    };
    try {
      this.apply(req, st);
    } catch (e) {
      if (!(e instanceof HttpErr)) throw e;
      // Rejections are recorded too, so a retry with the same id gets the same answer.
      st.state = "rejected";
      st.error_code = e.code;
      st.reason = e.message;
      this.requests.set(req.request_id, { hash, status: st });
      throw e;
    }
    this.requests.set(req.request_id, { hash, status: st });
    this.executions.set(req.request_id, (this.executions.get(req.request_id) ?? 0) + 1);
    this.push({ type: "request.update", request: { ...st } });
    return { ...st };
  }

  private apply(req: RemoteRequest, st: RequestStatus) {
    const b = req.body as Record<string, string | null>;
    switch (req.kind) {
      case "goal": {
        const mgr = this.placements.find((p) => p.project_id === req.project_id && p.role === "manager" && !p.retired);
        if (!mgr) throw new HttpErr(409, "not_supported", "프로젝트에 관리 AI가 없습니다");
        const run = this.newRun(req.project_id, null, mgr.id, "manager_turn", null);
        st.run_id = run.id;
        st.reason = "관리 AI inbox에 전달됨";
        return;
      }
      case "start_task": {
        const task = this.newTask(req.project_id, b.title ?? "", b.instructions ?? "", b.placement_id ?? null, b.parent_task_id ?? null);
        const run = this.newRun(req.project_id, task.id, b.placement_id ?? "", "task", null);
        task.current_run_id = run.id;
        task.status = "running";
        this.bumpTask(task);
        st.task_id = task.id;
        st.run_id = run.id;
        return;
      }
      case "stop": {
        const run = this.runs.find((r) => r.id === b.run_id);
        if (!run) throw new HttpErr(404, "not_found", "run");
        this.checkVersion(run.version, req.expected_version);
        if (!run.controls.stop) throw new HttpErr(409, "not_supported", run.controls.reason ?? "중지할 수 없는 실행입니다");
        run.status = "cancelled";
        run.status_reason = "원격 요청으로 중지";
        run.ended_at = this.iso();
        run.controls = { stop: false, retry: false, answer: false, reason: "종료된 실행" };
        this.bumpRun(run);
        const task = this.tasks.find((t) => t.id === run.task_id);
        if (task) {
          task.status = "cancelled";
          task.controls = { stop: false, retry: true, answer: false, reason: null };
          this.bumpTask(task);
        }
        st.state = "completed";
        st.run_id = run.id;
        st.reason = "실행이 중지됐습니다";
        return;
      }
      case "retry": {
        const task = this.tasks.find((t) => t.id === b.task_id);
        if (!task) throw new HttpErr(404, "not_found", "task");
        this.checkVersion(task.version, req.expected_version);
        if (!task.controls.retry) throw new HttpErr(409, "not_supported", task.controls.reason ?? "재시도할 수 없습니다");
        const run = this.newRun(task.project_id, task.id, task.placement_id ?? "", "task", null);
        task.attempts++;
        task.current_run_id = run.id;
        task.status = "running";
        task.controls = { stop: true, retry: false, answer: false, reason: null };
        this.bumpTask(task);
        for (const a of this.attention.filter((x) => x.task_id === task.id && x.kind === "failure")) this.removeAttention(a);
        st.task_id = task.id;
        st.run_id = run.id;
        return;
      }
      case "answer":
      case "approve":
      case "deny": {
        const item = this.attention.find((a) => a.id === b.attention_id);
        if (!item) throw new HttpErr(409, "already_handled", "이미 처리됐거나 만료된 요청입니다");
        if (item.expires_at && Date.parse(item.expires_at) < this.now().getTime())
          throw new HttpErr(409, "already_handled", "만료된 요청입니다");
        this.checkVersion(item.version, req.expected_version);
        this.removeAttention(item);
        const task = this.tasks.find((t) => t.id === item.task_id);
        if (task) {
          task.status = req.kind === "deny" ? "cancelled" : "running";
          this.bumpTask(task);
        }
        st.state = "completed";
        st.task_id = item.task_id;
        st.run_id = item.run_id;
        st.reason = req.kind === "answer" ? "답변이 전달됐습니다" : req.kind === "approve" ? "승인됐습니다" : "거부됐습니다";
        return;
      }
    }
  }

  private checkVersion(current: number, expected: number | null) {
    if (expected !== null && expected !== current)
      throw new HttpErr(409, "stale_version", `상태가 바뀌었습니다 (본 버전 ${expected}, 현재 ${current})`);
  }

  // ---------------- simulation helpers (also used by tests) ----------------

  /** Advance demo work: running runs emit logs and eventually finish. */
  tick() {
    for (const run of this.runs) {
      if (run.status === "starting") {
        run.status = "running";
        run.started_at = this.iso();
        this.bumpRun(run);
        continue;
      }
      if (run.status !== "running") continue;
      const lines = this.logs.get(run.id) ?? [];
      this.appendLog(run.id, lines.length % 3 === 2 ? "stderr" : "agent", `[${run.id}] 단계 ${lines.length + 1} 진행 중 (목업)`);
      if (run.session_kind === "managed" && lines.length > 12 && run.kind === "task") this.finishRun(run.id, "completed");
      if (run.kind === "manager_turn" && lines.length > 6) this.finishRun(run.id, "completed");
    }
  }

  finishRun(runId: string, status: "completed" | "failed") {
    const run = this.runs.find((r) => r.id === runId)!;
    run.status = status;
    run.ended_at = this.iso();
    run.exit_code = status === "completed" ? 0 : 1;
    run.has_result = true;
    run.controls = { stop: false, retry: false, answer: false, reason: "종료된 실행" };
    this.bumpRun(run);
    const task = this.tasks.find((t) => t.id === run.task_id);
    if (task) {
      task.status = status;
      task.ended_at = this.iso();
      task.controls = { stop: false, retry: status === "failed", answer: false, reason: null };
      this.bumpTask(task);
      if (status === "failed")
        this.addAttention({ kind: "failure", project_id: task.project_id, task_id: task.id, run_id: run.id, title: `실패: ${task.title}`, text: "테스트가 실패했습니다", scope: null, actions: ["retry", "open"] });
    }
    for (const r of this.requests.values())
      if (r.status.run_id === runId && r.status.state !== "completed") {
        r.status = { ...r.status, state: status === "completed" ? "completed" : "failed", reason: status === "completed" ? "실행 완료" : "실행 실패", updated_at: this.iso() };
        this.push({ type: "request.update", request: { ...r.status } });
      }
  }

  /** Simulates an action done on the desktop (concurrent operator). */
  bumpTaskExternally(taskId: string, status: Task["status"]) {
    const t = this.tasks.find((x) => x.id === taskId)!;
    t.status = status;
    this.bumpTask(t);
  }

  revokeAll() {
    for (const d of this.devices) d.revoked = true;
    for (const d of this.devices) this.push({ type: "device.revoked", device_id: d.id });
  }

  appendLog(runId: string, stream: LogLine["stream"], text: string) {
    const lines = this.logs.get(runId) ?? [];
    lines.push({ seq: (lines[lines.length - 1]?.seq ?? 0) + 1, t: this.iso(), stream, text });
    this.logs.set(runId, lines);
  }

  addAttention(a: Omit<AttentionItem, "id" | "created_at" | "expires_at" | "version"> & { expires_at?: string | null }) {
    const item: AttentionItem = { ...a, id: `att-${++this.idn}`, created_at: this.iso(), expires_at: a.expires_at ?? null, version: 1 };
    this.attention.push(item);
    this.push({ type: "attention.upsert", item });
    this.refreshCounts(item.project_id);
    return item;
  }

  private removeAttention(a: AttentionItem) {
    this.attention.splice(this.attention.indexOf(a), 1);
    this.push({ type: "attention.removed", project_id: a.project_id, id: a.id, version: a.version + 1 });
    this.refreshCounts(a.project_id);
  }

  private newTask(projectId: string, title: string, instructions: string, placementId: string | null, parent: string | null): Task {
    const t: Task = {
      id: `task-${++this.idn}`,
      project_id: projectId,
      parent_task_id: parent,
      depends_on: [],
      placement_id: placementId,
      title,
      instructions,
      acceptance: "",
      constraints: "",
      status: "pending",
      status_reason: "",
      created_by: "user",
      attempts: 1,
      current_run_id: null,
      created_at: this.iso(),
      updated_at: this.iso(),
      started_at: null,
      ended_at: null,
      controls: { stop: false, retry: false, answer: false, reason: null },
      version: 0,
    };
    this.tasks.push(t);
    this.bumpTask(t);
    return t;
  }

  private newRun(projectId: string, taskId: string | null, placementId: string, kind: Run["kind"], parent: string | null, sessionKind: Run["session_kind"] = "managed"): Run {
    const r: Run = {
      id: `run-${++this.idn}`,
      project_id: projectId,
      kind,
      task_id: taskId,
      placement_id: placementId,
      parent_run_id: parent,
      attempt: 1,
      session_kind: sessionKind,
      status: "starting",
      status_reason: "",
      created_at: this.iso(),
      started_at: null,
      ended_at: null,
      exit_code: null,
      has_result: false,
      controls:
        sessionKind === "observed"
          ? { stop: false, retry: false, answer: false, reason: "관찰 전용 세션은 AgentDock이 제어할 수 없습니다" }
          : { stop: true, retry: false, answer: false, reason: null },
      version: 0,
    };
    this.runs.push(r);
    this.bumpRun(r);
    return r;
  }

  private bumpTask(t: Task) {
    t.version++;
    t.updated_at = this.iso();
    this.push({ type: "task.upsert", task: { ...t } });
    this.refreshCounts(t.project_id);
  }

  private bumpRun(r: Run) {
    r.version++;
    this.push({ type: "run.upsert", run: { ...r } });
    this.refreshCounts(r.project_id);
  }

  private refreshCounts(projectId: string) {
    const p = this.projects.find((x) => x.id === projectId);
    if (!p) return;
    const tasks = this.tasks.filter((t) => t.project_id === projectId);
    const counts = {
      running: tasks.filter((t) => t.status === "running").length,
      failed: tasks.filter((t) => t.status === "failed").length,
      attention: this.attention.filter((a) => a.project_id === projectId).length,
      total: tasks.length,
    };
    const busy = this.runs.some((r) => r.project_id === projectId && r.kind === "manager_turn" && (r.status === "running" || r.status === "starting"));
    if (JSON.stringify(counts) === JSON.stringify(p.counts) && p.manager?.busy === busy) return;
    p.counts = counts;
    if (p.manager) p.manager.busy = busy;
    p.version++;
    p.updated_at = this.iso();
    this.push({ type: "project.upsert", project: { ...p, counts: { ...counts } } });
  }

  private push(e: Dist<RemoteEvent>) {
    this.events.push({ ...e, seq: ++this.seq, at: this.iso() } as RemoteEvent);
    if (this.events.length > this.retention) this.events.splice(0, this.events.length - this.retention);
  }

  private iso() {
    return this.now().toISOString();
  }

  // ---------------- demo data ----------------

  private seed() {
    const mk = (id: string, name: string, description: string, mgr: string): ProjectSummary => ({
      id,
      name,
      description,
      manager: { placement_id: mgr, name: "메인 관리 AI", runtime: "claude_code", busy: false },
      counts: { running: 0, failed: 0, attention: 0, total: 0 },
      updated_at: this.iso(),
      version: 1,
    });
    this.projects.push(mk("proj-web", "웹 서비스 리뉴얼", "로그인·결제 개편 (목업 데이터)", "pl-mgr-web"));
    this.projects.push(mk("proj-ml", "학습 파이프라인", "모델 학습 자동화 (목업 데이터)", "pl-mgr-ml"));
    const pl = (id: string, project_id: string, role: Placement["role"], name: string, runtime: string): Placement => ({
      id, project_id, role, name, role_description: role === "manager" ? "작업 분배와 검토" : "구현 담당", runtime, model: null, generic: false, retired: false,
    });
    this.placements.push(
      pl("pl-mgr-web", "proj-web", "manager", "메인 관리 AI", "claude_code"),
      pl("pl-fe", "proj-web", "worker", "프론트엔드 작업자", "claude_code"),
      pl("pl-be", "proj-web", "worker", "백엔드 작업자", "codex"),
      pl("pl-mgr-ml", "proj-ml", "manager", "메인 관리 AI", "codex"),
    );

    const root = this.newTask("proj-web", "로그인 개편", "로그인 화면과 API를 개편", "pl-mgr-web", null);
    root.created_by = "user";
    const fe = this.newTask("proj-web", "로그인 폼 검증", "비밀번호 최소 8자 검증 추가", "pl-fe", root.id);
    fe.created_by = "manager";
    const feRun = this.newRun("proj-web", fe.id, "pl-fe", "task", null);
    feRun.status = "running";
    feRun.started_at = this.iso();
    fe.current_run_id = feRun.id;
    fe.status = "running";
    fe.controls = { stop: true, retry: false, answer: false, reason: null };
    this.bumpTask(fe);
    const sub = this.newRun("proj-web", fe.id, "pl-fe", "task", feRun.id, "observed");
    sub.status = "running";
    sub.status_reason = "서브에이전트 (관찰 전용)";
    for (let i = 0; i < 40; i++) this.appendLog(feRun.id, i % 7 === 6 ? "stderr" : "agent", `로그 ${i + 1}: 파일 분석 중 (목업)`);

    const be = this.newTask("proj-web", "로그인 API 오류 코드 정리", "401/403 구분", "pl-be", root.id);
    const beRun = this.newRun("proj-web", be.id, "pl-be", "task", null);
    be.current_run_id = beRun.id;
    for (let i = 0; i < 8; i++) this.appendLog(beRun.id, "agent", `테스트 실행 ${i + 1} (목업)`);
    this.finishRun(beRun.id, "failed");

    const q = this.newTask("proj-web", "세션 만료 정책", "세션 유지 시간 결정", "pl-mgr-web", root.id);
    q.status = "needs_input";
    this.bumpTask(q);
    this.addAttention({ kind: "question", project_id: "proj-web", task_id: q.id, run_id: null, title: "세션 유지 시간", text: "로그인 세션을 며칠 유지할까요? (목업 질문)", scope: null, actions: ["answer", "open"] });
    const ap = this.newTask("proj-web", "DB 마이그레이션 실행", "users 테이블 컬럼 추가", "pl-be", root.id);
    ap.status = "needs_approval";
    this.bumpTask(ap);
    this.addAttention({ kind: "approval", project_id: "proj-web", task_id: ap.id, run_id: null, title: "마이그레이션 승인", text: "개발 DB에 users.password_changed_at 컬럼을 추가합니다. (목업)", scope: "개발 DB 스키마 변경 1건", actions: ["approve", "deny", "open"] });

    const ml = this.newTask("proj-ml", "데이터 전처리", "결측치 정리", null, null);
    ml.status = "completed";
    this.bumpTask(ml);
  }
}

export function stableHash(v: unknown): string {
  const s = stableStringify(v);
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 16777619) >>> 0;
  return `${h.toString(16)}:${s.length}`;
}

export function stableStringify(v: unknown): string {
  if (v === null || typeof v !== "object") return JSON.stringify(v);
  if (Array.isArray(v)) return `[${v.map(stableStringify).join(",")}]`;
  const o = v as Record<string, unknown>;
  return `{${Object.keys(o)
    .sort()
    .filter((k) => o[k] !== undefined)
    .map((k) => `${JSON.stringify(k)}:${stableStringify(o[k])}`)
    .join(",")}}`;
}
