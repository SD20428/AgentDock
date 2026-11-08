// HTTP client for the computer's Remote API v1 (desktop/docs/REMOTE_API.md).
// The token lives in memory here: never in a URL, a log line or an error message.
// TLS: the computer uses a self-signed certificate that must be pinned to the QR fingerprint.
// That is the transport's job (see transport.ts) — plain browser fetch cannot do it.

import { API_VERSION, ERROR_CODES, type Board, type ErrorCode, type FeedPage, type LogPage, type ProjectsSnapshot, type RemoteRequest, type RequestStatus } from "./contract";
import { mapLog, mapProject, mapRequest, mapStatus } from "./map";
import type { Envelope, WireFeed, WireHello, WireLog, WirePairResponse, WireProject, WireRequest, WireStatus } from "./wire";

export type FetchLike = (input: string, init?: RequestInit) => Promise<Response>;

export type ClientErrorCode = ErrorCode | "network" | "timeout" | "bad_response";

export class ApiError extends Error {
  constructor(
    readonly code: ClientErrorCode,
    message: string,
    readonly status: number | null,
    /** stale_state: what the computer has now. */
    readonly current?: { status: string; current_run_id: string | null; updated_at: string },
  ) {
    super(message);
    this.name = "ApiError";
  }
  /** The request may or may not have reached the computer. */
  get outcomeUnknown(): boolean {
    return this.code === "network" || this.code === "timeout";
  }
}

/** `host`, `host:port`, `https://host:port` → `https://host:port`. IPv6 must be bracketed. */
export function normalizeBaseUrl(raw: string, defaultPort?: number): string {
  let s = raw.trim().replace(/\/+$/, "");
  if (s.startsWith("mock://")) return s;
  if (!/^[a-z]+:\/\//i.test(s)) s = `https://${s}`;
  const u = new URL(s);
  if (u.protocol !== "https:") throw new Error("컴퓨터는 HTTPS 주소만 사용합니다");
  if (u.username || u.password) throw new Error("주소에 계정 정보를 넣을 수 없습니다");
  if (u.pathname !== "/" && u.pathname !== "") throw new Error("주소에는 호스트와 포트만 입력하세요");
  const port = u.port || (defaultPort ? String(defaultPort) : "");
  return `https://${u.hostname}${port ? `:${port}` : ""}`;
}

export interface ClientOptions {
  baseUrl: string;
  token?: string | null;
  fetch: FetchLike;
  timeoutMs?: number;
}

export class RemoteClient {
  readonly baseUrl: string;
  private token: string | null;
  private readonly fetchImpl: FetchLike;
  private readonly timeoutMs: number;

  constructor(opts: ClientOptions) {
    this.baseUrl = normalizeBaseUrl(opts.baseUrl);
    this.token = opts.token ?? null;
    this.fetchImpl = opts.fetch;
    this.timeoutMs = opts.timeoutMs ?? 15_000;
  }

  // ---- unauthenticated ----

  hello() {
    return this.call<WireHello>("GET", "/v1/hello", undefined, { auth: false });
  }
  pair(code: string, deviceName: string, platform: string) {
    return this.call<WirePairResponse>("POST", "/v1/pair", { code, device_name: deviceName, platform }, { auth: false });
  }

  // ---- reads ----

  async status(now: string): Promise<ProjectsSnapshot> {
    return mapStatus(await this.call<WireStatus>("GET", "/v1/status"), now);
  }
  async project(projectId: string, canOperate: boolean, now: string): Promise<Board> {
    return mapProject(await this.call<WireProject>("GET", `/v1/projects/${enc(projectId)}`), canOperate, now);
  }
  async events(cursor: string, waitSecs: number, signal?: AbortSignal): Promise<FeedPage> {
    const w = await this.call<WireFeed>("GET", `/v1/events?cursor=${enc(cursor)}&wait=${waitSecs}`, undefined, { signal, timeoutMs: (waitSecs + 10) * 1000 });
    const changed = w.items.filter((i) => i.kind !== "resync" && i.kind !== "offline").map((i) => i.project_id);
    const offline = [...w.items].reverse().find((i) => i.kind === "offline");
    return { cursor: w.cursor, resync: w.resync || w.items.some((i) => i.kind === "resync"), changedProjects: [...new Set(changed)], offline: offline ? offline.state ?? "shutdown" : null };
  }
  async log(runId: string, q: { limit: number; before?: string; tail?: boolean }): Promise<LogPage> {
    const p = new URLSearchParams({ limit: String(q.limit) });
    if (q.before) p.set("before", q.before);
    if (q.tail) p.set("tail", "1");
    return mapLog(await this.call<WireLog>("GET", `/v1/runs/${enc(runId)}/log?${p}`));
  }

  // ---- writes (idempotent by request_id) ----

  /**
   * Sends a write. A rejected write comes back with an error HTTP status but a `data` body;
   * it is returned as a RequestStatus (state "rejected"), not thrown.
   */
  async submit(req: RemoteRequest): Promise<RequestStatus> {
    const { method, path, body } = route(req);
    return mapRequest(await this.call<WireRequest>(method, path, { ...body, request_id: req.request_id }, { dataOnError: true }));
  }
  async requestStatus(requestId: string): Promise<RequestStatus> {
    return mapRequest(await this.call<WireRequest>("GET", `/v1/requests/${enc(requestId)}`, undefined, { dataOnError: true }));
  }

  // ---- transport ----

  private async call<T>(
    method: string,
    path: string,
    body?: unknown,
    opt: { auth?: boolean; signal?: AbortSignal; timeoutMs?: number; dataOnError?: boolean } = {},
  ): Promise<T> {
    const headers: Record<string, string> = { Accept: "application/json" };
    if (body !== undefined) headers["Content-Type"] = "application/json";
    if (opt.auth !== false) {
      if (!this.token) throw new ApiError("unauthorized", "이 컴퓨터의 인증 정보가 없습니다", null);
      headers.Authorization = `Bearer ${this.token}`;
    }
    const ctrl = new AbortController();
    const onAbort = () => ctrl.abort();
    opt.signal?.addEventListener("abort", onAbort);
    let timedOut = false;
    const timer = setTimeout(() => {
      timedOut = true;
      ctrl.abort();
    }, opt.timeoutMs ?? this.timeoutMs);

    let res: Response;
    try {
      res = await this.fetchImpl(`${this.baseUrl}${path}`, {
        method,
        headers,
        body: body === undefined ? undefined : JSON.stringify(body),
        signal: ctrl.signal,
        credentials: "omit",
        cache: "no-store",
      });
    } catch (e) {
      if (opt.signal?.aborted) throw e;
      if (e instanceof ApiError) throw e; // transport-level refusal (e.g. pinning)
      if (timedOut) throw new ApiError("timeout", "컴퓨터 응답 시간이 초과됐습니다", null);
      throw new ApiError("network", "컴퓨터에 연결할 수 없습니다", null);
    } finally {
      clearTimeout(timer);
      opt.signal?.removeEventListener("abort", onAbort);
    }

    let env: Envelope<T> | null = null;
    try {
      env = JSON.parse(await res.text()) as Envelope<T>;
    } catch {
      throw new ApiError("bad_response", `알 수 없는 응답 형식 (HTTP ${res.status})`, res.status);
    }
    if (typeof env?.api_version === "number" && env.api_version !== API_VERSION)
      throw new ApiError("unsupported_version", `컴퓨터 API ${env.api_version} / 앱 ${API_VERSION}`, res.status);
    if (env?.data !== undefined && (res.ok || opt.dataOnError)) return env.data;
    if (env?.error) {
      const code = (ERROR_CODES as readonly string[]).includes(env.error.code) ? (env.error.code as ErrorCode) : "internal";
      throw new ApiError(code, env.error.message || `HTTP ${res.status}`, res.status, env.error.current);
    }
    throw new ApiError("bad_response", `빈 응답 (HTTP ${res.status})`, res.status);
  }
}

function route(req: RemoteRequest): { method: string; path: string; body: Record<string, unknown> } {
  const pid = enc(req.project_id);
  const b = req.body as Record<string, unknown>;
  switch (req.kind) {
    case "goal":
      return { method: "POST", path: `/v1/projects/${pid}/messages`, body: b };
    case "start_task": {
      const { parent_task_id, ...rest } = b;
      return { method: "POST", path: `/v1/projects/${pid}/tasks`, body: parent_task_id ? b : rest };
    }
    case "cancel":
      return { method: "POST", path: `/v1/tasks/${enc(String(b.task_id))}/cancel`, body: { expected_run_id: b.expected_run_id, reason: b.reason } };
    case "retry":
      return { method: "POST", path: `/v1/tasks/${enc(String(b.task_id))}/retry`, body: { expected_run_id: b.expected_run_id } };
    case "answer":
      return { method: "POST", path: `/v1/runs/${enc(String(b.run_id))}/answer`, body: { question_id: b.question_id, answer: b.answer } };
    case "approve":
      return { method: "POST", path: `/v1/tasks/${enc(String(b.task_id))}/approve`, body: {} };
    case "stop_manager":
      return { method: "POST", path: `/v1/projects/${pid}/manager/stop`, body: {} };
  }
}

const enc = encodeURIComponent;

/** User-facing explanation per error code (Korean UI). */
export function describeError(e: unknown): string {
  if (!(e instanceof ApiError)) return e instanceof Error ? e.message : String(e);
  const m: Partial<Record<ClientErrorCode, string>> = {
    network: "컴퓨터에 연결할 수 없습니다. 컴퓨터가 켜져 있고 ‘핸드폰 연결’이 켜져 있는지, 같은 네트워크(또는 사설 네트워크)인지 확인하세요.",
    timeout: "컴퓨터 응답이 없습니다. 요청이 처리됐는지 알 수 없으므로 상태를 다시 확인합니다.",
    unsupported_version: "컴퓨터의 AgentDock 원격 API 버전이 이 앱과 맞지 않습니다. 양쪽을 최신 버전으로 업데이트하세요.",
    unauthorized: "인증이 유효하지 않습니다. 컴퓨터에서 새 코드를 받아 다시 등록하세요.",
    device_revoked: "컴퓨터에서 이 기기의 연결 권한이 취소됐습니다. 다시 등록해야 합니다.",
    forbidden: "이 기기는 조회 전용입니다. 실행 권한은 컴퓨터에서 바꿔야 합니다.",
    pairing_invalid: "등록 코드가 잘못됐거나 만료됐습니다. 컴퓨터에서 새 코드를 만드세요.",
    pairing_expired: "이 QR의 등록 코드는 이미 만료됐습니다. 컴퓨터에서 새 코드를 만드세요.",
    pinning_unavailable: "이 실행 환경은 컴퓨터 인증서 지문을 확인할 수 없어 안전하게 연결할 수 없습니다.",
    certificate_mismatch: "컴퓨터 인증서가 등록 때의 지문과 다릅니다. 다른 기기이거나 컴퓨터의 인증서가 새로 만들어졌을 수 있어 연결하지 않았습니다. 컴퓨터에서 새 QR을 받아 다시 등록하세요.",
    not_found: "대상을 찾을 수 없습니다. 삭제됐거나 이 기기에 허용되지 않았습니다.",
    stale_state: "그사이 작업의 실행이 바뀌었습니다(컴퓨터 또는 다른 기기에서 조작). 최신 상태를 불러왔으니 다시 확인하세요.",
    already_handled: "이미 처리됐거나 종료된 요청입니다.",
    request_id_conflict: "같은 요청 번호로 다른 내용이 전송됐습니다. 새 요청으로 다시 작성하세요.",
    request_in_progress: "컴퓨터가 같은 요청을 처리하는 중입니다. 잠시 후 결과를 확인합니다.",
    rejected: e.message,
    rate_limited: "요청이 너무 많습니다. 잠시 후 다시 시도하세요.",
  };
  return m[e.code] ?? e.message;
}
