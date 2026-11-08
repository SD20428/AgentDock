// App store: registered computers, connection lifecycle, synced data and outgoing requests.
// Framework-free (React reads it through useSyncExternalStore) so the rules are unit-testable.

import { ApiError, RemoteClient, describeError, type FetchLike } from "../api/client";
import type { Capabilities, RemoteRequest, RequestKind, RequestStatus } from "../api/contract";
import { MOCK_BASE_URL, MockComputer, stableStringify } from "../api/mock";
import type { PairingTarget } from "../api/pairing";
import { transportFor } from "../api/transport";
import type { SecretStore } from "../auth/vault";
import { applyBoard, applyStatus, emptyData, type ComputerData } from "./data";
import type { KeyValue } from "./storage";

export interface ComputerRecord {
  id: string; // host_id reported by the computer
  name: string;
  /** Addresses from the QR, tried in order; `baseUrl` is the one that answered last. */
  baseUrls: string[];
  baseUrl: string;
  fingerprint: string | null;
  deviceId: string;
  permission: "read" | "operate";
  projectScope: "all" | "selected";
  pairedAt: string;
  lastConnectedAt: string | null;
  mock: boolean;
}

export type ConnStatus =
  | "idle"
  | "connecting"
  | "online"
  | "offline" // computer unreachable (asleep, off, other network)
  | "auth_failed" // token invalid
  | "revoked" // computer revoked this device
  | "unsupported" // API version mismatch
  | "insecure"; // this runtime cannot pin the certificate

/** The computer said it is going away (feed `offline` notice), as opposed to silence. */
class ComputerWentOffline extends Error {}

const OFFLINE_REASON: Record<string, string> = {
  shutdown: "컴퓨터의 AgentDock이 종료됐습니다. 컴퓨터에서 다시 실행되면 자동으로 연결합니다.",
  remote_off: "컴퓨터에서 ‘핸드폰 연결’이 꺼졌습니다. 다시 켜지면 자동으로 연결합니다.",
  restart: "컴퓨터의 원격 연결 주소·포트가 바뀌어 재시작됐습니다. 다시 연결합니다.",
};

export interface Connection {
  status: ConnStatus;
  message: string;
  since: string;
}

/** A state-changing request as tracked on the phone. `phase` is about delivery, `status` is the computer's answer. */
export interface PendingRequest {
  request: RemoteRequest;
  createdAt: string;
  phase: "sending" | "sent" | "unknown" | "not_received" | "error";
  status: RequestStatus | null;
  error: { code: string; message: string } | null;
  checkedAt: string | null;
}

export type DisplayState = "전송 중" | "미전송" | "접수됨" | "실행 중" | "완료" | "실패" | "거부됨" | "처리 확인 필요";

/**
 * The computer's "completed" only means the request was received and processed. Whether work
 * actually runs / succeeded is read from the task or run it created.
 */
export function displayState(p: PendingRequest, data?: ComputerData): DisplayState {
  if (p.phase === "sending") return "전송 중";
  if (p.phase === "unknown") return "처리 확인 필요";
  if (p.phase === "not_received") return "미전송";
  if (p.phase === "error") return "거부됨";
  const s = p.status;
  if (!s) return "처리 확인 필요";
  if (s.state === "rejected") return "거부됨";
  if (s.state === "unknown") return "처리 확인 필요";
  if (s.state === "accepted") return "접수됨";
  const kind = p.request.kind;
  if (kind === "start_task" || kind === "retry") {
    const taskId = s.taskId ?? (p.request.body as { task_id?: string }).task_id;
    const t = taskId ? data?.boards[p.request.project_id]?.tasks[taskId] : undefined;
    if (!t) return "접수됨";
    if (t.status === "completed") return "완료";
    if (t.status === "failed" || t.status === "cancelled") return "실패";
    if (t.status === "running" || t.status === "needs_input") return "실행 중";
    return "접수됨";
  }
  if (kind === "goal") {
    const b = data?.boards[p.request.project_id];
    const d = b?.inbox.find((x) => x.id === s.deliveryId);
    const run = d?.consumedBy ? b?.runs[d.consumedBy] : undefined;
    if (!run) return "접수됨";
    if (run.status === "completed") return "완료";
    if (run.status === "failed" || run.status === "cancelled") return "실패";
    return "실행 중";
  }
  return "완료"; // cancel / answer / approve / stop_manager: processing the request is the effect
}

export interface AppState {
  computers: ComputerRecord[];
  selectedId: string | null;
  conn: Connection;
  caps: Capabilities | null;
  data: ComputerData;
  pending: PendingRequest[];
  /** Cached data shown while not online. */
  fromCache: boolean;
  notices: { id: number; text: string; kind: "info" | "error" }[];
}

export interface StoreDeps {
  kv: KeyValue;
  secrets: SecretStore;
  /** Returns the fetch to reach a computer (pinned to its certificate). Default: transport.ts. */
  transport?: (fingerprint: string | null, baseUrl: string) => FetchLike;
  now?: () => Date;
  newId?: () => string;
  /** Long-poll wait in seconds (computer max 25). */
  waitSecs?: number;
  /** Back-off schedule between reconnect attempts (ms). */
  backoff?: number[];
  sleep?: (ms: number, signal: AbortSignal) => Promise<void>;
  platform?: string;
}

const K_COMPUTERS = "computers";
const K_SELECTED = "selected";
const kData = (id: string) => `data:${id}`;
const kPending = (id: string) => `pending:${id}`;
const kDraft = (id: string, project: string) => `draft:${id}:${project}`;
const PENDING_KEEP_MS = 24 * 3600_000;
const MAX_CACHED_BOARDS = 8;

export interface Draft {
  goal: string;
  acceptance: string;
  constraints: string;
  savedAt: string;
}

/** crypto.randomUUID exists only in secure contexts; getRandomValues works everywhere. */
export function uuid(): string {
  if (typeof crypto.randomUUID === "function") return crypto.randomUUID();
  const b = crypto.getRandomValues(new Uint8Array(16));
  b[6] = (b[6] & 0x0f) | 0x40;
  b[8] = (b[8] & 0x3f) | 0x80;
  const h = [...b].map((x) => x.toString(16).padStart(2, "0")).join("");
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
}

let sharedMock: MockComputer | null = null;
export function mockComputer(): MockComputer {
  return (sharedMock ??= new MockComputer());
}

function defaultTransport(fp: string | null, baseUrl: string): FetchLike {
  return baseUrl.startsWith("mock://") ? mockComputer().fetch : transportFor(fp);
}

export class AppStore {
  private state: AppState;
  private listeners = new Set<() => void>();
  private client: RemoteClient | null = null;
  private loop: AbortController | null = null;
  private noticeId = 0;
  private readonly d: Required<StoreDeps>;

  constructor(deps: StoreDeps) {
    this.d = {
      transport: defaultTransport,
      now: () => new Date(),
      newId: uuid,
      waitSecs: 25,
      backoff: [1000, 3000, 10_000, 30_000],
      sleep: (ms, signal) =>
        new Promise((res) => {
          const t = setTimeout(res, ms);
          signal.addEventListener("abort", () => {
            clearTimeout(t);
            res();
          });
        }),
      platform: "web",
      ...deps,
    };
    const computers = this.d.kv.get<ComputerRecord[]>(K_COMPUTERS) ?? [];
    const selectedId = this.d.kv.get<string>(K_SELECTED);
    const sel = computers.find((c) => c.id === selectedId) ? selectedId : null;
    this.state = {
      computers,
      selectedId: sel,
      conn: { status: "idle", message: "", since: this.iso() },
      caps: null,
      data: sel ? this.loadData(sel) : emptyData(),
      pending: sel ? this.loadPending(sel) : [],
      fromCache: true,
      notices: [],
    };
  }

  // ---------- subscription ----------

  getState = () => this.state;
  subscribe = (l: () => void) => {
    this.listeners.add(l);
    return () => this.listeners.delete(l);
  };
  private set(patch: Partial<AppState>) {
    this.state = { ...this.state, ...patch };
    if (patch.data && this.state.selectedId) this.d.kv.set(kData(this.state.selectedId), trimCache(this.state.data));
    if (patch.pending && this.state.selectedId) this.d.kv.set(kPending(this.state.selectedId), this.state.pending);
    for (const l of this.listeners) l();
  }
  notify(text: string, kind: "info" | "error" = "info") {
    const id = ++this.noticeId;
    this.set({ notices: [...this.state.notices, { id, text, kind }].slice(-3) });
    return id;
  }
  dismissNotice(id: number) {
    this.set({ notices: this.state.notices.filter((n) => n.id !== id) });
  }

  get selected(): ComputerRecord | null {
    return this.state.computers.find((c) => c.id === this.state.selectedId) ?? null;
  }
  /** State-changing requests only while the computer is confirmed online and the device may operate. */
  get canControl(): boolean {
    return this.state.conn.status === "online" && this.state.caps?.device.permission === "operate";
  }

  private iso() {
    return this.d.now().toISOString();
  }

  // ---------- M-01: pairing / computers ----------

  /** Tries each address of the target; the first that answers /v1/hello gets the pairing request. */
  async pair(target: PairingTarget, deviceName: string): Promise<ComputerRecord> {
    if (target.expiresAt && Date.parse(target.expiresAt) < this.d.now().getTime())
      throw new ApiError("pairing_expired", "등록 코드 만료", null);
    let lastErr: unknown = new ApiError("network", "주소 없음", null);
    for (const url of target.baseUrls) {
      const client = new RemoteClient({ baseUrl: url, fetch: this.d.transport(target.fingerprint, url) });
      try {
        const hello = await client.hello();
        if (!hello.api_versions.includes(1)) throw new ApiError("unsupported_version", `컴퓨터 API ${hello.api_versions.join(", ")}`, null);
      } catch (e) {
        lastErr = e;
        if (e instanceof ApiError && !e.outcomeUnknown && e.code !== "certificate_mismatch") throw e; // reachable but refused → don't try other hosts
        continue;
      }
      const res = await client.pair(target.code, deviceName, this.d.platform);
      await this.d.secrets.set(res.computer.host_id, res.token);
      const rec: ComputerRecord = {
        id: res.computer.host_id,
        name: res.computer.name,
        baseUrls: [url, ...target.baseUrls.filter((u) => u !== url)],
        baseUrl: url,
        fingerprint: target.fingerprint,
        deviceId: res.device_id,
        permission: res.permission,
        projectScope: res.project_scope,
        pairedAt: this.iso(),
        lastConnectedAt: null,
        mock: url.startsWith("mock://"),
      };
      // Re-registering the same computer replaces its old local state.
      this.d.kv.delete(kData(rec.id));
      this.d.kv.delete(kPending(rec.id));
      const computers = [...this.state.computers.filter((c) => c.id !== rec.id), rec];
      this.d.kv.set(K_COMPUTERS, computers);
      this.set({ computers });
      await this.select(rec.id);
      return rec;
    }
    throw lastErr;
  }

  /** Registers against the built-in mock computer (UI demo; clearly labelled). */
  pairMock() {
    return this.pair({ baseUrls: [MOCK_BASE_URL], code: mockComputer().pairingCode, fingerprint: null, expiresAt: null }, "데모 기기");
  }

  /** First version: exactly one computer is selected and operated at a time. */
  async select(id: string | null) {
    this.stop();
    this.d.kv.set(K_SELECTED, id);
    this.set({
      selectedId: id,
      caps: null,
      data: id ? this.loadData(id) : emptyData(),
      pending: id ? this.loadPending(id) : [],
      fromCache: true,
      conn: { status: "idle", message: "", since: this.iso() },
    });
    if (id) await this.connect();
  }

  /**
   * Removes the computer from this phone: local token, cache, pending requests and drafts.
   * API v1 has no endpoint for a device to revoke itself, so the registration stays on the
   * computer until it is revoked there (설정 → 핸드폰 연결). The UI says so.
   */
  async forget(id: string) {
    if (this.state.selectedId === id) await this.select(null);
    await this.d.secrets.delete(id);
    this.d.kv.delete(kData(id));
    this.d.kv.delete(kPending(id));
    for (const k of this.d.kv.keys(`draft:${id}:`)) this.d.kv.delete(k);
    const computers = this.state.computers.filter((c) => c.id !== id);
    this.d.kv.set(K_COMPUTERS, computers);
    this.set({ computers });
  }

  // ---------- M-07: connection lifecycle ----------

  /** Validates credentials, loads fresh snapshots, then follows the change feed. Also used on resume. */
  async connect(): Promise<void> {
    const rec = this.selected;
    if (!rec) return;
    this.stop();
    const loop = new AbortController();
    this.loop = loop;
    this.setConn("connecting", "컴퓨터에 연결하는 중");
    const token = await this.d.secrets.get(rec.id);
    if (loop.signal.aborted) return;
    if (!token) {
      this.setConn("auth_failed", "이 기기에 저장된 인증 정보가 없습니다. 다시 등록하세요.");
      return;
    }
    void this.run(loop.signal, rec, token);
  }

  /** Stops network activity (app hidden / computer switched). A background connection is never assumed. */
  stop() {
    this.loop?.abort();
    this.loop = null;
  }

  private setConn(status: ConnStatus, message: string) {
    if (this.state.conn.status === status && this.state.conn.message === message) return;
    this.set({ conn: { status, message, since: this.iso() }, ...(status === "online" ? {} : { fromCache: true }) });
  }

  private async run(signal: AbortSignal, rec: ComputerRecord, token: string) {
    let attempt = 0;
    while (!signal.aborted) {
      try {
        await this.handshake(rec, token, signal);
        if (signal.aborted) return;
        attempt = 0;
        await this.follow(signal);
      } catch (e) {
        if (signal.aborted) return;
        if (this.handleFatal(e)) return;
        this.setConn("offline", e instanceof ComputerWentOffline ? e.message : describeError(e));
        const wait = this.d.backoff[Math.min(attempt++, this.d.backoff.length - 1)];
        await this.d.sleep(wait, signal);
      }
    }
  }

  /** Finds a reachable address (the last good one first), then loads status and boards. */
  private async handshake(rec: ComputerRecord, token: string, signal: AbortSignal) {
    let lastErr: unknown = null;
    for (const url of [rec.baseUrl, ...rec.baseUrls.filter((u) => u !== rec.baseUrl)]) {
      if (signal.aborted) return;
      const c = new RemoteClient({ baseUrl: url, token, fetch: this.d.transport(rec.fingerprint, url) });
      try {
        const snap = await c.status(this.iso());
        if (signal.aborted) return;
        this.client = c;
        if (url !== rec.baseUrl) this.updateRecord({ baseUrl: url });
        this.updateRecord({ lastConnectedAt: this.iso(), permission: snap.capabilities.device.permission, projectScope: snap.capabilities.device.projectScope, name: snap.capabilities.computer.name });
        this.set({ caps: snap.capabilities, data: applyStatus(this.state.data, snap, this.iso()) });
        await this.refreshBoards(null);
        if (signal.aborted) return;
        this.set({ fromCache: false });
        this.setConn("online", "");
        await this.checkPending();
        return;
      } catch (e) {
        lastErr = e;
        if (!(e instanceof ApiError) || !e.outcomeUnknown) throw e;
      }
    }
    throw lastErr;
  }

  private async follow(signal: AbortSignal) {
    const c = this.client!;
    while (!signal.aborted) {
      const started = Date.now();
      const page = await c.events(this.state.data.cursor ?? "", this.d.waitSecs, signal);
      if (signal.aborted) return;
      if (page.offline) {
        this.set({ data: { ...this.state.data, cursor: page.cursor } });
        throw new ComputerWentOffline(OFFLINE_REASON[page.offline] ?? `컴퓨터가 연결을 종료했습니다 (${page.offline}).`);
      }
      if (page.resync) {
        // Supervisor restart / outside retention: take everything fresh.
        await this.reloadAll(page.cursor);
      } else if (page.changedProjects.length) {
        // Snapshot first, then advance the cursor: a failure here re-reads the same changes.
        const snap = await c.status(this.iso());
        this.set({ caps: snap.capabilities, data: applyStatus(this.state.data, { ...snap, cursor: this.state.data.cursor ?? snap.cursor }, this.iso()) });
        await this.refreshBoards(page.changedProjects.includes(null) ? null : (page.changedProjects as string[]));
        this.set({ data: { ...this.state.data, cursor: page.cursor } });
      } else if (page.cursor && page.cursor !== this.state.data.cursor) {
        this.set({ data: { ...this.state.data, cursor: page.cursor } });
      }
      if (this.state.conn.status !== "online") this.setConn("online", "");
      // Guard against an empty answer that came back immediately: don't spin.
      if (!page.resync && page.changedProjects.length === 0 && Date.now() - started < 1000) await this.d.sleep(2000, signal);
    }
  }

  private async reloadAll(cursor: string) {
    const c = this.client;
    if (!c) return;
    const snap = await c.status(this.iso());
    this.set({ caps: snap.capabilities, data: applyStatus(this.state.data, { ...snap, cursor }, this.iso()) });
    await this.refreshBoards(null);
  }

  /** Reloads boards that are open/cached or have attention; `only` limits it to changed projects. */
  private async refreshBoards(only: string[] | null) {
    const c = this.client;
    if (!c) return;
    const d = this.state.data;
    const wanted = Object.values(d.projects)
      .filter((p) => d.boards[p.id] || p.counts.attention > 0)
      .map((p) => p.id)
      .filter((id) => !only || only.includes(id));
    for (const pid of wanted) {
      const b = await c.project(pid, this.state.caps?.device.permission === "operate", this.iso());
      this.set({ data: applyBoard(this.state.data, b, this.iso()) });
    }
  }

  /** Returns true when retrying makes no sense (re-registration / update / other platform needed). */
  private handleFatal(e: unknown): boolean {
    if (!(e instanceof ApiError)) return false;
    const map: Partial<Record<string, ConnStatus>> = {
      unauthorized: "auth_failed",
      device_revoked: "revoked",
      unsupported_version: "unsupported",
      pinning_unavailable: "insecure",
      certificate_mismatch: "insecure",
    };
    const st = map[e.code];
    if (!st) return false;
    this.setConn(st, describeError(e));
    this.stop();
    return true;
  }

  private updateRecord(patch: Partial<ComputerRecord>) {
    const id = this.state.selectedId;
    const computers = this.state.computers.map((c) => (c.id === id ? { ...c, ...patch } : c));
    this.d.kv.set(K_COMPUTERS, computers);
    this.set({ computers });
  }

  // ---------- reads ----------

  async loadBoard(projectId: string) {
    if (!this.client || this.state.conn.status !== "online") return;
    try {
      const b = await this.client.project(projectId, this.state.caps?.device.permission === "operate", this.iso());
      this.set({ data: applyBoard(this.state.data, b, this.iso()) });
    } catch (e) {
      this.reportError(e);
    }
  }
  api(): RemoteClient | null {
    return this.state.conn.status === "online" ? this.client : null;
  }

  private reportError(e: unknown) {
    if (this.handleFatal(e)) return;
    if (e instanceof ApiError && e.outcomeUnknown) {
      this.setConn("offline", describeError(e));
      void this.connect();
    }
    this.notify(describeError(e), "error");
  }

  // ---------- M-04 / M-05: requests ----------

  newRequestId() {
    return this.d.newId();
  }

  /**
   * Sends a state-changing request. The same `request_id` is reused for re-sends, so a double tap,
   * a network retry or an app restart can never create a second job. Not allowed while offline.
   */
  async submit<K extends RequestKind>(req: RemoteRequest<K>): Promise<PendingRequest> {
    const existing = this.pendingOf(req.request_id);
    if (existing && stableStringify(existing.request) !== stableStringify(req))
      throw new ApiError("request_id_conflict", "같은 요청 번호에 다른 내용", null);
    if (existing && (existing.phase === "sending" || existing.phase === "sent")) return existing; // double tap
    if (!this.client || !this.canControl)
      throw new ApiError("forbidden", this.state.conn.status === "online" ? "조회 전용 기기입니다" : "오프라인 상태에서는 요청을 보낼 수 없습니다", null);

    this.putPending({ request: req, createdAt: existing?.createdAt ?? this.iso(), phase: "sending", status: existing?.status ?? null, error: null, checkedAt: null });
    try {
      const status = await this.client.submit(req);
      const p = this.putPending({ ...this.pendingOf(req.request_id)!, phase: status.state === "accepted" ? "unknown" : "sent", status, error: null });
      // Refresh what the request touched (also after a stale / already-handled rejection).
      if (status.state !== "rejected" || status.errorCode === "stale_state" || status.errorCode === "already_handled") await this.loadBoard(req.project_id);
      return p;
    } catch (e) {
      if (e instanceof ApiError && (e.outcomeUnknown || e.code === "request_in_progress")) {
        const p = this.putPending({ ...this.pendingOf(req.request_id)!, phase: "unknown" });
        if (e.outcomeUnknown) {
          this.setConn("offline", describeError(e));
          void this.connect(); // reconnect → checkPending() resolves the unknown outcome
        }
        return p;
      }
      const err = e instanceof ApiError ? { code: e.code, message: describeError(e) } : { code: "internal", message: String(e) };
      const p = this.putPending({ ...this.pendingOf(req.request_id)!, phase: "error", error: err });
      this.handleFatal(e);
      return p;
    }
  }

  /** After a lost response or app restart: ask the computer what happened to each unresolved request. */
  async checkPending() {
    const c = this.client;
    if (!c) return;
    for (const p of this.state.pending) {
      if (p.phase !== "unknown" && p.phase !== "sending") continue;
      try {
        const status = await c.requestStatus(p.request.request_id);
        this.putPending({ ...p, phase: status.state === "accepted" ? "unknown" : "sent", status, checkedAt: this.iso() });
      } catch (e) {
        if (e instanceof ApiError && e.code === "not_found") {
          // The computer never received it. Do NOT auto-resend: the user decides (same request id).
          this.putPending({ ...p, phase: "not_received", checkedAt: this.iso() });
        } else if (e instanceof ApiError && e.outcomeUnknown) {
          return;
        }
      }
    }
  }

  /** User-confirmed re-send of a request that was not received — same id, same body. */
  resend(requestId: string) {
    const p = this.pendingOf(requestId);
    if (!p) return Promise.reject(new Error("요청을 찾을 수 없습니다"));
    return this.submit({ ...p.request });
  }

  dismissPending(requestId: string) {
    this.set({ pending: this.state.pending.filter((p) => p.request.request_id !== requestId) });
  }

  pendingOf(requestId: string) {
    return this.state.pending.find((p) => p.request.request_id === requestId) ?? null;
  }

  private putPending(p: PendingRequest): PendingRequest {
    const rest = this.state.pending.filter((x) => x.request.request_id !== p.request.request_id);
    this.set({ pending: [...rest, p] });
    return p;
  }

  // ---------- drafts (kept offline, never auto-submitted) ----------

  getDraft(projectId: string): Draft | null {
    const id = this.state.selectedId;
    return id ? this.d.kv.get<Draft>(kDraft(id, projectId)) : null;
  }
  saveDraft(projectId: string, draft: Omit<Draft, "savedAt">) {
    const id = this.state.selectedId;
    if (!id) return;
    if (!draft.goal && !draft.acceptance && !draft.constraints) this.d.kv.delete(kDraft(id, projectId));
    else this.d.kv.set(kDraft(id, projectId), { ...draft, savedAt: this.iso() });
  }

  // ---------- persistence ----------

  private loadData(id: string): ComputerData {
    return { ...emptyData(), ...(this.d.kv.get<ComputerData>(kData(id)) ?? {}) };
  }
  private loadPending(id: string): PendingRequest[] {
    const cutoff = this.d.now().getTime() - PENDING_KEEP_MS;
    return (this.d.kv.get<PendingRequest[]>(kPending(id)) ?? [])
      .filter((p) => Date.parse(p.createdAt) > cutoff)
      // After an app restart an in-flight request has an unknown outcome until checked.
      .map((p) => (p.phase === "sending" ? { ...p, phase: "unknown" } : p));
  }
}

/** Cache cap: keep the most recently received boards only. */
function trimCache(d: ComputerData): ComputerData {
  const ids = Object.keys(d.boards);
  if (ids.length <= MAX_CACHED_BOARDS) return d;
  const keep = ids.sort((a, b) => d.boards[b].receivedAt.localeCompare(d.boards[a].receivedAt)).slice(0, MAX_CACHED_BOARDS);
  return { ...d, boards: Object.fromEntries(keep.map((k) => [k, d.boards[k]])) };
}
