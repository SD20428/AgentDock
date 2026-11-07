import { useEffect, useState } from "react";
import { api, errorText } from "../../services/api";
import type { AgentAsset, Placement, PlacementInput, RuntimeId, RuntimeSupport } from "../../types";
import { btn, btnPrimary, Field, input, Msg, RUNTIME_NAME } from "./ui";

interface Props {
  role: "manager" | "worker";
  runtimes: RuntimeSupport[];
  defaultRuntime: RuntimeId;
  /** Edit an existing placement (asset cannot change). */
  existing?: Placement | null;
  /** Preselected library asset (Agents → 프로젝트에 배치). */
  assetId?: string | null;
  submitLabel?: string;
  onSubmit: (p: PlacementInput) => Promise<void>;
  onCancel?: () => void;
}

/**
 * A placement: an agent definition put into a project as manager or worker.
 * Placing does not start anything; runs start from tasks / manager input.
 */
export function PlacementForm({ role, runtimes, defaultRuntime, existing, assetId, submitLabel, onSubmit, onCancel }: Props) {
  const [assets, setAssets] = useState<AgentAsset[]>([]);
  const [tools, setTools] = useState<AgentAsset[]>([]);
  const [source, setSource] = useState<"new" | "library">(assetId || existing?.asset_id ? "library" : "new");
  const [asset, setAsset] = useState(assetId ?? existing?.asset_id ?? "");
  const [name, setName] = useState(existing?.name ?? "");
  const [roleDesc, setRoleDesc] = useState(existing?.role_description ?? "");
  const [instructions, setInstructions] = useState(existing?.instructions ?? "");
  const [runtime, setRuntime] = useState<RuntimeId>(existing?.runtime ?? defaultRuntime);
  const [model, setModel] = useState(existing?.model ?? "");
  const [workPath, setWorkPath] = useState(existing?.work_path ?? "");
  const [allowed, setAllowed] = useState((existing?.allowed_tools ?? []).join("\n"));
  const [mode, setMode] = useState(existing?.permission_mode ?? "");
  const [toolIds, setToolIds] = useState<string[]>(existing?.tool_asset_ids ?? []);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);

  useEffect(() => {
    api.listAssets(undefined, "agent").then(setAssets).catch(() => {});
    api.listAssets(undefined, "tool").then(setTools).catch(() => {});
  }, []);
  const picked = assets.find((a) => a.id === asset) ?? null;
  useEffect(() => {
    // Library definitions bring their intended runtime when it can run.
    if (!existing && picked && (picked.runtime === "claude_code" || picked.runtime === "codex")) setRuntime(picked.runtime);
  }, [picked, existing]);
  const sup = runtimes.find((r) => r.id === runtime);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setMsg(null);
    try {
      const p: PlacementInput = {
        role,
        runtime,
        model,
        work_path: workPath,
        role_description: roleDesc,
        instructions,
        tool_asset_ids: toolIds,
      };
      if (name.trim()) p.name = name.trim();
      if (!existing && source === "library" && asset) p.asset_id = asset;
      if (allowed.trim() || existing) p.allowed_tools = allowed.split(/\n|,/).map((x) => x.trim()).filter(Boolean);
      if (mode) p.permission_mode = mode;
      await onSubmit(p);
    } catch (err) {
      setMsg({ ok: false, text: errorText(err) });
    } finally {
      setBusy(false);
    }
  };

  return (
    <form onSubmit={submit} className="flex flex-col gap-2" data-testid={`placement-form-${role}`}>
      {!existing && (
        <div className="flex gap-3 text-xs text-slate-300">
          <label className="flex items-center gap-1">
            <input type="radio" checked={source === "new"} onChange={() => setSource("new")} /> 새로 설정
          </label>
          <label className="flex items-center gap-1">
            <input type="radio" checked={source === "library"} onChange={() => setSource("library")} /> 보관함 정의 사용
          </label>
        </div>
      )}
      {!existing && source === "library" && (
        <Field label="보관함 정의" hint={picked ? `${picked.support}` : "Agents 보관함의 에이전트 정의. 실행 시점의 내용이 스냅샷으로 기록됩니다."}>
          <select className={input} value={asset} onChange={(e) => setAsset(e.target.value)} name="asset">
            <option value="">선택…</option>
            {assets.map((a) => (
              <option key={a.id} value={a.id}>
                {a.name} · {a.runtime}
              </option>
            ))}
          </select>
        </Field>
      )}
      <div className="grid grid-cols-1 gap-2 md:grid-cols-2">
        <Field label="이름">
          <input className={input} value={name} onChange={(e) => setName(e.target.value)} placeholder={role === "manager" ? "메인 관리 AI" : picked?.name ?? "작업자"} name="name" />
        </Field>
        <Field label="런타임" hint={sup ? `${sup.available ? "" : "⚠ "}${sup.note}${sup.verified ? ` · 검증 범위: ${sup.verified_scope}` : ""}` : undefined}>
          <select className={input} value={runtime} onChange={(e) => (setRuntime(e.target.value as RuntimeId), setMode(""))} name="runtime">
            {runtimes.map((r) => (
              <option key={r.id} value={r.id} disabled={!r.available && r.id !== runtime}>
                {RUNTIME_NAME[r.id] ?? r.label}
                {r.available ? "" : " (설치 필요)"}
                {r.verified ? " · 위임 검증(환경 한정)" : " · 위임 흐름 미검증"}
              </option>
            ))}
          </select>
        </Field>
      </div>
      <Field label="역할">
        <input className={input} value={roleDesc} onChange={(e) => setRoleDesc(e.target.value)} placeholder={role === "manager" ? "목표를 작업으로 나누고 위임·검토" : "예: 백엔드 API 구현"} name="role_description" />
      </Field>
      <Field label="기본 지침" hint={source === "library" && !existing ? "보관함 정의 본문 뒤에 덧붙입니다." : undefined}>
        <textarea className={`${input} min-h-20 font-mono text-xs`} value={instructions} onChange={(e) => setInstructions(e.target.value)} name="instructions" />
      </Field>
      <div className="grid grid-cols-1 gap-2 md:grid-cols-3">
        <Field label="모델 (선택)" hint="런타임이 받는 이름 그대로 (예: sonnet, haiku, o4-mini)">
          <input className={`${input} font-mono`} value={model} onChange={(e) => setModel(e.target.value)} name="model" />
        </Field>
        <Field label="권한 모드" hint={role === "manager" ? "관리 AI 기본: 읽기 전용(dontAsk/read-only)" : "작업자 기본: 파일 수정 허용(acceptEdits/workspace-write)"}>
          <select className={input} value={mode} onChange={(e) => setMode(e.target.value)} name="permission_mode">
            <option value="">기본값</option>
            {(sup?.permission_modes ?? []).map((m) => (
              <option key={m} value={m}>
                {m}
                {m === "bypassPermissions" ? " (모든 권한 — 주의)" : ""}
              </option>
            ))}
          </select>
        </Field>
        <Field label="작업 경로 (선택)" hint="작업 트리 안의 상대 경로">
          <input className={`${input} font-mono`} value={workPath} onChange={(e) => setWorkPath(e.target.value)} placeholder="예: backend" name="work_path" />
        </Field>
      </div>
      {runtime === "claude_code" && (
        <Field label="허용 도구 (Claude Code --allowedTools, 줄마다 하나)" hint="비우면 역할 기본값. AgentDock 위임 도구(mcp__agentdock)는 항상 포함됩니다.">
          <textarea className={`${input} min-h-14 font-mono text-xs`} value={allowed} onChange={(e) => setAllowed(e.target.value)} placeholder={role === "manager" ? "Read\nGlob\nGrep" : "Read\nGlob\nGrep\nEdit\nWrite\nBash"} name="allowed_tools" />
        </Field>
      )}
      {tools.length > 0 && (
        <Field label="연결할 도구 (MCP 서버 자산)" hint="도구는 에이전트로 실행되지 않고 이 배치의 실행에 MCP 서버로 연결됩니다 (mcpServers JSON 형식).">
          <div className="flex flex-wrap gap-2">
            {tools.map((t) => (
              <label key={t.id} className="flex items-center gap-1 text-xs text-slate-300" title={t.support}>
                <input type="checkbox" checked={toolIds.includes(t.id)} onChange={(e) => setToolIds((ids) => (e.target.checked ? [...ids, t.id] : ids.filter((x) => x !== t.id)))} />
                {t.name}
                {t.format !== "mcp_json" && <span className="text-amber-400"> (형식 미지원)</span>}
              </label>
            ))}
          </div>
        </Field>
      )}
      <Msg m={msg} />
      <div className="flex gap-2">
        <button type="submit" className={btnPrimary} disabled={busy || (source === "library" && !existing && !asset)}>
          {submitLabel ?? (existing ? "저장" : role === "manager" ? "관리 AI 지정" : "작업자 배치")}
        </button>
        {onCancel && (
          <button type="button" className={btn} onClick={onCancel}>
            취소
          </button>
        )}
      </div>
    </form>
  );
}
