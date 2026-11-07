import { useEffect, useState } from "react";
import { api, errorText } from "../services/api";
import { useApp } from "../stores/AppStore";
import { RemoteSettings } from "../components/RemoteSettings";
import type { AppSettings, HookStatus, NotificationSettings } from "../types";

const input = "w-28 rounded-md border border-slate-700 bg-slate-950 px-2 py-1 text-sm text-slate-100";
const section = "rounded-xl border border-slate-800 bg-slate-900 p-4 text-sm";

const NOTIFY_KINDS: Array<[keyof NotificationSettings, string]> = [
  ["completed", "작업 정상 종료"],
  ["failed", "작업 실패"],
  ["waiting_approval", "사용자 승인 필요"],
  ["waiting_input", "실행 후 입력 대기 (에이전트 응답 완료 등)"],
  ["stalled", "일정 시간 이벤트 수신 중단 (에이전트 세션)"],
  ["resource", "CPU/RAM 임계값 초과"],
  ["disconnected", "모니터링 연결 끊김"],
  ["workspace_conflict", "동일 작업 폴더에서 AI 세션 동시 실행"],
];

function ClaudeHooks() {
  const [st, setSt] = useState<HookStatus | null>(null);
  const [preview, setPreview] = useState<string | null>(null);
  const [consent, setConsent] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const reload = () => api.claudeHooksStatus().then(setSt).catch((e) => setMsg(errorText(e)));
  useEffect(() => {
    reload();
  }, []);
  const showPreview = async () => {
    try {
      const p = await api.claudeHooksPreview();
      setPreview(JSON.stringify((p.after as { hooks?: unknown }).hooks ?? {}, null, 2));
    } catch (e) {
      setMsg(errorText(e));
    }
  };
  const install = async () => {
    try {
      const r = await api.claudeHooksInstall();
      setSt(r.status);
      setMsg(r.changed_events.length ? `설치 완료 (${r.changed_events.length}개 이벤트)${r.backup_path ? ` · 백업: ${r.backup_path}` : ""}` : "이미 설치되어 있습니다.");
      setConsent(false);
    } catch (e) {
      setMsg(errorText(e));
    }
  };
  const uninstall = async () => {
    try {
      const r = await api.claudeHooksUninstall();
      setSt(r.status);
      setMsg(r.changed_events.length ? `제거 완료${r.backup_path ? ` · 백업: ${r.backup_path}` : ""}` : "제거할 항목이 없습니다.");
    } catch (e) {
      setMsg(errorText(e));
    }
  };
  const installed = (st?.installed_events.length ?? 0) > 0;
  return (
    <section className={section} data-section="claude-hooks">
      <h2 className="mb-2 font-semibold text-slate-200">Claude Code 연동 (Hooks)</h2>
      <p className="text-xs text-slate-400">
        Claude Code의 사용자 설정 파일에 관찰 전용 command hook을 추가합니다. 기존 설정과 hook은 그대로 두고 AgentDock 항목만 병합하며, 변경 전 백업을 만듭니다. Hook은 아무 것도 출력하지 않고 항상 즉시 종료되므로
        Claude Code의 승인·보안 동작을 바꾸지 않습니다. 새로 시작하는 Claude Code 세션부터 적용됩니다.
      </p>
      {st && (
        <dl className="mt-3 grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-xs">
          <dt className="text-slate-500">설정 파일</dt>
          <dd className="break-all font-mono text-slate-300">{st.settings_path}</dd>
          <dt className="text-slate-500">명령</dt>
          <dd className="break-all font-mono text-slate-300">{st.command}</dd>
          <dt className="text-slate-500">상태</dt>
          <dd data-hooks-installed={st.installed_events.length}>
            {st.error ? (
              <span className="text-rose-300">{st.error}</span>
            ) : installed ? (
              <span className="text-emerald-300">
                설치됨: {st.installed_events.join(", ")}
                {st.outdated && <span className="text-amber-300"> — 실행 파일 경로 변경됨, 다시 설치 필요</span>}
              </span>
            ) : (
              <span className="text-slate-400">설치되지 않음</span>
            )}
          </dd>
        </dl>
      )}
      <div className="mt-3 flex flex-wrap items-center gap-2">
        <button type="button" onClick={showPreview} className="rounded-md border border-slate-700 px-3 py-1.5 text-slate-300 hover:bg-slate-800">
          변경 내용 미리보기
        </button>
        <label className="flex items-center gap-1.5 text-xs text-slate-300">
          <input type="checkbox" checked={consent} onChange={(e) => setConsent(e.target.checked)} data-consent />
          위 설정 파일에 AgentDock hook 추가에 동의합니다
        </label>
        <button type="button" disabled={!consent} onClick={install} className="rounded-md bg-sky-600 px-3 py-1.5 font-medium text-white hover:bg-sky-500 disabled:opacity-40" data-action="install-hooks">
          {installed ? "다시 설치" : "설치"}
        </button>
        {installed && (
          <button type="button" onClick={uninstall} className="rounded-md border border-slate-700 px-3 py-1.5 text-slate-400 hover:bg-slate-800" data-action="uninstall-hooks">
            제거
          </button>
        )}
      </div>
      {msg && <div className="mt-2 text-xs text-slate-300">{msg}</div>}
      {preview && <pre className="mt-2 max-h-64 overflow-auto rounded bg-slate-950 p-2 text-[11px] text-slate-300">{preview}</pre>}
    </section>
  );
}

export function Settings() {
  const { appInfo, sessions, supervisor } = useApp();
  const [s, setS] = useState<AppSettings | null>(null);
  const [msg, setMsg] = useState<string | null>(null);
  const [confirmQuit, setConfirmQuit] = useState(false);
  useEffect(() => {
    api.getSettings().then(setS).catch((e) => setMsg(errorText(e)));
  }, []);
  const save = async () => {
    if (!s) return;
    try {
      setS(await api.saveSettings(s));
      setMsg("저장되었습니다.");
    } catch (e) {
      setMsg(errorText(e));
    }
  };
  const setN = (patch: Partial<NotificationSettings>) => s && setS({ ...s, notifications: { ...s.notifications, ...patch } });
  const running = sessions.filter((x) => x.live && x.kind === "managed");

  return (
    <div className="flex max-w-3xl flex-col gap-5">
      <section className={section}>
        <h2 className="mb-3 font-semibold text-slate-200">모니터링</h2>
        {s && (
          <div className="flex flex-col gap-3 text-slate-300">
            <label className="flex items-center justify-between gap-4">
              <span>
                유휴(IDLE) 판단 기준 (초)
                <span className="block text-xs text-slate-500">출력이 없을 때 추정 상태로 표시합니다. 입력 대기로 확정하지 않습니다.</span>
              </span>
              <input type="number" className={input} value={s.idle_after_secs} min={2} max={3600} onChange={(e) => setS({ ...s, idle_after_secs: Number(e.target.value) })} />
            </label>
            <label className="flex items-center justify-between gap-4">
              <span>
                세션 종료 시 출력 마지막 16KB 저장
                <span className="block text-xs text-slate-500">기본 꺼짐. 켜면 ANSI 제거 + 민감정보 마스킹 후 SQLite에 저장합니다.</span>
              </span>
              <input type="checkbox" checked={s.persist_output_tail} onChange={(e) => setS({ ...s, persist_output_tail: e.target.checked })} className="h-4 w-4" />
            </label>
            <label className="flex items-center justify-between gap-4">
              <span>이벤트 보존 기간 (일)</span>
              <input type="number" className={input} value={s.retention_days} min={1} max={3650} onChange={(e) => setS({ ...s, retention_days: Number(e.target.value) })} />
            </label>
          </div>
        )}
      </section>

      <section className={section} data-section="notifications">
        <h2 className="mb-3 font-semibold text-slate-200">알림</h2>
        {s && (
          <div className="flex flex-col gap-2 text-slate-300">
            {NOTIFY_KINDS.map(([k, label]) => (
              <label key={k} className="flex items-center justify-between gap-4">
                <span>{label}</span>
                <input type="checkbox" className="h-4 w-4" checked={Boolean(s.notifications[k])} onChange={(e) => setN({ [k]: e.target.checked })} data-notify={k} />
              </label>
            ))}
            <label className="flex items-center justify-between gap-4 border-t border-slate-800 pt-2">
              <span>
                Windows 알림(토스트) 표시
                <span className="block text-xs text-slate-500">끄면 앱 내 알림 목록에만 기록됩니다.</span>
              </span>
              <input type="checkbox" className="h-4 w-4" checked={s.notifications.os_toast} onChange={(e) => setN({ os_toast: e.target.checked })} />
            </label>
            <label className="flex items-center justify-between gap-4">
              <span>이벤트 수신 중단 판단 (초)</span>
              <input type="number" className={input} min={30} value={s.notifications.stall_after_secs} onChange={(e) => setN({ stall_after_secs: Number(e.target.value) })} />
            </label>
            <label className="flex items-center justify-between gap-4">
              <span>
                반복 제한 (초)
                <span className="block text-xs text-slate-500">같은 세션의 같은 유형 알림은 이 간격 안에 한 번만 표시합니다.</span>
              </span>
              <input type="number" className={input} min={0} value={s.notifications.cooldown_secs} onChange={(e) => setN({ cooldown_secs: Number(e.target.value) })} />
            </label>
          </div>
        )}
      </section>

      <div className="flex items-center gap-3">
        <button type="button" onClick={save} className="rounded-md bg-sky-600 px-4 py-1.5 font-medium text-white hover:bg-sky-500" data-action="save-settings">
          설정 저장
        </button>
        {msg && <span className="text-xs text-slate-400">{msg}</span>}
      </div>

      <ClaudeHooks />
      <RemoteSettings />

      <section className={`${section} text-slate-300`}>
        <h2 className="mb-2 font-semibold text-slate-200">애플리케이션 정보</h2>
        {appInfo && (
          <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1" data-app-info>
            <dt className="text-slate-500">버전</dt>
            <dd>{appInfo.version}</dd>
            <dt className="text-slate-500">Host ID</dt>
            <dd>{appInfo.host_id}</dd>
            <dt className="text-slate-500">Session Supervisor</dt>
            <dd>
              {supervisor?.connected ? `연결됨 · PID ${supervisor.pid} · 127.0.0.1:${supervisor.port}` : `연결 안 됨 ${supervisor?.error ?? ""}`}
            </dd>
            <dt className="text-slate-500">데이터 폴더</dt>
            <dd className="break-all">{appInfo.data_dir}</dd>
            <dt className="text-slate-500">DB / 이벤트 스키마</dt>
            <dd>
              v{appInfo.db_version} / AgentDock Event v{appInfo.event_schema_version}
            </dd>
          </dl>
        )}
        <p className="mt-3 text-xs text-slate-500">
          세션은 GUI와 분리된 Supervisor 프로세스에서 실행됩니다. GUI를 닫았다가 다시 열면 실행 중인 세션에 다시 연결됩니다. Supervisor는 연결된 GUI와 실행 중 세션이 없으면 잠시 후 스스로 종료합니다.
        </p>
      </section>

      <section className={`${section} border-rose-900/60`}>
        <h2 className="mb-2 font-semibold text-slate-200">종료</h2>
        {!confirmQuit ? (
          <div className="flex flex-wrap gap-2">
            <button type="button" onClick={() => api.quitApp("gui")} className="rounded-md border border-slate-700 px-3 py-1.5 text-slate-200 hover:bg-slate-800" data-action="quit-gui">
              GUI만 종료 (세션 계속 실행)
            </button>
            <button type="button" onClick={() => setConfirmQuit(true)} className="rounded-md border border-rose-700 px-3 py-1.5 text-rose-300 hover:bg-rose-950">
              모두 종료…
            </button>
          </div>
        ) : (
          <div className="flex flex-col gap-2">
            <div className="text-slate-300">
              {running.length > 0 ? `실행 중인 세션 ${running.length}개(${running.map((r) => r.name).join(", ")})가 중지됩니다.` : "실행 중인 세션이 없습니다."}
            </div>
            <div className="flex gap-2">
              <button type="button" onClick={() => api.quitApp("all")} className="rounded-md bg-rose-700 px-3 py-1.5 text-white hover:bg-rose-600">
                세션 중지 후 모두 종료
              </button>
              <button type="button" onClick={() => setConfirmQuit(false)} className="rounded-md border border-slate-700 px-3 py-1.5 text-slate-300">
                취소
              </button>
            </div>
          </div>
        )}
      </section>
    </div>
  );
}
