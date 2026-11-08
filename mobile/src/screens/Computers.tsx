// M-01 연결할 컴퓨터 등록 / 목록 / 연결 해제
import { useEffect, useRef, useState } from "react";
import { useNav } from "../App";
import { describeError } from "../api/client";
import { formatFingerprint, manualTarget, parsePairingPayload, type PairingTarget } from "../api/pairing";
import { canPinCertificates } from "../api/transport";
import { relTime } from "../components/ui";
import type { ComputerRecord } from "../state/store";
import { useAppState, useAppStore } from "../state/useStore";

export function ComputersScreen() {
  const computers = useAppState((s) => s.computers);
  const [adding, setAdding] = useState(computers.length === 0);
  return (
    <>
      {!canPinCertificates() && (
        <div className="card small" style={{ borderColor: "var(--warn)" }}>
          <b>브라우저(PWA) 실행 중</b> — 브라우저는 컴퓨터의 자체 서명 인증서를 QR 지문으로 확인할 수 없어 실제 컴퓨터에는 연결하지 않습니다. 실제 연결은 AgentDock Android 앱에서 하세요. 여기서는 목업 컴퓨터로 화면만 확인할 수 있습니다. (docs/PLATFORM.md)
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
      {adding ? <Register onDone={() => setAdding(false)} /> : <button className="btn block" onClick={() => setAdding(true)}>+ 컴퓨터 등록</button>}
    </>
  );
}

const STATUS_TEXT: Record<string, string> = {
  online: "연결됨",
  connecting: "연결 중",
  offline: "오프라인",
  idle: "대기",
  auth_failed: "인증 실패 — 재등록 필요",
  revoked: "연결 권한 취소됨 — 재등록 필요",
  unsupported: "버전 불일치",
  insecure: "이 환경에서 연결 불가",
};

function ComputerCard({ rec }: { rec: ComputerRecord }) {
  const store = useAppStore();
  const nav = useNav();
  const selectedId = useAppState((s) => s.selectedId);
  const conn = useAppState((s) => s.conn);
  const [confirm, setConfirm] = useState(false);
  const selected = selectedId === rec.id;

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
        <span className={`chip ${selected && conn.status === "online" ? "ok" : selected ? "warn" : ""}`}>{selected ? STATUS_TEXT[conn.status] : "선택 안 됨"}</span>
      </div>
      <dl className="kv small" style={{ marginTop: 8 }}>
        <dt>마지막 접속</dt>
        <dd>{relTime(rec.lastConnectedAt)}</dd>
        <dt>권한</dt>
        <dd>{rec.permission === "operate" ? "조회 + 작업 실행" : "조회 전용"}</dd>
        <dt>프로젝트</dt>
        <dd>{rec.projectScope === "all" ? "전체" : "선택한 프로젝트만"}</dd>
        {rec.baseUrls.length > 1 && (<><dt>다른 주소</dt><dd className="break">{rec.baseUrls.filter((u) => u !== rec.baseUrl).join(", ")}</dd></>)}
        {rec.fingerprint && (<><dt>인증서 지문</dt><dd className="mono break">{formatFingerprint(rec.fingerprint).slice(0, 39)}…</dd></>)}
      </dl>
      {selected && (conn.status === "auth_failed" || conn.status === "revoked") && (
        <p className="small" style={{ color: "var(--bad)" }}>컴퓨터의 설정 → 핸드폰 연결에서 새 등록 코드를 만든 뒤, 이 컴퓨터를 삭제하고 다시 등록하세요.</p>
      )}
      {selected && conn.status === "insecure" && <p className="small" style={{ color: "var(--bad)" }}>{conn.message}</p>}
      <div className="row wrap" style={{ marginTop: 10 }}>
        {!selected && <button className="btn small primary" onClick={() => { void store.select(rec.id); nav.tab("projects"); }}>선택</button>}
        {selected && conn.status !== "online" && conn.status !== "connecting" && <button className="btn small" onClick={() => void store.connect()}>다시 연결</button>}
        <button className="btn small danger" onClick={() => setConfirm(!confirm)}>연결 해제</button>
      </div>
      {confirm && (
        <div className="card" style={{ marginTop: 10 }}>
          <p className="small">
            이 핸드폰에서 인증 정보·캐시·초안·요청 기록을 지웁니다.<br />
            <b>컴퓨터의 기기 목록에는 남습니다.</b> 이 기기의 접근을 막으려면 컴퓨터의 설정 → 핸드폰 연결에서 이 기기를 <b>연결 취소</b>하세요. (원격 API v1에는 핸드폰이 스스로 등록을 취소하는 기능이 없습니다.)
          </p>
          <div className="row wrap">
            <button className="btn small danger" onClick={() => void store.forget(rec.id).then(() => store.notify("이 핸드폰에서 컴퓨터 정보를 지웠습니다. 컴퓨터에서도 연결 취소하는 것을 잊지 마세요."))}>
              이 핸드폰에서 삭제
            </button>
            <button className="btn small" onClick={() => setConfirm(false)}>취소</button>
          </div>
        </div>
      )}
    </div>
  );
}

function Register({ onDone }: { onDone: () => void }) {
  const store = useAppStore();
  const nav = useNav();
  const [mode, setMode] = useState<"scan" | "manual" | null>(null);
  const [address, setAddress] = useState("");
  const [code, setCode] = useState("");
  const [fp, setFp] = useState("");
  const [paste, setPaste] = useState("");
  const [deviceName, setDeviceName] = useState(defaultDeviceName());
  const [target, setTarget] = useState<PairingTarget | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const accept = (f: () => PairingTarget) => {
    setError(null);
    try {
      setTarget(f());
    } catch (e) {
      setError(describeError(e));
    }
  };

  /** Confirmed by the user → exchange the one-time code for a device credential. */
  const pair = async () => {
    if (!target) return;
    setBusy(true);
    setError(null);
    try {
      const rec = await store.pair(target, deviceName.trim() || "핸드폰");
      store.notify(`${rec.name} 등록 완료 — 권한: ${rec.permission === "operate" ? "조회 + 작업 실행" : "조회 전용"}, 프로젝트: ${rec.projectScope === "all" ? "전체" : "선택한 프로젝트만"}`);
      onDone();
      nav.tab("projects");
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  };

  if (target)
    return (
      <div className="card confirm">
        <h2 style={{ marginTop: 0 }}>이 컴퓨터를 등록할까요?</h2>
        <dl className="kv">
          <dt>주소</dt>
          <dd className="break">{target.baseUrls.join(", ")}</dd>
          {target.fingerprint && (<><dt>인증서 지문</dt><dd className="mono break small">{formatFingerprint(target.fingerprint)}</dd></>)}
          {target.expiresAt && (<><dt>코드 만료</dt><dd>{new Date(target.expiresAt).toLocaleTimeString("ko-KR")}</dd></>)}
        </dl>
        <p className="small muted">
          권한(조회 전용 / 작업 실행)과 접근 가능한 프로젝트는 컴퓨터에서 코드를 만들 때 정해지며 등록 후 표시됩니다. 컴퓨터의 관리 토큰은 핸드폰에 오지 않고, 이 기기 전용 인증 정보만 발급됩니다.
        </p>
        <label className="field">
          <span>이 핸드폰의 이름 (컴퓨터의 기기 목록에 표시)</span>
          <input className="text" value={deviceName} maxLength={60} onChange={(e) => setDeviceName(e.target.value)} />
        </label>
        {error && <p style={{ color: "var(--bad)" }}>{error}</p>}
        <div className="row">
          <button className="btn" onClick={() => setTarget(null)}>취소</button>
          <button className="btn primary grow" disabled={busy} onClick={() => void pair()}>{busy ? "등록 중…" : "등록"}</button>
        </div>
      </div>
    );

  return (
    <div className="card">
      <h2 style={{ marginTop: 0 }}>컴퓨터 등록</h2>
      <ol className="small" style={{ paddingLeft: 18 }}>
        <li>컴퓨터의 AgentDock에서 <b>설정 → 핸드폰 연결</b>을 켭니다.</li>
        <li><b>기기 등록</b>에서 권한과 프로젝트를 고르고 QR 코드를 표시합니다(기본 5분 유효, 한 번만 사용).</li>
        <li>QR을 스캔하거나, 주소·코드·인증서 지문을 직접 입력합니다.</li>
      </ol>
      <div className="seg">
        <button className={mode === "scan" ? "on" : ""} onClick={() => setMode("scan")}>QR 스캔</button>
        <button className={mode === "manual" ? "on" : ""} onClick={() => setMode("manual")}>직접 입력</button>
      </div>
      {mode === "scan" && (
        <>
          <QrScanner onResult={(text) => accept(() => parsePairingPayload(text))} />
          <label className="field" style={{ marginTop: 8 }}>
            <span>또는 컴퓨터에 표시된 QR 내용(JSON)을 붙여 넣기</span>
            <textarea className="text mono" value={paste} onChange={(e) => setPaste(e.target.value)} placeholder='{"app":"agentdock","v":1,…}' />
          </label>
          <button className="btn block" disabled={!paste.trim()} onClick={() => accept(() => parsePairingPayload(paste))}>확인</button>
        </>
      )}
      {mode === "manual" && (
        <>
          <label className="field">
            <span>컴퓨터 주소 (예: 192.168.0.10 또는 100.64.0.10:47821)</span>
            <input className="text" inputMode="url" autoCapitalize="off" autoCorrect="off" value={address} onChange={(e) => setAddress(e.target.value)} />
          </label>
          <label className="field">
            <span>일회용 코드</span>
            <input className="text" autoCapitalize="characters" autoComplete="one-time-code" placeholder="ABCD-EF23" value={code} onChange={(e) => setCode(e.target.value)} />
          </label>
          <label className="field">
            <span>인증서 지문 (SHA-256, 컴퓨터 화면에 표시)</span>
            <input className="text mono" autoCapitalize="off" autoCorrect="off" value={fp} onChange={(e) => setFp(e.target.value)} />
          </label>
          <button className="btn primary block" disabled={!address.trim() || !code.trim() || !fp.trim()} onClick={() => accept(() => manualTarget(address, code, fp))}>다음</button>
        </>
      )}
      {error && <p style={{ color: "var(--bad)" }}>{error}</p>}
      <hr style={{ border: 0, borderTop: "1px solid var(--line)", margin: "16px 0" }} />
      <button
        className="btn block"
        disabled={busy}
        onClick={() => {
          setBusy(true);
          void store
            .pairMock()
            .then(() => {
              onDone();
              nav.tab("projects");
            })
            .catch((e) => setError(describeError(e)))
            .finally(() => setBusy(false));
        }}
      >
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

// ---------- QR scanning: BarcodeDetector where available, otherwise jsQR on camera frames ----------
// (Android WebView and iOS Safari have no BarcodeDetector.)

interface BarcodeDetectorLike {
  detect(src: HTMLVideoElement): Promise<{ rawValue: string }[]>;
}
type BarcodeDetectorCtor = new (o: { formats: string[] }) => BarcodeDetectorLike;

function frameDecoder(v: HTMLVideoElement): () => Promise<string | null> {
  const Ctor = (globalThis as { BarcodeDetector?: BarcodeDetectorCtor }).BarcodeDetector;
  if (Ctor) {
    const det = new Ctor({ formats: ["qr_code"] });
    return async () => (await det.detect(v).catch(() => []))[0]?.rawValue ?? null;
  }
  const canvas = document.createElement("canvas");
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  return async () => {
    if (!ctx || !v.videoWidth) return null;
    // Downscale: enough for a QR on screen, keeps each frame cheap.
    const scale = Math.min(1, 640 / Math.max(v.videoWidth, v.videoHeight));
    canvas.width = Math.round(v.videoWidth * scale);
    canvas.height = Math.round(v.videoHeight * scale);
    ctx.drawImage(v, 0, 0, canvas.width, canvas.height);
    const img = ctx.getImageData(0, 0, canvas.width, canvas.height);
    const { default: jsQR } = await import("jsqr");
    return jsQR(img.data, img.width, img.height, { inversionAttempts: "dontInvert" })?.data || null;
  };
}

function QrScanner({ onResult }: { onResult: (text: string) => void }) {
  const video = useRef<HTMLVideoElement>(null);
  const [err, setErr] = useState<string | null>(null);
  const cb = useRef(onResult);
  cb.current = onResult;
  const hasCamera = typeof navigator !== "undefined" && !!navigator.mediaDevices?.getUserMedia;

  useEffect(() => {
    if (!hasCamera) return;
    if (!window.isSecureContext) {
      setErr("카메라는 HTTPS로 연 앱에서만 사용할 수 있습니다.");
      return;
    }
    let stream: MediaStream | null = null;
    let stop = false;
    (async () => {
      try {
        stream = await navigator.mediaDevices.getUserMedia({ video: { facingMode: "environment" } });
        if (stop || !video.current) return;
        video.current.srcObject = stream;
        await video.current.play();
        const decode = frameDecoder(video.current);
        while (!stop) {
          const text = await decode().catch(() => null);
          if (text) {
            cb.current(text);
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
  }, [hasCamera]);

  if (!hasCamera) return <p className="small muted">이 환경에서는 카메라를 쓸 수 없습니다. QR 내용을 붙여 넣거나 직접 입력하세요.</p>;
  return (
    <>
      <video ref={video} className="scan" playsInline muted />
      {err && <p style={{ color: "var(--bad)" }}>{err}</p>}
    </>
  );
}
