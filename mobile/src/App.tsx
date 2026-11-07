import { createContext, useContext, useState } from "react";
import { relTime } from "./components/ui";
import { AttentionScreen } from "./screens/Attention";
import { ComputersScreen } from "./screens/Computers";
import { GoalScreen, StartTaskScreen } from "./screens/Compose";
import { NodeScreen } from "./screens/Node";
import { ProjectScreen } from "./screens/Project";
import { ProjectsScreen } from "./screens/Projects";
import { RequestsScreen } from "./screens/Requests";
import { ResultScreen } from "./screens/Result";
import { useAppState, useAppStore } from "./state/useStore";

export type Route =
  | { name: "computers" }
  | { name: "projects" }
  | { name: "attention" }
  | { name: "requests" }
  | { name: "project"; projectId: string }
  | { name: "node"; projectId: string; nodeId: string }
  | { name: "goal"; projectId: string }
  | { name: "start"; projectId: string; parentTaskId: string | null }
  | { name: "result"; projectId: string; runId: string };

type Tab = "projects" | "attention" | "requests" | "computers";

interface Nav {
  push(r: Route): void;
  back(): void;
  tab(t: Tab): void;
}
export const NavContext = createContext<Nav | null>(null);
export const useNav = () => useContext(NavContext)!;

export function App() {
  const selectedId = useAppState((s) => s.selectedId);
  const [stack, setStack] = useState<Route[]>(() => [{ name: selectedId ? "projects" : "computers" }]);
  const route = stack[stack.length - 1];
  const nav: Nav = {
    push: (r) => setStack((s) => [...s, r]),
    back: () => setStack((s) => (s.length > 1 ? s.slice(0, -1) : s)),
    tab: (t) => setStack([{ name: t }]),
  };
  const current: Tab = (stack[0].name as Tab) ?? "projects";

  return (
    <NavContext.Provider value={nav}>
      <div className="app">
        <TopBar title={title(route)} canBack={stack.length > 1} />
        <ConnectionBanner />
        <main>{selectedId || route.name === "computers" ? <Screen route={route} /> : <NoComputer />}</main>
        <Tabs current={current} />
        <Notices />
      </div>
    </NavContext.Provider>
  );
}

function title(r: Route): string {
  switch (r.name) {
    case "computers": return "컴퓨터";
    case "projects": return "프로젝트";
    case "attention": return "확인 필요";
    case "requests": return "보낸 요청";
    case "project": return "작업 트리";
    case "node": return "상세";
    case "goal": return "목표 전달";
    case "start": return "작업 시작";
    case "result": return "결과";
  }
}

export function Screen({ route }: { route: Route }) {
  switch (route.name) {
    case "computers": return <ComputersScreen />;
    case "projects": return <ProjectsScreen />;
    case "attention": return <AttentionScreen />;
    case "requests": return <RequestsScreen />;
    case "project": return <ProjectScreen projectId={route.projectId} />;
    case "node": return <NodeScreen projectId={route.projectId} nodeId={route.nodeId} />;
    case "goal": return <GoalScreen projectId={route.projectId} />;
    case "start": return <StartTaskScreen projectId={route.projectId} parentTaskId={route.parentTaskId} />;
    case "result": return <ResultScreen projectId={route.projectId} runId={route.runId} />;
  }
}

function NoComputer() {
  const nav = useNav();
  return (
    <div className="empty">
      <p>연결할 컴퓨터를 먼저 등록하세요.</p>
      <button className="btn primary" onClick={() => nav.tab("computers")}>컴퓨터 등록</button>
    </div>
  );
}

function TopBar({ title, canBack }: { title: string; canBack: boolean }) {
  const nav = useNav();
  const computers = useAppState((s) => s.computers);
  const selectedId = useAppState((s) => s.selectedId);
  const rec = computers.find((c) => c.id === selectedId);
  return (
    <header className="top">
      {canBack && <button className="icon-btn" aria-label="뒤로" onClick={nav.back}>‹</button>}
      <h1>{title}</h1>
      {rec && <span className="small muted ellipsis" style={{ maxWidth: "45%" }}>{rec.name}</span>}
      {rec?.mock && <span className="chip mock">목업</span>}
    </header>
  );
}

function ConnectionBanner() {
  const store = useAppStore();
  const conn = useAppState((s) => s.conn);
  const data = useAppState((s) => s.data);
  const selectedId = useAppState((s) => s.selectedId);
  const computers = useAppState((s) => s.computers);
  const rec = computers.find((c) => c.id === selectedId);
  if (!rec) return null;
  const cached = data.receivedAt ? `마지막 수신 ${relTime(data.receivedAt)}` : "수신한 데이터 없음";
  const mock = rec.mock ? <div className="banner mock">목업 컴퓨터입니다. 표시되는 데이터와 실행은 실제가 아닙니다.</div> : null;
  if (conn.status === "online") return mock;
  const fatal = conn.status === "auth_failed" || conn.status === "revoked" || conn.status === "unsupported" || conn.status === "remote_disabled";
  const label: Record<string, string> = {
    idle: "연결 대기",
    connecting: "연결 중…",
    offline: "오프라인 — 캐시된 상태를 표시 중이며 요청을 보낼 수 없습니다",
    auth_failed: "인증 실패",
    revoked: "이 기기의 등록이 취소됨",
    unsupported: "버전 불일치",
    remote_disabled: "컴퓨터의 원격 연결이 꺼져 있음",
  };
  return (
    <>
      {mock}
      <div className={`banner ${fatal ? "fatal" : "offline"}`}>
        <div className="row">
          <div className="grow">
            <b>{label[conn.status]}</b> · {cached}
            {conn.message && <div className="small">{conn.message}</div>}
          </div>
          {!fatal && conn.status !== "connecting" && (
            <button className="btn small" onClick={() => void store.connect()}>다시 연결</button>
          )}
        </div>
      </div>
    </>
  );
}

function Tabs({ current }: { current: Tab }) {
  const nav = useNav();
  const attention = useAppState((s) => s.data.attention);
  const pending = useAppState((s) => s.pending);
  const nAtt = Object.keys(attention).length;
  const nUnknown = pending.filter((p) => p.phase === "unknown" || p.phase === "not_received").length;
  const items: [Tab, string, number][] = [
    ["projects", "프로젝트", 0],
    ["attention", "확인 필요", nAtt],
    ["requests", "요청", nUnknown],
    ["computers", "컴퓨터", 0],
  ];
  return (
    <nav className="tabs">
      {items.map(([t, label, n]) => (
        <button key={t} className={current === t ? "on" : ""} onClick={() => nav.tab(t)}>
          {label}
          {n > 0 && <span className="dot">{n}</span>}
        </button>
      ))}
    </nav>
  );
}

function Notices() {
  const store = useAppStore();
  const notices = useAppState((s) => s.notices);
  if (notices.length === 0) return null;
  const n = notices[notices.length - 1];
  return (
    <div className="notice" role="status">
      <div className="card row">
        <div className={`grow ${n.kind === "error" ? "" : ""}`} style={{ color: n.kind === "error" ? "var(--bad)" : undefined }}>{n.text}</div>
        <button className="btn small" onClick={() => store.dismissNotice(n.id)}>닫기</button>
      </div>
    </div>
  );
}
