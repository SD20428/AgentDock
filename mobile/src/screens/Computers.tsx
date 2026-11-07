// M-01 연결할 컴퓨터 등록 / 목록 / 연결 해제
import { useEffect, useRef, useState } from "react";
import { useNav } from "../App";
import { ApiError, RemoteClient, describeError } from "../api/client";
import type { ServerInfo } from "../api/contract";
import { normalizeCode, parsePairingLink, type PairingTarget } from "../api/pairing";
import { relTime } from "../components/ui";
import { mockComputer, type ComputerRecord } from "../state/store";
import { useAppState, useAppStore } from "../state/useStore";

export function ComputersScreen() {
  const computers = useAppState((s) => s.computers);
  const [adding, setAdding] = useState(computers.length === 0);
  const insecure = typeof window !== "undefined" && !window.isSecureContext;
  return (
    <>
      {insecure && (
        <div className="card small" style={{ borderColor: "var(--bad)" }}>
          HTTPS가 아닌 주소로 앱을 열었습니다. 이 상태에서는 인증 정보를 암호화해 저장할 수 없어 앱을 닫으면 등록이 사라지고, 카메라(QR)도 사용할 수 없습니다.
        </div>
      )}
      {computers.length > 0 && (
        <>
          <h2>등록된 컴퓨터</h2>
          <p className="small muted">첫 버전은 한 번에 한 컴퓨터만 선택해 조작합니다.</p>
          {computers.map((c) => (
            <ComputerCard key={c.id} rec={c} />
          ))}
        </>
      )}
      {adding ? <Register onDone={() => setAdding(false)} /> : (
        <button className="btn block" onClick={() => setAdding(true)}>+ 컴퓨터 등록</button>
      )}
    </>
  );
}

function ComputerCard({ rec }: { rec: ComputerRecord }) {
  const store = useAppStore();
  const nav = useNav();
  const selectedId = useAppState((s) => s.selectedId);
  const conn = useAppState((s) => s.conn);
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const selected = selectedId === rec.id;
  const statusText = selected
    ? { online: "연결됨", connecting: "연결 중", offline: "오프라인", idle: "대기", auth_failed: "인증 실패 — 재등록 필요", revoked: "등록 취소됨 — 재등록 필요", unsupported: "버전 불일치", remote_disabled: "원격 연결 꺼짐" }[conn.status]
    : "선택 안 됨";

  const disconnect = async (revoke: boolean) => {
    setBusy(true);
    try {
      const r = await store.disconnect(rec.id, revoke);
      store.notify(
        revoke && !r.revokedOnComputer
          ? "이 핸드폰의 인증 정보와 캐시를 지웠습니다. 컴퓨터에 연결할 수 없어 컴퓨터 쪽 등록은 남아 있습니다 — 컴퓨터의 설정 → 원격 연결에서 이 기기를 취소하세요."
          : revoke
            ? "컴퓨터에서 이 기기 등록을 취소하고 핸드폰의 인증 정보와 캐시를 지웠습니다."
            : "이 핸드폰의 인증 정보와 캐시만 지웠습니다. 컴퓨터에는 이 기기 등록이 남아 있습니다.",
      );
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className={`card ${selected ? "confirm" : ""}`}>
      <div className="row">
        <div className="grow">
          <div className="row">
            <b className="ellipsis">{rec.name}</b>
            {rec.mock && <span className="chip mock">목업</span>}
          </div>
          <div className="small muted break">{rec.baseUrl}</div>
        </div>
        <span className={`chip ${selected && conn.status === "online" ? "ok" : selected ? "warn" : ""}`}>{statusText}</span>
      </div>
      <dl className="kv small" style={{ marginTop: 8 }}>
        <dt>마지막 접속</dt>
        <dd>{relTime(rec.lastConnectedAt)}</dd>
        <dt>권한</dt>
        <dd>{rec.scopes.includes("control") ? "조회 + 작업 실행" : "조회 전용"}</dd>
        <dt>프로젝트</dt>
        <dd>{rec.projects === "all" ? "전체" : `${rec.projects.length}개`}</dd>
      </dl>
      {selected && (conn.status === "auth_failed" || conn.status === "revoked") && (
        <p className="small" style={{ color: "var(--bad)" }}>
          컴퓨터에서 새 등록 코드를 만든 뒤 이 컴퓨터를 삭제하고 다시 등록하세요.
        </p>
      )}
      <div className="row wrap" style={{ marginTop: 10 }}>
        {!selected && <button className="btn small primary" onClick={() => { void store.select(rec.id); nav.tab("projects"); }}>선택</button>}
        {selected && conn.status !== "online" && <button className="btn small" onClick={() => void store.connect()}>다시 연결</button>}
        <button className="btn small danger" onClick={() => setConfirm(!confirm)}>연결 해제</button>
      </div>
      {confirm && (
        <div className="card" style={{ marginTop: 10 }}>
          <p className="small">
            <b>컴퓨터에서도 등록 취소</b>: 컴퓨터가 이 기기의 인증을 즉시 무효화합니다(연결돼 있어야 함).<br />
            <b>이 핸드폰에서만 삭제</b>: 핸드폰의 인증 정보·캐시·초안만 지우고, 컴퓨터의 기기 목록에는 남습니다.
          </p>
          <div className="row wrap">
            <button className="btn small danger" disabled={busy} onClick={() => void disconnect(true)}>컴퓨터에서도 등록 취소</button>
            <button className="btn small" disabled={busy} onClick={() => void disconnect(false)}>이 핸드폰에서만 삭제</button>
          </div>
        </div>
      )}
    </div>
  );
}

function Register({ onDone }: { onDone: () => void }) {
  const store = useAppStore();
  const nav = useNav();
  const [mode, setMode] = useState<"guide" | "scan" | "manual">("guide");
  const [url, setUrl] = useState("");
  const [code, setCode] = useState("");
  const [deviceName, setDeviceName] = useState(defaultDeviceName());
  const [target, setTarget] = useState<PairingTarget | null>(null);
  const [info, setInfo] = useState<ServerInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  /** Step 1: reach the computer and show who it is before registering. */
  const check = async (t: PairingTarget) => {
    setError(null);
    setBusy(true);
    try {
      const fetchImpl = t.baseUrl.startsWith("mock://") ? mockComputer().fetch : undefined;
      const i = await new RemoteClient({ baseUrl: t.baseUrl, fetch: fetchImpl }).info();
      if (!i.pairing_open) throw new ApiError("pairing_closed", "pairing closed", null, false);
      setTarget(t);
      setInfo(i);
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  };

  const fromManual = () => {
    try {
      if (url.trim().startsWith("agentdock://")) return void check(parsePairingLink(url));
      void check({ baseUrl: url.trim(), code: normalizeCode(code), computerName: null });
    } catch (e) {
      setError(describeError(e));
    }
  };

  /** Step 2: confirmed by the user → exchange the one-time code for a device credential. */
  const pair = async () => {
    if (!target) return;
    setBusy(true);
    setError(null);
    try {
      const rec = await store.pair(target, deviceName.trim() || "핸드폰");
      store.notify(`${rec.name} 등록 완료 — 권한: ${rec.scopes.includes("control") ? "조회 + 작업 실행" : "조회 전용"}`);
      onDone();
      nav.tab("projects");
    } catch (e) {
      setError(describeError(e));
      setInfo(null);
    } finally {
      setBusy(false);
    }
  };

  if (info && target)
    return (
      <div className="card confirm">
        <h2 style={{ marginTop: 0 }}>이 컴퓨터를 등록할까요?</h2>
        <dl className="kv">
          <dt>컴퓨터</dt>
          <dd>{info.computer_name}</dd>
          <dt>주소</dt>
          <dd className="break">{target.baseUrl}</dd>
          <dt>연결 방식</dt>
          <dd>{info.network === "lan" ? "같은 네트워크(LAN)" : "외부 중계"}</dd>
        </dl>
        <p className="small muted">
          접근 가능한 프로젝트와 권한(조회 전용 / 작업 실행)은 컴퓨터에서 정하며, 등록 후 표시됩니다. 컴퓨터 관리 토큰은 핸드폰에 저장되지 않고 이 기기 전용 인증 정보만 발급됩니다.
        </p>
        <label className="field">
          <span>이 핸드폰의 이름 (컴퓨터의 기기 목록에 표시)</span>
          <input className="text" value={deviceName} maxLength={60} onChange={(e) => setDeviceName(e.target.value)} />
        </label>
        {error && <p style={{ color: "var(--bad)" }}>{error}</p>}
        <div className="row">
          <button className="btn" onClick={() => setInfo(null)}>취소</button>
          <button className="btn primary grow" disabled={busy} onClick={() => void pair()}>{busy ? "등록 중…" : "등록"}</button>
        </div>
      </div>
    );

  return (
    <div className="card">
      <h2 style={{ marginTop: 0 }}>컴퓨터 등록</h2>
      <ol className="small" style={{ paddingLeft: 18 }}>
        <li>컴퓨터의 AgentDock에서 <b>설정 → 원격 연결</b>을 켭니다.</li>
        <li><b>기기 등록</b>을 눌러 QR 코드 또는 일회용 코드를 표시합니다(짧은 시간만 유효).</li>
        <li>아래에서 QR을 스캔하거나 주소와 코드를 입력합니다.</li>
      </ol>
      <p className="small muted">
        현재 컴퓨터 앱에는 원격 연결 기능이 아직 없습니다(개발 예정). 그 전에는 화면 확인용 목업 컴퓨터만 연결할 수 있습니다.
      </p>
      <div className="seg">
        <button className={mode === "scan" ? "on" : ""} onClick={() => setMode("scan")}>QR 스캔</button>
        <button className={mode === "manual" ? "on" : ""} onClick={() => setMode("manual")}>직접 입력</button>
      </div>
      {mode === "scan" && <QrScanner onResult={(text) => { try { void check(parsePairingLink(text)); } catch (e) { setError(describeError(e)); } }} />}
      {mode === "manual" && (
        <>
          <label className="field">
            <span>컴퓨터 주소 또는 등록 링크(agentdock://…)</span>
            <input className="text" inputMode="url" autoCapitalize="off" autoCorrect="off" placeholder="https://192.168.0.10:7443" value={url} onChange={(e) => setUrl(e.target.value)} />
          </label>
          {!url.trim().startsWith("agentdock://") && (
            <label className="field">
              <span>일회용 코드</span>
              <input className="text" inputMode="text" autoCapitalize="characters" autoComplete="one-time-code" placeholder="483-921" value={code} onChange={(e) => setCode(e.target.value)} />
            </label>
          )}
          <button className="btn primary block" disabled={busy || !url.trim()} onClick={fromManual}>{busy ? "확인 중…" : "컴퓨터 확인"}</button>
        </>
      )}
      {error && <p style={{ color: "var(--bad)" }}>{error}</p>}
      <hr style={{ border: 0, borderTop: "1px solid var(--line)", margin: "16px 0" }} />
      <button className="btn block" disabled={busy} onClick={() => void store.pairMock().then(() => { onDone(); nav.tab("projects"); }).catch((e) => setError(describeError(e)))}>
        목업 컴퓨터로 화면 둘러보기 (실제 연결 아님)
      </button>
    </div>
  );
}

function defaultDeviceName() {
  const ua = typeof navigator !== "undefined" ? navigator.userAgent : "";
  if (/iPhone/.test(ua)) return "iPhone";
  if (/Android/.test(ua)) return "Android 폰";
  return "핸드폰";
}

// ---------- QR scanning (BarcodeDetector; not available on every browser) ----------

interface BarcodeDetectorLike {
  detect(src: HTMLVideoElement): Promise<{ rawValue: string }[]>;
}
type BarcodeDetectorCtor = new (o: { formats: string[] }) => BarcodeDetectorLike;

function QrScanner({ onResult }: { onResult: (text: string) => void }) {
  const video = useRef<HTMLVideoElement>(null);
  const [err, setErr] = useState<string | null>(null);
  const Ctor = (globalThis as { BarcodeDetector?: BarcodeDetectorCtor }).BarcodeDetector;
  const cb = useRef(onResult);
  cb.current = onResult;

  useEffect(() => {
    if (!Ctor) return;
    if (!window.isSecureContext) {
      setErr("카메라는 HTTPS로 연 앱에서만 사용할 수 있습니다. 직접 입력을 사용하세요.");
      return;
    }
    let stream: MediaStream | null = null;
    let stop = false;
    const det = new Ctor({ formats: ["qr_code"] });
    (async () => {
      try {
        stream = await navigator.mediaDevices.getUserMedia({ video: { facingMode: "environment" } });
        if (stop || !video.current) return;
        video.current.srcObject = stream;
        await video.current.play();
        while (!stop) {
          const codes = await det.detect(video.current).catch(() => []);
          if (codes[0]?.rawValue) {
            cb.current(codes[0].rawValue);
            return;
          }
          await new Promise((r) => setTimeout(r, 250));
        }
      } catch {
        setErr("카메라를 사용할 수 없습니다. 권한을 확인하거나 직접 입력을 사용하세요.");
      }
    })();
    return () => {
      stop = true;
      stream?.getTracks().forEach((t) => t.stop());
    };
  }, [Ctor]);

  if (!Ctor)
    return <p className="small muted">이 브라우저는 QR 인식을 지원하지 않습니다(예: iOS Safari). 직접 입력에서 주소와 코드를 입력하거나, 컴퓨터의 등록 링크를 붙여 넣으세요.</p>;
  return (
    <>
      <video ref={video} className="scan" playsInline muted />
      {err && <p style={{ color: "var(--bad)" }}>{err}</p>}
    </>
  );
}
