import type { ReactNode } from "react";

const STATUS_LABEL: Record<string, [string, "ok" | "bad" | "warn" | "info" | ""]> = {
  running: ["실행 중", "info"],
  starting: ["시작 중", "info"],
  pending: ["대기", ""],
  blocked: ["선행 작업 대기", ""],
  needs_input: ["입력 필요", "warn"],
  needs_approval: ["승인 필요", "warn"],
  completed: ["완료", "ok"],
  failed: ["실패", "bad"],
  cancelled: ["취소됨", ""],
  unknown: ["알 수 없음", "warn"],
  idle: ["대기", ""],
};

export function StatusChip({ status }: { status: string }) {
  const [label, tone] = STATUS_LABEL[status] ?? [status, ""];
  return <span className={`chip ${tone}`}>{label}</span>;
}

export function relTime(iso: string | null | undefined, now = Date.now()): string {
  if (!iso) return "-";
  const s = Math.round((now - Date.parse(iso)) / 1000);
  if (s < 5) return "방금";
  if (s < 60) return `${s}초 전`;
  if (s < 3600) return `${Math.floor(s / 60)}분 전`;
  if (s < 86400) return `${Math.floor(s / 3600)}시간 전`;
  return new Date(iso).toLocaleString("ko-KR");
}

export function Empty({ children }: { children: ReactNode }) {
  return <div className="empty">{children}</div>;
}

export function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <>
      <h3>{title}</h3>
      {children}
    </>
  );
}
