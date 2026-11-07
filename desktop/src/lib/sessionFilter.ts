import type { SessionCategory, SessionNotes, SessionSnapshot, SessionState } from "../types";
import { attentionOf } from "./attention";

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

export type PeriodFilter = "all" | "24h" | "7d" | "30d";
export const PERIOD_LABEL: Record<PeriodFilter, string> = { all: "전체 기간", "24h": "최근 24시간", "7d": "최근 7일", "30d": "최근 30일" };
const PERIOD_MS: Record<PeriodFilter, number> = { all: Infinity, "24h": 864e5, "7d": 7 * 864e5, "30d": 30 * 864e5 };

export interface SessionFilter {
  category: SessionCategory | "all";
  status: StatusFilter;
  /** "" = all projects, "none" = sessions without a project. */
  project: string;
  /** Only sessions that need attention (approval / input / failed / check). */
  attention: boolean;
  period: PeriodFilter;
  /** Name, command, folder, last activity, notes (goal, memo, criteria, tags). */
  text: string;
  /** Archived sessions are hidden unless this is set. */
  archived: boolean;
}

export const ALL_FILTER: SessionFilter = { category: "all", status: "all", project: "", attention: false, period: "all", text: "", archived: false };

/** Data the filter needs besides the snapshot. */
export interface FilterContext {
  notes: Record<string, SessionNotes>;
  now: number;
  stallSecs: number;
}
export const EMPTY_CONTEXT: FilterContext = { notes: {}, now: 0, stallSecs: 900 };

function textOf(s: SessionSnapshot, n: SessionNotes | undefined): string {
  return [s.name, s.command, s.cwd, s.last_activity, s.state_reason, n?.goal, n?.memo, n?.success_criteria, n?.verify_command, ...(n?.tags ?? []).map((t) => `#${t}`)]
    .filter(Boolean)
    .join("\n")
    .toLowerCase();
}

/** Category of a snapshot; older snapshots without one count as uncategorized. */
export function categoryOf(s: Pick<SessionSnapshot, "category">): SessionCategory {
  return s.category && s.category in CATEGORY_LABEL ? s.category : "uncategorized";
}

export function matches(s: SessionSnapshot, f: SessionFilter, ctx: FilterContext = EMPTY_CONTEXT): boolean {
  const n = ctx.notes[s.id];
  if (!f.archived && n?.archived) return false;
  if (f.attention && !attentionOf(s, ctx.now, ctx.stallSecs)) return false;
  if (f.period !== "all" && ctx.now - Date.parse(s.started_at ?? s.created_at) > PERIOD_MS[f.period]) return false;
  const q = f.text.trim().toLowerCase();
  if (q && !q.split(/\s+/).every((w) => textOf(s, n).includes(w))) return false;
  if (f.category !== "all" && categoryOf(s) !== f.category) return false;
  if (f.status !== "all" && statusGroup(s) !== f.status) return false;
  if (f.project === "none" && s.project_id) return false;
  if (f.project && f.project !== "none" && s.project_id !== f.project) return false;
  return true;
}

export function filterSessions(list: SessionSnapshot[], f: SessionFilter, ctx: FilterContext = EMPTY_CONTEXT): SessionSnapshot[] {
  return list.filter((s) => matches(s, f, ctx));
}

/** Per-category counts under the status/project part of the filter. */
export function categoryCounts(list: SessionSnapshot[], f: SessionFilter, ctx: FilterContext = EMPTY_CONTEXT): Record<SessionCategory | "all", number> {
  const base = list.filter((s) => matches(s, { ...f, category: "all" }, ctx));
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
export function filterForSelection(list: SessionSnapshot[], f: SessionFilter, selected: string | null, ctx: FilterContext = EMPTY_CONTEXT): SessionFilter {
  if (!selected) return f;
  const s = list.find((x) => x.id === selected);
  if (!s || matches(s, f, ctx)) return f;
  // Show it: drop the filter, and include archived sessions if it is archived.
  return { ...ALL_FILTER, archived: !!ctx.notes[s.id]?.archived };
}

/**
 * Training sessions: the effective category decides. An explicit (user)
 * category always wins over detection; with an automatic category, sessions
 * detected as training (adapter, training events) are included.
 */
export function isTrainingSession(s: SessionSnapshot): boolean {
  return categoryOf(s) === "training";
}
