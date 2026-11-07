import { useEffect, useState } from "react";
import { api, errorText } from "../../services/api";
import type { CloneJob, CreateProjectInput, PlacementInput, RuntimeId, RuntimeSupport, WslStatus } from "../../types";
import { parseWslUnc, PathPicker } from "../PathPicker";
import { PlacementForm } from "./PlacementForm";
import { btn, btnPrimary, Field, input, Msg, RUNTIME_NAME } from "./ui";

type RepoMode = CreateProjectInput["repo_mode"];

const MODES: Array<{ id: RepoMode; label: string; hint: string }> = [
  { id: "existing", label: "기존 로컬 저장소 연결", hint: "이미 Git 저장소인 폴더를 연결합니다." },
  { id: "clone", label: "원격 URL에서 clone", hint: "비어 있거나 없는 폴더에만 clone합니다 (기존 파일을 덮어쓰지 않음). 인증은 Git credential helper/SSH 설정을 사용합니다." },
  { id: "init", label: "새 폴더에 git init", hint: "선택한 폴더(없으면 생성)를 새 저장소로 초기화합니다." },
  { id: "none", label: "Git 없이", hint: "나중에 프로젝트 화면에서 Git을 연결할 수 있습니다. 작업은 공유 폴더에서 직렬로 실행됩니다." },
];

export function CreateProjectForm({ wsl, runtimes, onCreated, onCancel }: { wsl: WslStatus | null; runtimes: RuntimeSupport[]; onCreated: (projectId: string) => void; onCancel: () => void }) {
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [path, setPath] = useState("");
  const [env, setEnv] = useState<"windows" | "wsl">("windows");
  const [distro, setDistro] = useState("");
  const [mode, setMode] = useState<RepoMode>("existing");
  const [url, setUrl] = useState("");
  const [branch, setBranch] = useState("main");
  const [runtime, setRuntime] = useState<RuntimeId>("claude_code");
  const [model, setModel] = useState("");
  const [withManager, setWithManager] = useState(true);
  const [manager, setManager] = useState<PlacementInput | null>(null);
  const [job, setJob] = useState<CloneJob | null>(null);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!job || job.status !== "running") return;
    const t = setInterval(() => {
      api
        .cloneJob(job.id)
        .then((j) => {
          setJob(j);
          if (j.status === "completed" && j.project_id) onCreated(j.project_id);
        })
        .catch(() => {});
    }, 700);
    return () => clearInterval(t);
  }, [job, onCreated]);

  const submit = async (managerInput: PlacementInput | null) => {
    setBusy(true);
    setMsg(null);
    try {
      const r = await api.createProject({
        name,
        description,
        path,
        environment: env,
        wsl_distro: env === "wsl" ? distro || wsl?.default_distro || null : null,
        repo_mode: mode,
        remote_url: mode === "clone" ? url : null,
        branch: mode === "init" ? branch : null,
        default_runtime: runtime,
        default_model: model || null,
        manager: managerInput,
      });
      if (r.clone_job) setJob(r.clone_job);
      else if (r.project) onCreated(r.project.id);
    } catch (e) {
      setMsg({ ok: false, text: errorText(e) });
    } finally {
      setBusy(false);
    }
  };

  if (job) {
    return (
      <div className="flex flex-col gap-3 rounded-xl border border-slate-800 bg-slate-900/60 p-4" data-testid="clone-job">
        <h2 className="text-sm font-semibold text-slate-200">clone {job.status === "running" ? "진행 중" : job.status === "completed" ? "완료" : job.status === "cancelled" ? "취소됨" : "실패"}</h2>
        <div className="font-mono text-xs text-slate-400">
          {job.url} → {job.target}
        </div>
        <div className="font-mono text-xs text-slate-300">{job.progress}</div>
        {job.error && <Msg m={{ ok: false, text: job.error }} />}
        <div className="flex gap-2">
          {job.status === "running" ? (
            <button type="button" className={btn} onClick={() => api.cancelClone(job.id).catch(() => {})}>
              clone 취소
            </button>
          ) : (
            <button type="button" className={btn} onClick={() => setJob(null)}>
              돌아가기
            </button>
          )}
        </div>
      </div>
    );
  }

  const ready = name.trim() && path.trim() && (mode !== "clone" || url.trim());
  return (
    <div className="flex flex-col gap-3 rounded-xl border border-slate-800 bg-slate-900/60 p-4" data-testid="project-form">
      <h2 className="text-sm font-semibold text-slate-200">새 프로젝트</h2>
      <div className="grid grid-cols-1 gap-2 md:grid-cols-2">
        <Field label="이름">
          <input className={input} value={name} onChange={(e) => setName(e.target.value)} name="name" placeholder="예: 서비스 개발" />
        </Field>
        <Field label="설명">
          <input className={input} value={description} onChange={(e) => setDescription(e.target.value)} name="description" />
        </Field>
      </div>
      {/^\//.test(path.trim()) && env === "windows" && /Windows/i.test(navigator.userAgent) && (wsl?.distros.length ?? 0) > 0 && (
        <div className="rounded border border-amber-800 bg-amber-950/20 px-2 py-1 text-xs text-amber-200" role="status">
          WSL 경로로 보입니다. 같은 경로가 여러 배포판에 있을 수 있어 자동으로 정하지 않습니다 — 배포판을 고르세요:{" "}
          {wsl!.distros.map((d) => (
            <button key={d} type="button" className="mx-0.5 rounded border border-amber-700 px-1.5 hover:bg-amber-900/40" onClick={() => (setEnv("wsl"), setDistro(d))}>
              {d}
              {d === wsl!.default_distro ? " (기본)" : ""}
            </button>
          ))}
        </div>
      )}
      <div className="grid grid-cols-1 gap-2 md:grid-cols-[2fr_auto_auto]">
        <Field label={mode === "clone" ? "clone 대상 폴더 (없거나 비어 있어야 함)" : "작업 폴더"}>
          <span className="flex gap-1">
            <input
              className={`${input} font-mono`}
              value={path}
              onChange={(e) => setPath(e.target.value)}
              onBlur={() => {
                // A WSL share path names its distro: use it as the environment.
                const unc = parseWslUnc(path);
                if (unc) {
                  setPath(unc.path);
                  setEnv("wsl");
                  setDistro(unc.distro);
                }
              }}
              name="path"
              placeholder="C:\work\app 또는 /home/me/app"
            />
            <PathPicker
              mode="dir"
              value={path}
              env={env === "wsl" ? "wsl" : "host"}
              distro={env === "wsl" ? distro || null : null}
              wsl={wsl}
              onPick={(x) => {
                setPath(x.path);
                setEnv(x.env === "wsl" ? "wsl" : "windows");
                if (x.env === "wsl" && x.distro) setDistro(x.distro);
                if (x.check?.git_root && mode !== "clone") setMode("existing");
              }}
            />
          </span>
        </Field>
        <Field label="환경">
          <select className={input} value={env} onChange={(e) => setEnv(e.target.value as "windows" | "wsl")} name="environment">
            <option value="windows">Windows (호스트 경로)</option>
            <option value="wsl" disabled={!wsl?.installed || wsl.distros.length === 0}>
              WSL{wsl && (!wsl.installed || wsl.distros.length === 0) ? " (사용 불가)" : ""}
            </option>
          </select>
        </Field>
        {env === "wsl" ? (
          <Field label="배포판">
            <select className={input} value={distro} onChange={(e) => setDistro(e.target.value)}>
              {wsl?.distros.map((d) => (
                <option key={d} value={d}>
                  {d}
                </option>
              ))}
            </select>
          </Field>
        ) : (
          <span />
        )}
      </div>
      {env === "wsl" && <div className="text-[11px] text-amber-300">WSL 내부 경로(/home/…) 프로젝트는 등록·관찰만 지원합니다. Git 조작과 AI 실행은 Windows 경로에서 지원됩니다 (\\wsl$\… 경로에서의 AI 실행은 미검증).</div>}
      <fieldset className="flex flex-col gap-1">
        <legend className="mb-1 text-xs text-slate-400">저장소 연결</legend>
        {MODES.map((m) => (
          <label key={m.id} className="flex items-start gap-2 text-sm text-slate-300">
            <input type="radio" name="repo_mode" checked={mode === m.id} onChange={() => setMode(m.id)} className="mt-1" />
            <span>
              {m.label}
              <span className="block text-[11px] text-slate-500">{m.hint}</span>
            </span>
          </label>
        ))}
      </fieldset>
      {mode === "clone" && (
        <Field label="원격 URL" hint="https://, ssh://, git@host:path 또는 로컬 절대 경로. URL에 토큰·비밀번호를 넣지 마세요.">
          <input className={`${input} font-mono`} value={url} onChange={(e) => setUrl(e.target.value)} name="remote_url" />
        </Field>
      )}
      {mode === "init" && (
        <Field label="초기 브랜치">
          <input className={`${input} font-mono`} value={branch} onChange={(e) => setBranch(e.target.value)} name="branch" />
        </Field>
      )}
      <div className="grid grid-cols-1 gap-2 md:grid-cols-2">
        <Field label="기본 런타임" hint={runtimes.find((r) => r.id === runtime)?.note}>
          <select className={input} value={runtime} onChange={(e) => setRuntime(e.target.value as RuntimeId)} name="default_runtime">
            {runtimes.map((r) => (
              <option key={r.id} value={r.id}>
                {RUNTIME_NAME[r.id] ?? r.label}
                {r.available ? "" : " (설치 필요)"}
              </option>
            ))}
          </select>
        </Field>
        <Field label="기본 모델 (선택)">
          <input className={`${input} font-mono`} value={model} onChange={(e) => setModel(e.target.value)} name="default_model" />
        </Field>
      </div>
      <label className="flex items-center gap-2 text-sm text-slate-300">
        <input type="checkbox" checked={withManager} onChange={(e) => setWithManager(e.target.checked)} /> 메인 관리 AI 지정 (나중에 지정·교체 가능)
      </label>
      {withManager && (
        <div className="rounded-lg border border-slate-800 p-3">
          <PlacementForm
            role="manager"
            runtimes={runtimes}
            defaultRuntime={runtime}
            submitLabel="프로젝트 만들기"
            onSubmit={async (p) => {
              setManager(p);
              if (!ready) throw new Error("이름과 폴더(clone은 URL)를 입력하세요");
              await submit(p);
            }}
            onCancel={onCancel}
          />
        </div>
      )}
      <Msg m={msg} />
      {!withManager && (
        <div className="flex gap-2">
          <button type="button" className={btnPrimary} disabled={!ready || busy} onClick={() => submit(manager && withManager ? manager : null)}>
            프로젝트 만들기
          </button>
          <button type="button" className={btn} onClick={onCancel}>
            취소
          </button>
        </div>
      )}
      <p className="text-[11px] text-slate-500">프로젝트를 만들거나 화면을 열어도 AI 프로세스는 시작되지 않습니다. 관리 AI는 목표를 보낼 때 실행됩니다.</p>
    </div>
  );
}
