// M-02 프로젝트 목록과 현황
import { useMemo, useState } from "react";
import { useNav } from "../App";
import { aiLabel } from "../api/ai";
import { Empty, relTime } from "../components/ui";
import { useAppState } from "../state/useStore";

type Filter = "all" | "running" | "failed" | "attention";

export function ProjectsScreen() {
  const nav = useNav();
  const projects = useAppState((s) => s.data.projects);
  const receivedAt = useAppState((s) => s.data.receivedAt);
  const fromCache = useAppState((s) => s.fromCache);
  const [q, setQ] = useState("");
  const [filter, setFilter] = useState<Filter>("all");

  const list = useMemo(() => {
    const needle = q.trim().toLowerCase();
    return Object.values(projects)
      .filter((p) => !needle || p.name.toLowerCase().includes(needle) || p.description.toLowerCase().includes(needle))
      .filter((p) => filter === "all" || (filter === "running" ? p.counts.running > 0 : filter === "failed" ? p.counts.failed > 0 : p.counts.attention > 0))
      .sort((a, b) => b.counts.attention - a.counts.attention || b.counts.running - a.counts.running || a.name.localeCompare(b.name));
  }, [projects, q, filter]);

  const totalAttention = Object.values(projects).reduce((n, p) => n + p.counts.attention, 0);

  return (
    <>
      <div className="small muted" style={{ marginBottom: 8 }}>
        {fromCache ? "캐시된 상태" : "최신 상태"} · 마지막 수신 {relTime(receivedAt)}
      </div>
      {totalAttention > 0 && (
        <button className="btn block" style={{ marginBottom: 10, borderColor: "var(--warn)" }} onClick={() => nav.tab("attention")}>
          확인이 필요한 항목 {totalAttention}개 보기 →
        </button>
      )}
      <input className="text" type="search" placeholder="프로젝트 검색" value={q} onChange={(e) => setQ(e.target.value)} style={{ marginBottom: 8 }} />
      <div className="seg">
        {(
          [
            ["all", "전체"],
            ["running", "실행 중"],
            ["failed", "실패"],
            ["attention", "확인 필요"],
          ] as [Filter, string][]
        ).map(([f, label]) => (
          <button key={f} className={filter === f ? "on" : ""} onClick={() => setFilter(f)}>{label}</button>
        ))}
      </div>
      {list.length === 0 && <Empty>{Object.keys(projects).length === 0 ? "접근 가능한 프로젝트가 없거나 아직 받아오지 못했습니다." : "조건에 맞는 프로젝트가 없습니다."}</Empty>}
      {list.map((p) => (
        <div key={p.id} className="card tap" onClick={() => nav.push({ name: "project", projectId: p.id })}>
          <div className="row">
            <b className="grow ellipsis">{p.name}</b>
            {p.counts.questions > 0 && <span className="chip warn">질문 {p.counts.questions}</span>}
            {p.counts.approvals > 0 && <span className="chip warn">승인 {p.counts.approvals}</span>}
          </div>
          {p.description && <div className="small muted ellipsis">{p.description}</div>}
          <div className="row wrap small" style={{ marginTop: 6 }}>
            <span className="chip">{p.manager ? `${p.manager.name} · ${aiLabel(p.manager.runtime).text}${p.manager.busy ? " · 작업 중" : ""}${p.manager.hold ? " · 보류" : ""}` : "관리 AI 없음"}</span>
            <span className="chip info">실행 {p.counts.running}</span>
            <span className={`chip ${p.counts.failed ? "bad" : ""}`}>실패 {p.counts.failed}</span>
            <span className="chip">작업 {p.counts.total}</span>
          </div>
          <div className="small muted" style={{ marginTop: 4 }}>수신 {relTime(p.receivedAt)}</div>
        </div>
      ))}
    </>
  );
}
