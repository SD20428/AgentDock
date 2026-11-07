// HTTP client for the AgentDock Remote API v1 (see contract.ts / docs/API_CONTRACT.md).
// The token is passed in memory only: it is never put in a URL, a log line or an error message.

import {
  API_PREFIX,
  API_VERSION,
  ERROR_CODES,
  type Board,
  type Capabilities,
  type DiffChunk,
  type ErrorCode,
  type EventPage,
  type LogPage,
  type PairRequest,
  type PairResponse,
  type ProjectsSnapshot,
  type RemoteRequest,
  type RequestStatus,
  type RunResultView,
  type ServerInfo,
} from "./contract";

export type FetchLike = (input: string, init?: RequestInit) => Promise<Response>;

/** Client-side failure kinds in addition to the server error codes. */
export type ClientErrorCode = ErrorCode | "network" | "timeout" | "bad_response";

export class ApiError extends Error {
  constructor(
    readonly code: ClientErrorCode,
    message: string,
    readonly status: number | null,
    readonly retryable: boolean,
  ) {
    super(message);
    this.name = "ApiError";
  }
  /** The request may or may not have reached the computer. */
  get outcomeUnknown(): boolean {
    return this.code === "network" || this.code === "timeout";
  }
}

export function normalizeBaseUrl(raw: string): string {
  const s = raw.trim().replace(/\/+$/, "");
  if (s.startsWith("mock://")) return s;
  const u = new URL(s);
  if (u.protocol !== "https:" && u.protocol !== "http:") throw new Error("https:// 주소만 사용할 수 있습니다");
  if (u.username || u.password) throw new Error("주소에 계정 정보를 넣을 수 없습니다");
  return `${u.protocol}//${u.host}${u.pathname.replace(/\/+$/, "")}`;
}

export interface ClientOptions {
  baseUrl: string;
  token?: string | null;
  fetch?: FetchLike;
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
    this.fetchImpl = opts.fetch ?? ((i, init) => fetch(i, init));
    this.timeoutMs = opts.timeoutMs ?? 15_000;
  }

  setToken(token: string | null) {
    this.token = token;
  }

  // ---- discovery / pairing ----

  info() {
    return this.call<ServerInfo>("GET", "/info", undefined, { auth: false });
  }
  pair(req: PairRequest) {
    return this.call<PairResponse>("POST", "/pair", req, { auth: false });
  }
  /** Revokes this device on the computer (server side). */
  unpair() {
    return this.call<{ revoked: true }>("DELETE", "/device");
  }

  // ---- read ----

  capabilities() {
    return this.call<Capabilities>("GET", "/capabilities");
  }
  projects() {
    return this.call<ProjectsSnapshot>("GET", "/projects");
  }
  board(projectId: string) {
    return this.call<Board>("GET", `/projects/${enc(projectId)}/board`);
  }
  events(cursor: string, waitSecs: number, signal?: AbortSignal) {
    return this.call<EventPage>("GET", `/events?cursor=${enc(cursor)}&wait=${waitSecs}`, undefined, {
      signal,
      timeoutMs: (waitSecs + 10) * 1000,
    });
  }
  log(runId: string, q: { after?: number; before?: number; limit: number }) {
    const p = new URLSearchParams({ limit: String(q.limit) });
    if (q.after !== undefined) p.set("after", String(q.after));
    if (q.before !== undefined) p.set("before", String(q.before));
    return this.call<LogPage>("GET", `/runs/${enc(runId)}/log?${p}`);
  }
  result(runId: string) {
    return this.call<RunResultView>("GET", `/runs/${enc(runId)}/result`);
  }
  diff(runId: string, path: string, offset = 0) {
    const p = new URLSearchParams({ path, offset: String(offset) });
    return this.call<DiffChunk>("GET", `/runs/${enc(runId)}/diff?${p}`);
  }

  // ---- write (idempotent by request_id) ----

  submit(req: RemoteRequest) {
    return this.call<RequestStatus>("POST", "/requests", req);
  }
  requestStatus(requestId: string) {
    return this.call<RequestStatus>("GET", `/requests/${enc(requestId)}`);
  }

  // ---- transport ----

  private async call<T>(
    method: string,
    path: string,
    body?: unknown,
    opt: { auth?: boolean; signal?: AbortSignal; timeoutMs?: number } = {},
  ): Promise<T> {
    const headers: Record<string, string> = {
      Accept: "application/json",
      "AgentDock-Api-Version": API_VERSION,
    };
    if (body !== undefined) headers["Content-Type"] = "application/json";
    if (opt.auth !== false) {
      if (!this.token) throw new ApiError("unauthorized", "이 컴퓨터의 인증 정보가 없습니다", null, false);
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
      res = await this.fetchImpl(`${this.baseUrl}${API_PREFIX}${path}`, {
        method,
        headers,
        body: body === undefined ? undefined : JSON.stringify(body),
        signal: ctrl.signal,
        credentials: "omit",
        cache: "no-store",
      });
    } catch (e) {
      if (opt.signal?.aborted) throw e;
      if (timedOut) throw new ApiError("timeout", "컴퓨터 응답 시간이 초과됐습니다", null, true);
      throw new ApiError("network", "컴퓨터에 연결할 수 없습니다", null, true);
    } finally {
      clearTimeout(timer);
      opt.signal?.removeEventListener("abort", onAbort);
    }

    let data: unknown = null;
    const text = await res.text().catch(() => "");
    if (text) {
      try {
        data = JSON.parse(text);
      } catch {
        throw new ApiError("bad_response", `알 수 없는 응답 형식 (HTTP ${res.status})`, res.status, false);
      }
    }
    if (!res.ok) throw toApiError(res.status, data);
    if (data === null) throw new ApiError("bad_response", "빈 응답", res.status, false);
    return data as T;
  }
}

function toApiError(status: number, data: unknown): ApiError {
  const e = (data as { error?: { code?: string; message?: string; retryable?: boolean } } | null)?.error;
  const code = e?.code && (ERROR_CODES as readonly string[]).includes(e.code) ? (e.code as ErrorCode) : fallbackCode(status);
  return new ApiError(code, e?.message || `HTTP ${status}`, status, e?.retryable ?? status >= 500);
}

function fallbackCode(status: number): ErrorCode {
  if (status === 401) return "unauthorized";
  if (status === 403) return "forbidden_project";
  if (status === 404) return "not_found";
  if (status === 409) return "stale_version";
  if (status === 413) return "payload_too_large";
  if (status === 429) return "rate_limited";
  return "internal";
}

const enc = encodeURIComponent;

/** User-facing explanation per error code (Korean UI). */
export function describeError(e: unknown): string {
  if (!(e instanceof ApiError)) return e instanceof Error ? e.message : String(e);
  const m: Partial<Record<ClientErrorCode, string>> = {
    network: "컴퓨터에 연결할 수 없습니다. 같은 네트워크인지, 컴퓨터가 켜져 있고 원격 연결이 켜져 있는지 확인하세요.",
    timeout: "컴퓨터 응답이 없습니다. 요청이 처리됐는지 알 수 없으므로 상태를 다시 확인합니다.",
    unsupported_version: "컴퓨터의 AgentDock 원격 API 버전이 이 앱과 맞지 않습니다. 양쪽을 최신 버전으로 업데이트하세요.",
    unauthorized: "인증이 만료됐거나 유효하지 않습니다. 컴퓨터에서 새 코드를 받아 다시 등록하세요.",
    device_revoked: "컴퓨터에서 이 기기의 등록이 취소됐습니다. 다시 등록해야 합니다.",
    forbidden_project: "이 기기는 해당 프로젝트에 접근할 권한이 없습니다.",
    forbidden_scope: "이 기기는 조회 전용입니다. 실행 권한은 컴퓨터에서 부여해야 합니다.",
    pairing_code_invalid: "등록 코드가 올바르지 않습니다. 컴퓨터에 표시된 코드를 다시 확인하세요.",
    pairing_code_expired: "등록 코드가 만료됐습니다. 컴퓨터에서 새 코드를 만드세요.",
    pairing_closed: "컴퓨터에서 기기 등록이 열려 있지 않습니다. 설정 → 원격 연결에서 등록을 시작하세요.",
    remote_disabled: "컴퓨터에서 원격 연결이 꺼져 있습니다.",
    stale_version: "다른 곳(컴퓨터 또는 다른 기기)에서 먼저 처리했습니다. 최신 상태를 불러왔으니 다시 확인하세요.",
    already_handled: "이미 처리됐거나 만료된 요청입니다.",
    request_id_conflict: "같은 요청 번호로 다른 내용이 전송됐습니다. 새 요청으로 다시 작성하세요.",
    not_supported: "이 작업 또는 실행은 해당 동작을 지원하지 않습니다.",
    rate_limited: "요청이 너무 많습니다. 잠시 후 다시 시도하세요.",
  };
  return m[e.code] ?? e.message;
}
