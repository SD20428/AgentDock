import type { SessionCategory, SessionSnapshot, SessionState } from "../types";

export const CATEGORY_LABEL: Record<SessionCategory, string> = {
  terminal: "일반 터미널",
  ai: "AI 에이전트",
  training: "학습",
  uncategorized: "미분류",
};
export const CATEGORIES: SessionCategory[] = ["terminal", "ai", "training", "uncategorized"];

/** Run status groups for filtering (independent of the category). */
export type StatusFilter = "all" | "running" | "completed" | "failed" | "stopped" | "other";
export const STATUS_FILTER_LABEL: Record<StatusFilter, string> = {
  all: "모든 상태",
  running: "실행 중",
  completed: "완료",
  failed: "실패",
  stopped: "중지",
  other: "기타 (연결 끊김·알 수 없음)",
};

export function statusGroup(s: Pick<SessionSnapshot, "state" | "live">): Exclude<StatusFilter, "all"> {
  const st: SessionState = s.state;
  if (st === "COMPLETED") return "completed";
  if (st === "FAILED") return "failed";
  if (st === "STOPPED") return "stopped";
  if (s.live && st !== "DISCONNECTED" && st !== "UNKNOWN") return "running";
  return "other";
}

export interface SessionFilter {
  category: SessionCategory | "all";
  status: StatusFilter;
  /** "" = all projects, "none" = sessions without a project. */
  project: string;
}

export const ALL_FILTER: SessionFilter = { category: "all", status: "all", project: "" };

/** Category of a snapshot; older snapshots without one count as uncategorized. */
export function categoryOf(s: Pick<SessionSnapshot, "category">): SessionCategory {
  return s.category && s.category in CATEGORY_LABEL ? s.category : "uncategorized";
}

export function matches(s: SessionSnapshot, f: SessionFilter): boolean {
  if (f.category !== "all" && categoryOf(s) !== f.category) return false;
  if (f.status !== "all" && statusGroup(s) !== f.status) return false;
  if (f.project === "none" && s.project_id) return false;
  if (f.project && f.project !== "none" && s.project_id !== f.project) return false;
  return true;
}

export function filterSessions(list: SessionSnapshot[], f: SessionFilter): SessionSnapshot[] {
  return list.filter((s) => matches(s, f));
}

/** Per-category counts under the status/project part of the filter. */
export function categoryCounts(list: SessionSnapshot[], f: SessionFilter): Record<SessionCategory | "all", number> {
  const base = list.filter((s) => matches(s, { ...f, category: "all" }));
  const out = { all: base.length, terminal: 0, ai: 0, training: 0, uncategorized: 0 };
  for (const s of base) out[categoryOf(s)]++;
  return out;
}

/**
 * Selection after the user changed the filter: keep it when still visible,
 * otherwise move to the first visible session (or none).
 */
export function selectionAfterFilter(visible: SessionSnapshot[], selected: string | null): string | null {
  if (selected && visible.some((s) => s.id === selected)) return selected;
  return visible[0]?.id ?? null;
}

/**
 * Filter after something else selected a session (navigation from another
 * page): a session must never be hidden by the filter, so a filter that
 * hides it is reset.
 */
export function filterForSelection(list: SessionSnapshot[], f: SessionFilter, selected: string | null): SessionFilter {
  if (!selected) return f;
  const s = list.find((x) => x.id === selected);
  if (!s || matches(s, f)) return f;
  return ALL_FILTER;
}

/**
 * Training sessions: the effective category decides. An explicit (user)
 * category always wins over detection; with an automatic category, sessions
 * detected as training (adapter, training events) are included.
 */
export function isTrainingSession(s: SessionSnapshot): boolean {
  return categoryOf(s) === "training";
}
