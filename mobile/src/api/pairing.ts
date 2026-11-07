// Pairing link carried by the computer's QR code:
//   agentdock://pair?url=<https base url>&code=<one-time code>&name=<computer name>
// The link holds only a short-lived one-time code — never a long-lived credential.

import { normalizeBaseUrl } from "./client";

export interface PairingTarget {
  baseUrl: string;
  code: string;
  computerName: string | null;
}

export function parsePairingLink(text: string): PairingTarget {
  const raw = text.trim();
  let u: URL;
  try {
    u = new URL(raw);
  } catch {
    throw new Error("등록 QR/링크 형식이 아닙니다");
  }
  if (u.protocol !== "agentdock:") throw new Error("AgentDock 등록 QR이 아닙니다");
  // agentdock://pair?... → host "pair" (some parsers put it in pathname)
  const action = (u.host || u.pathname.replace(/^\/+/, "")).split("/")[0];
  if (action !== "pair") throw new Error("AgentDock 등록 QR이 아닙니다");
  const url = u.searchParams.get("url");
  const code = u.searchParams.get("code");
  if (!url || !code) throw new Error("등록 정보(주소 또는 코드)가 빠져 있습니다");
  return { baseUrl: normalizeBaseUrl(url), code: normalizeCode(code), computerName: u.searchParams.get("name") };
}

/** Codes are shown grouped on the computer ("483-921"); accept spaces/dashes. */
export function normalizeCode(code: string): string {
  const c = code.replace(/[\s-]/g, "").toUpperCase();
  if (!/^[0-9A-Z]{6,12}$/.test(c)) throw new Error("등록 코드는 6~12자리 영문/숫자입니다");
  return c;
}
