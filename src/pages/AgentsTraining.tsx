import { useEffect, useState } from "react";
import { AgentTimeline, SubagentTree, TrainingPanel } from "../components/AgentViews";
import { SessionCard } from "../components/SessionCard";
import { api } from "../services/api";
import { useApp } from "../stores/AppStore";
import type { HookStatus } from "../types";

export function Agents() {
  const { sessions, navigate } = useApp();
  const agents = sessions.filter((s) => s.agent === "claude_code" || s.agent === "codex");
  const [selected, setSelected] = useState<string | null>(null);
  const [hooks, setHooks] = useState<HookStatus | null>(null);
  useEffect(() => {
    api.claudeHooksStatus().then(setHooks).catch(() => {});
  }, []);
  const current = agents.find((a) => a.id === selected) ?? agents[0] ?? null;
  const hooksOk = hooks && hooks.installed_events.length > 0 && !hooks.outdated;

  return (
    <div className="flex flex-col gap-5">
      <div className="flex flex-wrap items-center gap-3 rounded-xl border border-slate-800 bg-slate-900/60 px-4 py-3 text-sm" data-hooks-state={hooksOk ? "installed" : "missing"}>
        <span className="font-medium text-slate-200">Claude Code Hooks</span>
        {hooks?.error ? (
          <span className="text-rose-300">{hooks.error}</span>
        ) : hooksOk ? (
          <span className="text-emerald-300">연결됨 ({hooks.installed_events.length}개 이벤트)</span>
        ) : (
          <span className="text-amber-300">{hooks?.outdated ? "실행 파일 경로가 바뀌어 다시 설치가 필요합니다" : "설치되지 않음"}</span>
        )}
        <button type="button" onClick={() => navigate("settings")} className="ml-auto rounded-md border border-slate-700 px-3 py-1 text-xs text-slate-300 hover:bg-slate-800">
          연동 설정
        </button>
        <span className="w-full text-xs text-slate-500">
          Codex는 세션 생성 시 모드 "Codex — codex exec --json"을 선택하면 JSONL 이벤트로 수집합니다. 이벤트 없이 에이전트·서브에이전트를 추정하지 않습니다.
        </span>
      </div>

      {agents.length === 0 ? (
        <div className="rounded-xl border border-dashed border-slate-800 p-8 text-center text-sm text-slate-500">관찰된 AI 에이전트 세션이 없습니다.</div>
      ) : (
        <div className="grid min-h-0 grid-cols-1 gap-4 xl:grid-cols-[380px_minmax(0,1fr)]">
          <div className="flex flex-col gap-2" data-agent-list>
            {agents.map((s) => (
              <SessionCard key={s.id} s={s} selected={current?.id === s.id} onOpen={() => setSelected(s.id)} />
            ))}
          </div>
          {current && (
            <div className="flex flex-col gap-4 rounded-xl border border-slate-800 bg-slate-900 p-4" data-agent-detail={current.id}>
              <div className="flex items-center justify-between">
                <h2 className="font-semibold text-slate-100">{current.name}</h2>
                <button type="button" onClick={() => navigate("sessions", current.id)} className="text-xs text-sky-400 hover:underline">
                  세션 상세 →
                </button>
              </div>
              <div className="text-xs text-slate-500">
                {current.kind === "observed" ? "Observed Session — 이벤트로만 관찰 (읽기 전용)" : "Managed Session — AgentDock이 실행"} · 세션 ID {current.id}
                {current.cwd && ` · ${current.cwd}`}
              </div>
              <section>
                <h3 className="mb-2 text-sm font-semibold text-slate-300">서브에이전트</h3>
                <SubagentTree s={current} />
              </section>
              <section>
                <h3 className="mb-2 text-sm font-semibold text-slate-300">작업 이벤트 타임라인</h3>
                <AgentTimeline s={current} />
              </section>
            </div>
          )}
        </div>
      )}
    </div>
  );
}

export function Training() {
  const { sessions } = useApp();
  const runs = sessions.filter((s) => s.agent === "training" || s.training);
  const [selected, setSelected] = useState<string | null>(null);
  const current = runs.find((r) => r.id === selected) ?? runs[0] ?? null;
  return (
    <div className="flex flex-col gap-4">
      <p className="text-sm text-slate-400">
        세션 생성 시 모드 "학습 — Training JSONL / CSV 로그 / TensorBoard"를 선택하고 필요하면 로그 파일(또는 TensorBoard 로그 폴더)을 지정하면 Epoch/Step 진행률, Loss, Accuracy를 표시합니다. 진행률은 보고된 카운터(epoch/total_epochs, step/total_steps)로만 계산하며, 로그가 없거나 전체 수가 없으면 표시하지 않습니다. 예제:
        <code className="ml-1 text-slate-300">py examples/train_demo.py --epochs 50</code>,
        <code className="ml-1 text-slate-300">py examples/train_log_demo.py --format csv --log runs\train.csv</code>,
        <code className="ml-1 text-slate-300">py examples/train_log_demo.py --format tensorboard --log runs\tb</code>
      </p>
      {runs.length === 0 ? (
        <div className="rounded-xl border border-dashed border-slate-800 p-8 text-center text-sm text-slate-500">학습 세션이 없습니다.</div>
      ) : (
        <div className="grid grid-cols-1 gap-4 xl:grid-cols-[360px_minmax(0,1fr)]">
          <div className="flex flex-col gap-2" data-training-list>
            {runs.map((s) => (
              <SessionCard key={s.id} s={s} selected={current?.id === s.id} onOpen={() => setSelected(s.id)} />
            ))}
          </div>
          {current && (
            <div className="rounded-xl border border-slate-800 bg-slate-900 p-4">
              <h2 className="mb-3 font-semibold text-slate-100">{current.name}</h2>
              <TrainingPanel s={current} />
            </div>
          )}
        </div>
      )}
    </div>
  );
}
