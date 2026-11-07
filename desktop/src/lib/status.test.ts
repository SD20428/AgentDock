import { describe, expect, it } from "vitest";
import { formatBytes, formatDuration, formatTime, ringMode, sessionElapsed } from "./status";
import { SESSION_STATES } from "../types";

describe("ringMode", () => {
  it("never shows a percentage without real progress", () => {
    for (const state of SESSION_STATES) {
      const m = ringMode({ state, progress: null });
      expect(m.kind).not.toBe("determinate");
    }
  });
  it("running without progress is indeterminate", () => {
    expect(ringMode({ state: "RUNNING", progress: null })).toEqual({ kind: "indeterminate" });
  });
  it("uses real progress when reported", () => {
    expect(ringMode({ state: "RUNNING", progress: 0.7 })).toEqual({ kind: "determinate", value: 0.7 });
  });
  it("rejects out-of-range progress", () => {
    expect(ringMode({ state: "RUNNING", progress: 70 }).kind).toBe("indeterminate");
  });
  it("terminal states win over progress", () => {
    expect(ringMode({ state: "COMPLETED", progress: 0.5 })).toEqual({ kind: "terminal", outcome: "completed" });
    expect(ringMode({ state: "FAILED", progress: null })).toEqual({ kind: "terminal", outcome: "failed" });
    expect(ringMode({ state: "STOPPED", progress: null })).toEqual({ kind: "terminal", outcome: "stopped" });
  });
  it("waiting states ask for attention", () => {
    expect(ringMode({ state: "WAITING_APPROVAL", progress: null })).toEqual({ kind: "static", tone: "attention" });
  });
});

describe("formatters", () => {
  it("formats durations", () => {
    expect(formatDuration(5_000)).toBe("5s");
    expect(formatDuration(65_000)).toBe("1m 5s");
    expect(formatDuration(3_725_000)).toBe("1h 2m 5s");
  });
  it("clamps clock skew to zero elapsed", () => {
    const now = Date.parse("2026-11-06T10:00:00Z");
    expect(sessionElapsed({ created_at: "2026-11-06T10:00:00.500Z", started_at: "2026-11-06T10:00:00.500Z", ended_at: null }, now)).toBe(0);
  });
  it("formats time as HH:MM:SS", () => {
    expect(formatTime("2026-11-06T10:01:02")).toBe("10:01:02");
  });
  it("formats bytes", () => {
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(1536)).toBe("1.5 KB");
  });
});
