import { describe, expect, it } from "vitest";
import { clipboardAction, InputQueue, splitInput } from "./terminalInput";

const key = (k: string, mods: Partial<{ ctrlKey: boolean; shiftKey: boolean; altKey: boolean; metaKey: boolean }> = {}, type = "keydown") => ({
  type,
  key: k,
  ctrlKey: false,
  shiftKey: false,
  altKey: false,
  metaKey: false,
  ...mods,
});

describe("InputQueue", () => {
  it("keeps one write in flight and preserves order", async () => {
    const sent: string[] = [];
    let inflight = 0;
    let maxInflight = 0;
    const q = new InputQueue(
      async (d) => {
        inflight++;
        maxInflight = Math.max(maxInflight, inflight);
        await new Promise((r) => setTimeout(r, 5));
        sent.push(d);
        inflight--;
      },
      () => {},
    );
    for (const c of "echo 한글\r") q.push(c);
    await new Promise((r) => setTimeout(r, 50));
    expect(maxInflight).toBe(1);
    expect(sent.join("")).toBe("echo 한글\r");
    expect(sent.length).toBeLessThan(8); // batched while the first write was in flight
  });

  it("reports errors and drops pending input", async () => {
    const errors: unknown[] = [];
    const q = new InputQueue(async () => {
      throw new Error("session is not running");
    }, (e) => errors.push(e));
    q.push("a");
    q.push("b");
    await new Promise((r) => setTimeout(r, 10));
    expect(errors.length).toBe(1);
  });

  it("ignores input after close", async () => {
    const sent: string[] = [];
    const q = new InputQueue(async (d) => void sent.push(d), () => {});
    q.close();
    q.push("x");
    await new Promise((r) => setTimeout(r, 5));
    expect(sent).toEqual([]);
  });
});

describe("splitInput", () => {
  it("never splits a surrogate pair", () => {
    const s = "a😀b".repeat(5);
    for (const part of splitInput(s, 2)) {
      const last = part.charCodeAt(part.length - 1);
      expect(last >= 0xd800 && last <= 0xdbff).toBe(false);
    }
    expect(splitInput(s, 2).join("")).toBe(s);
    expect(splitInput("x".repeat(40000)).length).toBe(3);
  });
});

describe("clipboardAction", () => {
  it("Ctrl+C copies only with a selection, otherwise interrupts", () => {
    expect(clipboardAction(key("c", { ctrlKey: true }), false)).toBeNull();
    expect(clipboardAction(key("c", { ctrlKey: true }), true)).toBe("copy");
    expect(clipboardAction(key("C", { ctrlKey: true, shiftKey: true }), false)).toBe("copy");
  });
  it("Ctrl+V pastes, other keys pass through", () => {
    expect(clipboardAction(key("v", { ctrlKey: true }), false)).toBe("paste");
    expect(clipboardAction(key("V", { ctrlKey: true, shiftKey: true }), false)).toBe("paste");
    expect(clipboardAction(key("d", { ctrlKey: true }), false)).toBeNull();
    expect(clipboardAction(key("c", { ctrlKey: true }, "keyup"), true)).toBeNull();
    expect(clipboardAction(key("c"), true)).toBeNull();
  });
});
