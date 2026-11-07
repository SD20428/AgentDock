// Pairing input: the computer's QR payload (JSON, desktop/docs/REMOTE_API.md §1) or manual entry.
// The QR holds only a short-lived one-time code and the certificate fingerprint — no credential.

import { DEFAULT_PORT, type PairingPayload } from "./wire";
import { normalizeBaseUrl } from "./client";

export interface PairingTarget {
  /** Candidate addresses, tried in order. */
  baseUrls: string[];
  code: string;
  /** SHA-256 hex of the certificate DER; null only for the built-in mock. */
  fingerprint: string | null;
  expiresAt: string | null;
}

export function parsePairingPayload(text: string, now = Date.now()): PairingTarget {
  let p: Partial<PairingPayload>;
  try {
    p = JSON.parse(text.trim());
  } catch {
    throw new Error("AgentDock 등록 QR이 아닙니다");
  }
  if (p?.app !== "agentdock") throw new Error("AgentDock 등록 QR이 아닙니다");
  if (p.v !== 1) throw new Error(`지원하지 않는 등록 QR 버전입니다 (v${p.v})`);
  if (!Array.isArray(p.hosts) || p.hosts.length === 0 || !p.port || !p.code || !p.fp) throw new Error("등록 정보가 빠져 있습니다");
  const fp = normalizeFingerprint(p.fp);
  if (p.exp && Date.parse(p.exp) < now) throw Object.assign(new Error("등록 코드가 만료됐습니다. 컴퓨터에서 새 코드를 만드세요."), { code: "pairing_expired" });
  const baseUrls = p.hosts.slice(0, 8).map((h) => normalizeBaseUrl(`${h.includes(":") && !h.startsWith("[") ? `[${h}]` : h}:${p.port}`));
  return { baseUrls, code: normalizeCode(p.code), fingerprint: fp, expiresAt: p.exp ?? null };
}

/** Manual entry: address (host[:port]), the code and the fingerprint shown on the computer. */
export function manualTarget(address: string, code: string, fingerprint: string): PairingTarget {
  return { baseUrls: [normalizeBaseUrl(address, DEFAULT_PORT)], code: normalizeCode(code), fingerprint: normalizeFingerprint(fingerprint), expiresAt: null };
}

/** Codes are shown grouped ("ABCD-EF23"); the computer ignores case, spaces and dashes. */
export function normalizeCode(code: string): string {
  const c = code.replace(/[\s-]/g, "").toUpperCase();
  if (!/^[0-9A-Z]{6,16}$/.test(c)) throw new Error("등록 코드 형식이 올바르지 않습니다");
  return c;
}

export function normalizeFingerprint(fp: string): string {
  const f = fp.replace(/[\s:]/g, "").toLowerCase();
  if (!/^[0-9a-f]{64}$/.test(f)) throw new Error("인증서 지문은 SHA-256 16진수 64자입니다");
  return f;
}

/** "ab12…" → "AB12 CD34 …" for comparing with the computer's screen. */
export function formatFingerprint(fp: string): string {
  return fp.toUpperCase().match(/.{1,4}/g)!.join(" ");
}
