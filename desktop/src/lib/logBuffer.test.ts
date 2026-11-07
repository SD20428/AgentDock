import { describe, expect, it } from "vitest";
import type { LogLine, SessionLogView } from "../types";
import { emptyBuffer, filterLines, mergeLog } from "./logBuffer";

const line = (seq: number, text = `l${seq}`, source: LogLine["source"] = "stdout"): LogLine => ({ seq, t: "", source, kind: "text", text });
const view = (lines: LogLine[], extra: Partial<SessionLogView> = {}): SessionLogView => ({
  available: true,
  live: true,
  process_stream: "pipe",
  file: null,
  lines,
  partial: null,
  first_seq: lines[0]?.seq ?? 0,
  next_seq: (lines[lines.length - 1]?.seq ?? -1) + 1,
  gap: false,
  dropped: 0,
  deduped: 0,
  retention: "memory",
  tail: null,
  ...extra,
});

describe("mergeLog", () => {
  it("appends only new seqs (repeated responses do not duplicate)", () => {
    let b = emptyBuffer("s1");
    b = mergeLog(b, "s1", view([line(0), line(1)]));
    b = mergeLog(b, "s1", view([line(1), line(2)]));
    b = mergeLog(b, "s1", view([line(0), line(1), line(2)]));
    expect(b.lines.map((l) => l.seq)).toEqual([0, 1, 2]);
    expect(b.next).toBe(3);
  });
  it("ignores responses of another session", () => {
    const b = mergeLog(emptyBuffer("s1"), "s2", view([line(0, "other")]));
    expect(b.lines).toEqual([]);
  });
  it("caps lines and reports gaps", () => {
    let b = emptyBuffer("s1");
    b = mergeLog(b, "s1", view([line(0), line(1), line(2), line(3)]), 3);
    expect(b.lines.map((l) => l.seq)).toEqual([1, 2, 3]);
    expect(b.trimmed).toBe(1);
    b = mergeLog(b, "s1", view([line(10)], { gap: true }), 3);
    expect(b.gap).toBe(true);
    expect(b.next).toBe(11);
  });
  it("search and source filter", () => {
    const ls = [line(0, "Epoch 1 loss"), line(1, "warn", "stderr"), line(2, "epoch 2", "file")];
    expect(filterLines(ls, { text: "EPOCH", sources: new Set() }).length).toBe(2);
    expect(filterLines(ls, { text: "", sources: new Set(["stderr"]) }).map((l) => l.seq)).toEqual([1]);
  });
});
