// App store: registered computers, connection lifecycle, synced data and outgoing requests.
// Framework-free (React reads it through useSyncExternalStore) so the rules are unit-testable.

import { ApiError, RemoteClient, describeError, type FetchLike } from "../api/client";
import { API_VERSION, type Capabilities, type RemoteRequest, type RequestKind, type RequestStatus, type Scope } from "../api/contract";
import { MOCK_BASE_URL, MockComputer, stableHash } from "../api/mock";
import type { PairingTarget } from "../api/pairing";
import type { SecretStore } from "../auth/vault";
import { applyBoard, applyEvents, applyProjects, emptyData, type ComputerData } from "./data";
import type { KeyValue } from "./storage";

export interface ComputerRecord {
  id: string; // computer_id reported by the computer
  name: string;
  baseUrl: string;
  deviceId: string;
  scopes: Scope[];
  projects: "all" | string[];
  pairedAt: string;
  lastConnectedAt: string | null;
  mock: boolean;
}

export type ConnStatus =
  | "idle"
  | "connecting"
  | "online"
  | "offline" // computer unreachable (asleep, off, other network)
  | "auth_failed" // token invalid / expired
  | "revoked" // computer revoked this device
  | "unsupported" // API version mismatch
  | "remote_disabled";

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

export type DisplayState = "접수됨" | "실행 중" | "완료" | "실패" | "거부됨" | "처리 확인 필요" | "전송 중" | "미전송";

export function displayState(p: PendingRequest): DisplayState {
  if (p.phase === "sending") return "전송 중";
  if (p.phase === "unknown") return "처리 확인 필요";
  if (p.phase === "not_received") return "미전송";
  if (p.phase === "error") return "거부됨";
  switch (p.status?.state) {
    case "accepted":
      return "접수됨";
    case "running":
      return "실행 중";
    case "completed":
      return "완료";
    case "failed":
      return "실패";
    case "rejected":
      return "거부됨";
    default:
      return "처리 확인 필요";
  }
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
  fetch?: FetchLike;
  now?: () => Date;
  newId?: () => string;
  /** Long-poll wait; tests use 0. */
  waitSecs?: number;
  /** Back-off schedule between reconnect attempts (ms). */
  backoff?: number[];
  sleep?: (ms: number, signal: AbortSignal) => Promise<void>;
}

const K_COMPUTERS = "computers";
const K_SELECTED = "selected";
const kData = (id: string) => `data:${id}`;
const kPending = (id: string) => `pending:${id}`;
const kDraft = (id: string, project: string) => `draft:${id}:${project}`;
const PENDING_KEEP_MS = 24 * 3600_000;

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

export class AppStore {
  private state: AppState;
  private listeners = new Set<() => void>();
  private client: RemoteClient | null = null;
  private loop: AbortController | null = null;
  private noticeId = 0;
  private readonly d: Required<Omit<StoreDeps, "fetch">> & { fetch?: FetchLike };

  constructor(deps: StoreDeps) {
    this.d = {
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
    if (patch.data && this.state.selectedId) this.d.kv.set(kData(this.state.selectedId), this.state.data);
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
  /** State-changing requests are only allowed while the computer is confirmed online. */
  get canControl(): boolean {
    return this.state.conn.status === "online" && !!this.state.caps?.device.scopes.includes("control");
  }

  private iso() {
    return this.d.now().toISOString();
  }
  private fetchFor(baseUrl: string): FetchLike | undefined {
    return baseUrl.startsWith("mock://") ? mockComputer().fetch : this.d.fetch;
  }

  // ---------- M-01: pairing / computers ----------

  async pair(target: PairingTarget, deviceName: string): Promise<ComputerRecord> {
    const client = new RemoteClient({ baseUrl: target.baseUrl, fetch: this.fetchFor(target.baseUrl) });
    const info = await client.info();
    if (!info.api_versions.includes(API_VERSION))
      throw new ApiError("unsupported_version", `컴퓨터 API 버전 ${info.api_versions.join(", ")} / 앱 ${API_VERSION}`, null, false);
    const res = await client.pair({ code: target.code, device_name: deviceName, api_version: API_VERSION });
    await this.d.secrets.set(res.computer_id, res.token);
    const rec: ComputerRecord = {
      id: res.computer_id,
      name: res.computer_name,
      baseUrl: client.baseUrl,
      deviceId: res.device_id,
      scopes: res.scopes,
      projects: res.projects,
      pairedAt: this.iso(),
      lastConnectedAt: null,
      mock: client.baseUrl.startsWith("mock://"),
    };
    const computers = [...this.state.computers.filter((c) => c.id !== rec.id), rec];
    this.d.kv.set(K_COMPUTERS, computers);
    this.set({ computers });
    await this.select(rec.id);
    return rec;
  }

  /** Registers against the built-in mock computer (UI demo; clearly labelled). */
  pairMock() {
    return this.pair({ baseUrl: MOCK_BASE_URL, code: mockComputer().pairingCode, computerName: null }, "데모 기기");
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
   * With `revokeOnComputer` it first asks the computer to revoke this device; if the computer is
   * unreachable the registration stays on the computer and must be revoked there.
   */
  async disconnect(id: string, revokeOnComputer: boolean): Promise<{ revokedOnComputer: boolean }> {
    const rec = this.state.computers.find((c) => c.id === id);
    let revoked = false;
    if (rec && revokeOnComputer) {
      const token = await this.d.secrets.get(id);
      if (token) {
        try {
          await new RemoteClient({ baseUrl: rec.baseUrl, token, fetch: this.fetchFor(rec.baseUrl) }).unpair();
          revoked = true;
        } catch (e) {
          revoked = e instanceof ApiError && (e.code === "device_revoked" || e.code === "unauthorized");
        }
      }
    }
    if (this.state.selectedId === id) await this.select(null);
    await this.d.secrets.delete(id);
    this.d.kv.delete(kData(id));
    this.d.kv.delete(kPending(id));
    for (const k of this.d.kv.keys(`draft:${id}:`)) this.d.kv.delete(k);
    const computers = this.state.computers.filter((c) => c.id !== id);
    this.d.kv.set(K_COMPUTERS, computers);
    this.set({ computers });
    return { revokedOnComputer: revoked };
  }

  // ---------- M-07: connection lifecycle ----------

  /** Validates credentials, loads a fresh snapshot, then follows events. Also used on resume. */
  async connect(): Promise<void> {
    const rec = this.selected;
    if (!rec) return;
    this.stop();
    const loop = new AbortController();
    this.loop = loop;
    this.setConn("connecting", "컴퓨터에 연결하는 중");
    const token = await this.d.secrets.get(rec.id);
    if (!token) {
      this.setConn("auth_failed", "이 기기에 저장된 인증 정보가 없습니다. 다시 등록하세요.");
      return;
    }
    this.client = new RemoteClient({ baseUrl: rec.baseUrl, token, fetch: this.fetchFor(rec.baseUrl) });
    void this.run(loop.signal);
  }

  /** Stops network activity (app hidden / computer switched). Never assumed to keep running in background. */
  stop() {
    this.loop?.abort();
    this.loop = null;
  }

  private setConn(status: ConnStatus, message: string) {
    if (this.state.conn.status === status && this.state.conn.message === message) return;
    this.set({ conn: { status, message, since: this.iso() }, ...(status === "online" ? {} : { fromCache: true }) });
  }

  private async run(signal: AbortSignal) {
    let attempt = 0;
    while (!signal.aborted) {
      try {
        await this.handshake();
        if (signal.aborted) return;
        attempt = 0;
        await this.followEvents(signal);
      } catch (e) {
        if (signal.aborted) return;
        if (this.handleFatal(e)) return;
        this.setConn("offline", describeError(e));
        const wait = this.d.backoff[Math.min(attempt++, this.d.backoff.length - 1)];
        await this.d.sleep(wait, signal);
      }
    }
  }

  private async handshake() {
    const c = this.client!;
    const caps = await c.capabilities();
    if (caps.api_version !== API_VERSION) throw new ApiError("unsupported_version", `컴퓨터 API ${caps.api_version}`, null, false);
    const now = this.iso();
    let data = this.state.data;
    if (data.revoked) data = { ...data, revoked: false };
    // Resume from the cached cursor if we have one; an out-of-retention cursor gets reset by the computer.
    const snap = await c.projects();
    data = applyProjects({ ...data, cursor: data.cursor ?? snap.cursor }, snap, now);
    for (const pid of Object.keys(data.boards)) {
      if (!data.projects[pid]) continue;
      data = applyBoard(data, await c.board(pid), now);
    }
    this.updateRecord({ lastConnectedAt: now, scopes: caps.device.scopes, projects: caps.device.projects, name: caps.computer_name });
    this.set({ caps, data, fromCache: false });
    this.setConn("online", "");
    await this.checkPending();
  }

  private async followEvents(signal: AbortSignal) {
    const c = this.client!;
    while (!signal.aborted) {
      const cursor = this.state.data.cursor ?? "0";
      const started = Date.now();
      const page = await c.events(cursor, this.d.waitSecs, signal);
      if (signal.aborted) return;
      if (page.reset) {
        // Cursor outside retention: discard incremental state and take a new snapshot.
        this.set({ data: { ...this.state.data, cursor: page.next_cursor } });
        await this.reloadSnapshot();
        continue;
      }
      const data = applyEvents(this.state.data, page.events, page.next_cursor, this.iso());
      this.set({ data, pending: this.mergeRequestUpdates(data), fromCache: false });
      if (data.revoked) throw new ApiError("device_revoked", "device revoked", null, false);
      if (this.state.conn.status !== "online") this.setConn("online", "");
      // Guard against a server that answers an empty long-poll immediately (or wait=0): don't spin.
      if (page.events.length === 0 && Date.now() - started < 1000) await this.d.sleep(2000, signal);
    }
  }

  async reloadSnapshot() {
    const c = this.client;
    if (!c) return;
    const now = this.iso();
    const snap = await c.projects();
    let data = applyProjects({ ...this.state.data, boards: {}, attention: {} }, snap, now);
    for (const pid of Object.keys(this.state.data.boards)) if (data.projects[pid]) data = applyBoard(data, await c.board(pid), now);
    this.set({ data });
  }

  /** Returns true when retrying makes no sense (re-registration / update needed). */
  private handleFatal(e: unknown): boolean {
    if (!(e instanceof ApiError)) return false;
    const map: Partial<Record<string, ConnStatus>> = {
      unauthorized: "auth_failed",
      device_revoked: "revoked",
      unsupported_version: "unsupported",
      remote_disabled: "remote_disabled",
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
      this.set({ data: applyBoard(this.state.data, await this.client.board(projectId), this.iso()) });
    } catch (e) {
      this.reportError(e);
    }
  }
  api(): RemoteClient | null {
    return this.state.conn.status === "online" ? this.client : null;
  }

  private reportError(e: unknown) {
    if (!this.handleFatal(e)) {
      if (e instanceof ApiError && e.outcomeUnknown) this.setConn("offline", describeError(e));
      this.notify(describeError(e), "error");
    }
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
    const existing = this.state.pending.find((p) => p.request.request_id === req.request_id);
    if (existing && stableHash(existing.request) !== stableHash(req))
      throw new ApiError("request_id_conflict", "같은 요청 번호에 다른 내용", null, false);
    if (existing && (existing.phase === "sending" || existing.phase === "sent")) return existing; // double tap
    if (!this.client || !this.canControl)
      throw new ApiError("network", this.state.conn.status === "online" ? "조회 전용 기기입니다" : "오프라인 상태에서는 요청을 보낼 수 없습니다", null, false);

    this.putPending({
      request: req,
      createdAt: existing?.createdAt ?? this.iso(),
      phase: "sending",
      status: existing?.status ?? null,
      error: null,
      checkedAt: null,
    });
    try {
      const status = await this.client.submit(req);
      return this.putPending({ ...this.pendingOf(req.request_id)!, phase: "sent", status, error: null });
    } catch (e) {
      if (e instanceof ApiError && e.outcomeUnknown) {
        const p = this.putPending({ ...this.pendingOf(req.request_id)!, phase: "unknown" });
        this.setConn("offline", describeError(e));
        void this.connect(); // reconnect → checkPending() resolves the unknown outcome
        return p;
      }
      const err = e instanceof ApiError ? { code: e.code, message: describeError(e) } : { code: "internal", message: String(e) };
      const p = this.putPending({ ...this.pendingOf(req.request_id)!, phase: "error", error: err });
      if (e instanceof ApiError && (e.code === "stale_version" || e.code === "already_handled")) await this.loadBoard(req.project_id);
      this.handleFatal(e);
      return p;
    }
  }

  /** After a lost response: ask the computer what happened to each unresolved request. */
  async checkPending() {
    const c = this.client;
    if (!c) return;
    for (const p of this.state.pending) {
      if (p.phase !== "unknown" && p.phase !== "sending") continue;
      try {
        const status = await c.requestStatus(p.request.request_id);
        this.putPending({ ...p, phase: "sent", status, checkedAt: this.iso() });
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

  /** User-confirmed re-send of a request that was not received / unknown — same id, same body. */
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

  private mergeRequestUpdates(data: ComputerData): PendingRequest[] {
    return this.state.pending.map((p) => {
      const s = data.requests[p.request.request_id];
      return s ? { ...p, phase: "sent", status: s } : p;
    });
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
