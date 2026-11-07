import { useState } from "react";
import { relativeTime } from "../lib/status";
import { useNow } from "../hooks/useNow";
import { api } from "../services/api";
import { useApp } from "../stores/AppStore";

const KIND_TONE: Record<string, string> = {
  failed: "text-rose-300",
  waiting_approval: "text-amber-300",
  waiting_input: "text-amber-200",
  completed: "text-emerald-300",
  stalled: "text-orange-300",
  resource: "text-orange-300",
  disconnected: "text-slate-300",
  workspace_conflict: "text-amber-300",
};

/** Bell + in-app notification list (OS toasts are shown by the GUI process). */
export function NotificationCenter() {
  const { notifications, refreshNotifications, navigate } = useApp();
  const [open, setOpen] = useState(false);
  const now = useNow(5000);
  const unread = notifications.filter((n) => !n.read).length;
  const markAll = async () => {
    await api.markNotificationsRead().catch(() => {});
    await refreshNotifications().catch(() => {});
  };
  return (
    <div className="relative">
      <button
        type="button"
        data-action="notifications"
        onClick={() => setOpen((v) => !v)}
        className="relative rounded-md p-1.5 text-slate-400 hover:bg-slate-800 hover:text-slate-200"
        title="알림"
      >
        <svg viewBox="0 0 24 24" className="h-5 w-5" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
          <path d="M18 8a6 6 0 10-12 0c0 7-3 9-3 9h18s-3-2-3-9M13.7 21a2 2 0 01-3.4 0" />
        </svg>
        {unread > 0 && (
          <span className="absolute -right-0.5 -top-0.5 rounded-full bg-rose-600 px-1 text-[10px] font-semibold text-white" data-unread={unread}>
            {unread > 99 ? "99+" : unread}
          </span>
        )}
      </button>
      {open && (
        <div className="absolute right-0 z-20 mt-2 w-96 rounded-xl border border-slate-700 bg-slate-900 shadow-2xl" data-notification-list>
          <div className="flex items-center justify-between border-b border-slate-800 px-3 py-2">
            <span className="text-sm font-medium text-slate-200">알림</span>
            <button type="button" onClick={markAll} className="text-xs text-sky-400 hover:underline">
              모두 읽음
            </button>
          </div>
          <ul className="max-h-96 overflow-y-auto">
            {notifications.length === 0 && <li className="px-3 py-4 text-center text-sm text-slate-500">알림 없음</li>}
            {notifications.map((n) => (
              <li key={n.id}>
                <button
                  type="button"
                  onClick={() => {
                    if (n.session_id) navigate("sessions", n.session_id);
                    setOpen(false);
                    api.markNotificationsRead([n.id]).then(refreshNotifications).catch(() => {});
                  }}
                  className={`block w-full border-b border-slate-800/70 px-3 py-2 text-left hover:bg-slate-800 ${n.read ? "opacity-60" : ""}`}
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className={`text-sm font-medium ${KIND_TONE[n.kind] ?? "text-slate-200"}`}>{n.title}</span>
                    <span className="shrink-0 text-[10px] text-slate-500">{relativeTime(n.created_at, now)}</span>
                  </div>
                  <div className="line-clamp-2 text-xs text-slate-400">{n.body}</div>
                </button>
              </li>
            ))}
          </ul>
          <div className="px-3 py-1.5 text-[10px] text-slate-500">유형별 끄기/켜기와 OS 알림은 Settings에서 설정합니다.</div>
        </div>
      )}
    </div>
  );
}

export function SupervisorBadge() {
  const { supervisor } = useApp();
  if (!supervisor) return null;
  return supervisor.connected ? (
    <span className="inline-flex items-center gap-1.5 text-[11px] text-slate-500" title={`Supervisor PID ${supervisor.pid} · port ${supervisor.port}`} data-supervisor="connected">
      <span className="h-1.5 w-1.5 rounded-full bg-emerald-500" />
      Supervisor 연결됨
    </span>
  ) : (
    <span className="inline-flex items-center gap-1.5 text-[11px] text-amber-300" data-supervisor="disconnected" title={supervisor.error ?? ""}>
      <span className="h-1.5 w-1.5 animate-pulse rounded-full bg-amber-400" />
      Supervisor 재연결 중…
    </span>
  );
}
