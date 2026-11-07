import { useEffect, useRef, useState } from "react";
import { api, errorText } from "../services/api";
import type { FsCheck, FsEntry, FsListing, FsLoc, FsSearch, ProjectInfo, SavedPaths, WslStatus } from "../types";

const input = "rounded-md border border-slate-700 bg-slate-950 px-2 py-1 text-sm text-slate-100";
const btnSm = "shrink-0 whitespace-nowrap rounded border border-slate-700 px-2 py-0.5 text-xs text-slate-300 hover:bg-slate-800 disabled:opacity-40";

export interface PickedPath {
  env: "host" | "wsl";
  distro: string | null;
  path: string;
  check: FsCheck | null;
}

const isWindows = typeof navigator !== "undefined" && /Windows/i.test(navigator.userAgent);
const inTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

/** `\\wsl.localhost\Distro\home\me` / `\\wsl$\Distro\…` → the distro and Linux path. */
export function parseWslUnc(p: string): { distro: string; path: string } | null {
  const m = /^\\\\wsl(?:\.localhost|\$)\\([^\\]+)(\\.*)?$/i.exec(p.trim());
  if (!m) return null;
  return { distro: m[1], path: (m[2] ?? "\\").replace(/\\/g, "/") };
}

/**
 * "찾기" button + picker for a folder or file: the OS dialog for host paths
 * (Windows GUI), an in-app browser for host and WSL (which the OS dialog
 * cannot browse reliably), recent / favourite / project locations and a
 * bounded name search. Selecting never runs, writes or installs anything.
 */
export function PathPicker({
  mode,
  value,
  env: env0,
  distro: distro0,
  exts = [],
  wsl,
  projects = [],
  onPick,
  label = mode === "dir" ? "폴더 찾기" : "파일 찾기",
}: {
  mode: "dir" | "file";
  value: string;
  env?: "host" | "wsl";
  distro?: string | null;
  exts?: string[];
  wsl?: WslStatus | null;
  projects?: ProjectInfo[];
  onPick: (p: PickedPath) => void;
  label?: string;
}) {
  const [open, setOpen] = useState(false);
  const [wslInfo, setWslInfo] = useState<WslStatus | null>(wsl ?? null);
  const [loc, setLoc] = useState<FsLoc>({ env: env0 ?? "host", distro: distro0 ?? null, path: value });
  const [listing, setListing] = useState<FsListing | null>(null);
  const [roots, setRoots] = useState<Array<{ label: string; path: string }>>([]);
  const [saved, setSaved] = useState<SavedPaths | null>(null);
  const [query, setQuery] = useState("");
  const [search, setSearch] = useState<FsSearch | null>(null);
  const [searching, setSearching] = useState(false);
  const [selected, setSelected] = useState<FsEntry | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [hidden, setHidden] = useState(false);
  const searchSeq = useRef(0);

  const go = (l: FsLoc) => {
    setErr(null);
    setSelected(null);
    setSearch(null);
    api
      .fsList(l, mode === "file", exts)
      .then((x) => (setListing(x), setLoc(l)))
      .catch((e) => setErr(errorText(e)));
  };

  useEffect(() => {
    if (!open) return;
    if (!wslInfo) api.wslStatus().then(setWslInfo).catch(() => {});
    api.pathsGet().then(setSaved).catch(() => {});
    // Start where the field points (a WSL share path opens in its distro).
    const unc = parseWslUnc(value);
    const start: FsLoc = unc ? { env: "wsl", distro: unc.distro, path: unc.path } : { env: env0 ?? "host", distro: distro0 ?? null, path: value };
    if (start.path.trim()) go(start);
    else setLoc(start);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);
  useEffect(() => {
    if (!open) return;
    api.fsRoots(loc.env, loc.distro).then(setRoots).catch(() => setRoots([]));
  }, [open, loc.env, loc.distro]);

  const finish = async (path: string, kind: "dir" | "file", base: FsLoc = loc) => {
    const l: FsLoc = { ...base, path };
    let check: FsCheck | null = null;
    try {
      check = await api.fsCheck(l);
    } catch {
      check = null;
    }
    if (check && !check.exists) return setErr("경로가 없습니다");
    if (check && !check.readable) return setErr("접근 권한이 없습니다");
    if (check && mode === "dir" && check.kind !== "dir") return setErr("폴더를 선택하세요");
    if (check && mode === "file" && check.kind !== "file") return setErr("파일을 선택하세요");
    api.pathsTouch(l, kind).catch(() => {});
    onPick({ env: l.env, distro: l.distro, path: l.path, check });
    setOpen(false);
  };

  const nativeDialog = async () => {
    try {
      const { open: dlg } = await import("@tauri-apps/plugin-dialog");
      const r = await dlg({
        directory: mode === "dir",
        multiple: false,
        defaultPath: value || undefined,
        filters: mode === "file" && exts.length ? [{ name: exts.join(", "), extensions: exts }] : undefined,
      });
      if (typeof r !== "string") return; // cancelled: keep the current value
      const unc = parseWslUnc(r);
      const l: FsLoc = unc ? { env: "wsl", distro: unc.distro, path: unc.path } : { env: "host", distro: null, path: r };
      const check = await api.fsCheck(l).catch(() => null);
      api.pathsTouch(l, mode).catch(() => {});
      onPick({ env: l.env, distro: l.distro, path: l.path, check });
    } catch (e) {
      setErr(errorText(e));
      setOpen(true);
    }
  };

  const runSearch = () => {
    const n = ++searchSeq.current;
    setSearching(true);
    setSearch(null);
    api
      .fsSearch(loc, query, mode === "file")
      .then((r) => n === searchSeq.current && setSearch(r))
      .catch((e) => n === searchSeq.current && setErr(errorText(e)))
      .finally(() => n === searchSeq.current && setSearching(false));
  };

  const fav = (on: boolean) => api.pathsFavorite({ ...loc }, "dir", on).then(setSaved).catch(() => {});
  const isFav = saved?.favorites.some((f) => f.loc.env === loc.env && f.loc.distro === loc.distro && f.loc.path === loc.path) ?? false;
  const shown = (listing?.entries ?? []).filter((e) => hidden || !e.hidden);
  const isDir = (e: FsEntry) => e.kind === "dir" || e.kind === "symlink_dir";
  const savedRow = (s: { loc: FsLoc; kind: string }, i: number) => (
    <button
      key={i}
      type="button"
      className="block w-full truncate text-left font-mono text-[11px] text-slate-300 hover:text-white"
      onClick={() => (s.kind === "file" && mode === "file" ? finish(s.loc.path, "file", s.loc) : go(s.loc))}
      title={s.loc.path}
    >
      {s.loc.env === "wsl" ? `[${s.loc.distro}] ` : ""}
      {s.loc.path}
    </button>
  );

  return (
    <span className="inline-flex gap-1">
      {inTauri && isWindows && (
        <button type="button" className={btnSm} onClick={nativeDialog} title="Windows 선택 창 (WSL 내부는 '앱에서 찾기' 권장)">
          {label}
        </button>
      )}
      <button type="button" className={btnSm} onClick={() => setOpen(true)} data-action="path-picker">
        {inTauri && isWindows ? "앱에서 찾기" : label}
      </button>
      {open && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4" role="dialog" aria-label={label} onClick={() => setOpen(false)}>
          <div className="flex max-h-[85vh] w-full max-w-3xl flex-col gap-2 rounded-xl border border-slate-700 bg-slate-900 p-3 text-sm" onClick={(e) => e.stopPropagation()}>
            <div className="flex flex-wrap items-center gap-2">
              <b className="text-slate-100">{label}</b>
              <select
                className={input}
                value={loc.env === "wsl" ? `wsl:${loc.distro ?? ""}` : "host"}
                onChange={(e) => {
                  const v = e.target.value;
                  const l: FsLoc = v === "host" ? { env: "host", distro: null, path: "" } : { env: "wsl", distro: v.slice(4), path: "/home" };
                  setLoc(l);
                  setListing(null);
                  if (l.env === "wsl") go(l);
                }}
                aria-label="환경"
              >
                <option value="host">{isWindows ? "Windows" : "이 컴퓨터"}</option>
                {(wslInfo?.distros ?? []).map((d) => (
                  <option key={d} value={`wsl:${d}`}>
                    WSL · {d}
                    {d === wslInfo?.default_distro ? " (기본)" : ""}
                  </option>
                ))}
              </select>
              <input
                className={`${input} min-w-0 flex-1 font-mono text-xs`}
                value={loc.path}
                onChange={(e) => setLoc({ ...loc, path: e.target.value })}
                onKeyDown={(e) => e.key === "Enter" && go(loc)}
                aria-label="경로"
              />
              <button type="button" className={btnSm} onClick={() => go(loc)}>
                이동
              </button>
              <button type="button" className={btnSm} disabled={!listing?.parent} onClick={() => listing?.parent && go({ ...loc, path: listing.parent })}>
                ↑ 상위
              </button>
              <button type="button" className={btnSm} disabled={!listing} onClick={() => fav(!isFav)} title="즐겨찾기">
                {isFav ? "★" : "☆"}
              </button>
            </div>
            <div className="grid min-h-0 flex-1 grid-cols-[12rem_1fr] gap-2">
              <div className="flex min-h-0 flex-col gap-2 overflow-auto text-xs">
                <div>
                  <div className="text-slate-500">시작 위치</div>
                  {roots.map((r) => (
                    <button key={r.path} type="button" className="block w-full truncate text-left text-slate-300 hover:text-white" onClick={() => go({ ...loc, path: r.path })}>
                      {r.label}
                    </button>
                  ))}
                </div>
                {(saved?.favorites.length ?? 0) > 0 && (
                  <div>
                    <div className="text-slate-500">즐겨찾기</div>
                    {saved!.favorites.map(savedRow)}
                  </div>
                )}
                {(saved?.recent.length ?? 0) > 0 && (
                  <div>
                    <div className="text-slate-500">최근</div>
                    {saved!.recent.slice(0, 8).map(savedRow)}
                  </div>
                )}
                {projects.length > 0 && (
                  <div>
                    <div className="text-slate-500">등록된 프로젝트</div>
                    {projects.map((p, i) =>
                      savedRow({ loc: { env: p.environment === "wsl" ? "wsl" : "host", distro: p.wsl_distro, path: p.path }, kind: "dir" }, 1000 + i),
                    )}
                  </div>
                )}
              </div>
              <div className="flex min-h-0 flex-col gap-1">
                <div className="flex items-center gap-1">
                  <input className={`${input} flex-1 text-xs`} value={query} onChange={(e) => setQuery(e.target.value)} onKeyDown={(e) => e.key === "Enter" && query.trim().length >= 2 && runSearch()} placeholder="이 폴더 아래에서 이름 검색 (2자 이상)" aria-label="이름 검색" />
                  <button type="button" className={btnSm} disabled={query.trim().length < 2 || !listing || searching} onClick={runSearch}>
                    {searching ? "검색 중…" : "검색"}
                  </button>
                  {searching && (
                    <button type="button" className={btnSm} onClick={() => (searchSeq.current++, setSearching(false))}>
                      취소
                    </button>
                  )}
                  <label className="flex items-center gap-1 text-[11px] text-slate-500">
                    <input type="checkbox" checked={hidden} onChange={(e) => setHidden(e.target.checked)} /> 숨김
                  </label>
                </div>
                {search && (
                  <div className="text-[11px] text-slate-500">
                    {search.results.length}개 · {search.scanned.toLocaleString()}개 항목 확인
                    {search.stopped_by === "results" ? " · 결과 한도에서 멈춤" : search.stopped_by === "time" ? " · 시간 한도에서 멈춤" : search.stopped_by === "entries" ? " · 항목 한도에서 멈춤" : " · 전체 확인"} · 제외: {search.skipped_dirs.join(", ")}
                  </div>
                )}
                <ul className="min-h-40 flex-1 overflow-auto rounded border border-slate-800 bg-slate-950/60 font-mono text-xs" data-testid="path-list">
                  {!listing && !search && <li className="p-2 text-slate-500">경로를 입력하거나 시작 위치를 고르세요.</li>}
                  {(search ? search.results : shown).map((e) => (
                    <li key={e.path}>
                      <button
                        type="button"
                        className={`flex w-full items-center gap-2 px-2 py-0.5 text-left hover:bg-slate-800 ${selected?.path === e.path ? "bg-slate-800" : ""}`}
                        onClick={() => setSelected(e)}
                        onDoubleClick={() => (isDir(e) ? go({ ...loc, path: e.path }) : mode === "file" && finish(e.path, "file"))}
                        title={e.path}
                      >
                        <span className="w-4 text-slate-500">{isDir(e) ? "📁" : "·"}</span>
                        <span className="truncate text-slate-200">{search ? e.path : e.name}</span>
                        {e.kind.startsWith("symlink") && <span className="text-[10px] text-violet-300">링크</span>}
                        {e.size != null && <span className="ml-auto text-[10px] text-slate-500">{e.size.toLocaleString()} B</span>}
                      </button>
                    </li>
                  ))}
                  {listing?.truncated && !search && <li className="p-1 text-[11px] text-amber-300">항목이 많아 일부만 표시합니다 — 검색을 쓰세요.</li>}
                </ul>
              </div>
            </div>
            {err && <div className="text-xs text-rose-300" role="alert">{err}</div>}
            <div className="flex items-center gap-2">
              <span className="min-w-0 flex-1 truncate font-mono text-[11px] text-slate-400">
                {loc.env === "wsl" ? `WSL ${loc.distro}: ` : ""}
                {selected?.path ?? loc.path}
              </span>
              <button type="button" className={btnSm} onClick={() => setOpen(false)}>
                취소
              </button>
              {mode === "dir" ? (
                <button
                  type="button"
                  className="rounded-md bg-sky-600 px-3 py-1 text-sm text-white hover:bg-sky-500 disabled:opacity-40"
                  disabled={!listing && !selected}
                  onClick={() => finish(selected && isDir(selected) ? selected.path : loc.path, "dir")}
                >
                  {selected && isDir(selected) ? "선택한 폴더 사용" : "이 폴더 사용"}
                </button>
              ) : (
                <button type="button" className="rounded-md bg-sky-600 px-3 py-1 text-sm text-white hover:bg-sky-500 disabled:opacity-40" disabled={!selected || isDir(selected)} onClick={() => selected && finish(selected.path, "file")}>
                  이 파일 사용
                </button>
              )}
            </div>
          </div>
        </div>
      )}
    </span>
  );
}
