import { useCallback, useEffect, useState } from "react";
import { formatDateTime } from "../lib/status";
import { api, errorText } from "../services/api";
import type { ProjectInfo, RemoteConfig, RemoteDevice, RemotePairing, RemoteState } from "../types";

const section = "rounded-xl border border-slate-800 bg-slate-900 p-4 text-sm";
const input = "rounded-md border border-slate-700 bg-slate-950 px-2 py-1 text-sm text-slate-100";
const btn = "rounded-md border border-slate-700 px-3 py-1.5 text-sm text-slate-200 hover:bg-slate-800 disabled:opacity-40";
const btnPrimary = "rounded-md bg-sky-600 px-3 py-1.5 text-sm font-medium text-white hover:bg-sky-500 disabled:opacity-40";

const PERM: Record<string, string> = { read: "조회 전용", operate: "조회 + 작업 요청" };

function ScopePicker({
  projects,
  permission,
  scope,
  ids,
  onChange,
}: {
  projects: ProjectInfo[];
  permission: string;
  scope: string;
  ids: string[];
  onChange: (permission: string, scope: string, ids: string[]) => void;
}) {
  return (
    <div className="flex flex-wrap items-center gap-2 text-xs text-slate-300">
      <select className={input} value={permission} onChange={(e) => onChange(e.target.value, scope, ids)} aria-label="권한">
        <option value="read">조회 전용</option>
        <option value="operate">조회 + 작업 요청 (목표 전달, 작업 시작·중지·재시도, 답변)</option>
      </select>
      <select className={input} value={scope} onChange={(e) => onChange(permission, e.target.value, ids)} aria-label="프로젝트 범위">
        <option value="all">모든 프로젝트</option>
        <option value="selected">선택한 프로젝트</option>
      </select>
      {scope === "selected" &&
        projects.map((p) => (
          <label key={p.id} className="flex items-center gap-1">
            <input type="checkbox" checked={ids.includes(p.id)} onChange={() => onChange(permission, scope, ids.includes(p.id) ? ids.filter((x) => x !== p.id) : [...ids, p.id])} />
            {p.name}
          </label>
        ))}
    </div>
  );
}

function DeviceRow({ d, projects, onChanged }: { d: RemoteDevice; projects: ProjectInfo[]; onChanged: () => void }) {
  const [edit, setEdit] = useState(false);
  const [perm, setPerm] = useState<{ permission: string; scope: string; ids: string[] }>({ permission: d.permission, scope: d.project_scope, ids: d.project_ids });
  const [msg, setMsg] = useState<string | null>(null);
  const run = async (f: () => Promise<unknown>) => {
    setMsg(null);
    try {
      await f();
      setEdit(false);
      onChanged();
    } catch (e) {
      setMsg(errorText(e));
    }
  };
  const revoked = !!d.revoked_at;
  return (
    <li className={`flex flex-col gap-1 border-b border-slate-800 py-2 ${revoked ? "opacity-50" : ""}`} data-device={d.id}>
      <div className="flex flex-wrap items-center gap-2">
        <b className="text-slate-100">{d.name}</b>
        <span className="text-xs text-slate-500">{d.platform}</span>
        <span className="rounded border border-slate-600 px-1 text-[10px] text-slate-300">{PERM[d.permission] ?? d.permission}</span>
        <span className="text-xs text-slate-400">{d.project_scope === "all" ? "모든 프로젝트" : `프로젝트 ${d.project_ids.length}개`}</span>
        <span className="text-xs text-slate-500">
          등록 {formatDateTime(d.created_at)} · 최근 {d.last_seen_at ? formatDateTime(d.last_seen_at) : "—"} {d.last_ip ? `(${d.last_ip})` : ""}
        </span>
        {revoked ? (
          <span className="ml-auto text-xs text-rose-300">취소됨 {formatDateTime(d.revoked_at)}</span>
        ) : (
          <span className="ml-auto flex gap-1">
            <button type="button" className={btn} onClick={() => setEdit((x) => !x)}>
              권한
            </button>
            <button type="button" className={btn} onClick={() => run(() => api.remoteRevoke(d.id))} data-action="revoke">
              연결 취소
            </button>
          </span>
        )}
      </div>
      {edit && (
        <div className="flex flex-wrap items-center gap-2">
          <ScopePicker projects={projects} permission={perm.permission} scope={perm.scope} ids={perm.ids} onChange={(permission, scope, ids) => setPerm({ permission, scope, ids })} />
          <button type="button" className={btnPrimary} onClick={() => run(() => api.remoteDeviceUpdate(d.id, perm.permission, perm.scope, perm.ids))}>
            저장
          </button>
        </div>
      )}
      {msg && <div className="text-xs text-rose-300">{msg}</div>}
    </li>
  );
}

/** Settings → 핸드폰 연결: listener on/off, pairing QR, devices, audit. */
export function RemoteSettings() {
  const [st, setSt] = useState<RemoteState | null>(null);
  const [cfg, setCfg] = useState<RemoteConfig | null>(null);
  const [projects, setProjects] = useState<ProjectInfo[]>([]);
  const [pairing, setPairing] = useState<RemotePairing | null>(null);
  const [pairScope, setPairScope] = useState<{ permission: string; scope: string; ids: string[] }>({ permission: "read", scope: "all", ids: [] });
  const [hostsText, setHostsText] = useState("");
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [now, setNow] = useState(Date.now());

  const reload = useCallback(() => {
    api
      .remoteState()
      .then((s) => {
        setSt(s);
        setCfg((c) => c ?? s.config);
        setHostsText((h) => h || s.config.advertise_hosts.join(", "));
      })
      .catch((e) => setMsg({ ok: false, text: errorText(e) }));
  }, []);
  useEffect(() => {
    reload();
    api.listProjects().then(setProjects).catch(() => {});
    const iv = window.setInterval(reload, 5000);
    return () => window.clearInterval(iv);
  }, [reload]);
  useEffect(() => {
    if (!pairing) return;
    const iv = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(iv);
  }, [pairing]);

  const act = async (f: () => Promise<unknown>, ok?: string) => {
    setBusy(true);
    setMsg(null);
    try {
      await f();
      if (ok) setMsg({ ok: true, text: ok });
      reload();
    } catch (e) {
      setMsg({ ok: false, text: errorText(e) });
    } finally {
      setBusy(false);
    }
  };
  if (!st || !cfg) return <section className={section}>핸드폰 연결 상태를 불러오는 중…</section>;
  const save = (c: RemoteConfig) =>
    act(async () => {
      const s = await api.remoteSetConfig({ ...c, advertise_hosts: hostsText.split(/[\s,]+/).filter(Boolean) });
      setCfg(s.config);
      setSt(s);
      if (!s.config.enabled) setPairing(null);
    }, "저장했습니다");
  const left = pairing ? Math.max(0, Math.round((new Date(pairing.expires_at).getTime() - now) / 1000)) : 0;
  return (
    <section className={section} data-testid="remote-settings">
      <h2 className="mb-1 font-semibold text-slate-200">핸드폰 연결</h2>
      <p className="mb-3 text-xs text-slate-500">
        핸드폰 앱이 이 컴퓨터의 프로젝트·작업 상태를 보고 작업을 요청할 수 있게 합니다. 로컬 RPC와 관리 토큰은 공개하지 않고, 별도 HTTPS 포트에서 기기별 인증으로만 연결합니다. 끄면 연결이 바로 끊기고 컴퓨터의 작업은 그대로 계속됩니다.
      </p>
      <div className="flex flex-col gap-3 text-slate-300">
        <label className="flex items-center gap-2">
          <input type="checkbox" checked={cfg.enabled} onChange={(e) => setCfg({ ...cfg, enabled: e.target.checked })} name="remote-enabled" /> 원격 연결 사용
        </label>
        <div className="flex flex-wrap items-end gap-3 text-xs">
          <label className="flex flex-col gap-1">
            수신 주소
            <select className={input} value={cfg.bind_host} onChange={(e) => setCfg({ ...cfg, bind_host: e.target.value })}>
              <option value="0.0.0.0">같은 네트워크·사설 네트워크 (0.0.0.0)</option>
              <option value="127.0.0.1">이 컴퓨터만 (127.0.0.1, 테스트용)</option>
            </select>
          </label>
          <label className="flex flex-col gap-1">
            포트
            <input type="number" className={`${input} w-24`} value={cfg.port} onChange={(e) => setCfg({ ...cfg, port: Number(e.target.value) })} />
          </label>
          <label className="flex min-w-60 flex-1 flex-col gap-1">
            QR에 넣을 추가 주소 (예: Tailscale IP, 쉼표로 구분)
            <input className={input} value={hostsText} onChange={(e) => setHostsText(e.target.value)} placeholder="100.64.0.10, mypc.tailnet.ts.net" />
          </label>
          <button type="button" className={btnPrimary} disabled={busy} onClick={() => save(cfg)}>
            저장
          </button>
        </div>
        <div className="rounded border border-slate-800 bg-slate-950/60 p-2 text-xs" data-testid="remote-status">
          {st.status.running ? (
            <span className="text-emerald-300">● 수신 중 {st.status.listening}</span>
          ) : (
            <span className="text-slate-500">● 꺼짐</span>
          )}
          {st.status.error && <div className="text-rose-300">오류: {st.status.error}</div>}
          {st.status.running && (
            <>
              <div className="text-slate-400">핸드폰이 접속할 주소: {st.status.hosts.join(", ") || "감지 못 함 — 추가 주소를 입력하세요"}</div>
              <div className="break-all font-mono text-[10px] text-slate-500">인증서 지문(SHA-256): {st.status.fingerprint}</div>
            </>
          )}
          <div className="mt-1 text-slate-500">
            지원 범위: 같은 네트워크(LAN)와 Tailscale 같은 사설 네트워크 주소. 인터넷을 통한 외부 연결(중계)은 아직 지원하지 않습니다. WSL에서 실행 중이면 Windows 쪽 포트 전달이 필요할 수 있습니다. 방화벽에서 이 포트를 허용해야 합니다.
          </div>
        </div>

        {st.status.running && (
          <div className="flex flex-col gap-2 rounded border border-slate-800 p-2">
            <div className="text-xs font-semibold text-slate-300">새 기기 등록</div>
            <ScopePicker projects={projects} permission={pairScope.permission} scope={pairScope.scope} ids={pairScope.ids} onChange={(permission, scope, ids) => setPairScope({ permission, scope, ids })} />
            <div className="flex gap-2">
              <button type="button" className={btnPrimary} disabled={busy} onClick={() => act(async () => setPairing(await api.remotePairStart(pairScope.permission, pairScope.scope, pairScope.ids)))} data-action="pair-start">
                등록 QR 만들기
              </button>
              {pairing && (
                <button type="button" className={btn} onClick={() => act(async () => (await api.remotePairCancel(pairing.code), setPairing(null)))}>
                  코드 취소
                </button>
              )}
            </div>
            {pairing && (
              <div className="flex flex-wrap items-start gap-4" data-testid="pairing">
                {left > 0 ? (
                  <div className="rounded bg-white p-2" dangerouslySetInnerHTML={{ __html: pairing.qr_svg }} aria-label="등록 QR" />
                ) : (
                  <div className="text-xs text-amber-300">코드가 만료되었습니다 — 새로 만드세요</div>
                )}
                <div className="flex flex-col gap-1 text-xs text-slate-300">
                  <div>
                    등록 코드 <b className="font-mono text-base text-white">{pairing.code}</b> · {left > 0 ? `${left}초 남음` : "만료"}
                  </div>
                  <div>
                    권한: {PERM[pairing.permission]} · {pairing.project_scope === "all" ? "모든 프로젝트" : `프로젝트 ${pairing.project_ids.length}개`}
                  </div>
                  <div>
                    주소: {pairing.hosts.join(", ")} · 포트 {pairing.port}
                  </div>
                  <div className="text-slate-500">한 번만 쓸 수 있습니다. 잘못된 코드가 5번 들어오면 무효가 됩니다. Supervisor가 재시작되면 코드는 사라집니다.</div>
                </div>
              </div>
            )}
          </div>
        )}

        <div>
          <div className="mb-1 text-xs font-semibold text-slate-300">등록된 기기 {st.devices.filter((d) => !d.revoked_at).length}</div>
          <ul className="flex flex-col">
            {st.devices.length === 0 && <li className="text-xs text-slate-500">없음</li>}
            {st.devices.map((d) => (
              <DeviceRow key={d.id} d={d} projects={projects} onChanged={reload} />
            ))}
          </ul>
        </div>

        <details>
          <summary className="cursor-pointer text-xs text-slate-400">감사 기록 (최근 100건, 비밀값·메시지 본문 제외)</summary>
          <ul className="mt-1 max-h-64 overflow-auto font-mono text-[11px] text-slate-400">
            {st.audit.map((a) => (
              <li key={a.id} className={a.outcome === "ok" ? "" : "text-amber-300"}>
                {formatDateTime(a.at)} · {a.device_name ?? "-"} · {a.ip ?? ""} · {a.action} {a.target} {a.request_id ? `#${a.request_id}` : ""} · {a.outcome} {a.detail}
              </li>
            ))}
          </ul>
        </details>
        {msg && <div className={`text-xs ${msg.ok ? "text-emerald-300" : "text-rose-300"}`}>{msg.text}</div>}
      </div>
    </section>
  );
}
