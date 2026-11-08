import { describe, expect, it } from "vitest";
import { aiLabel } from "./ai";
import { mapPlacement } from "./map";

describe("AI common display (M-09)", () => {
  it("keeps AI as the type and the product as secondary", () => {
    expect(aiLabel("claude_code")).toEqual({ type: "AI", product: "Claude Code", text: "AI · Claude Code" });
    expect(aiLabel("codex").text).toBe("AI · Codex");
  });
  it("does not substitute a product when the computer did not say", () => {
    expect(aiLabel("").product).toBeNull();
    expect(aiLabel(undefined).text).toBe("AI · 종류 미확인");
    expect(aiLabel("gemini_cli").text).toBe("AI · gemini_cli");
  });
  it("carries the generic-worker flag from the snapshot", () => {
    const base = { id: "p", project_id: "x", role: "worker" as const, name: "w", role_description: "", runtime: "codex", model: null, retired: false };
    expect(mapPlacement({ ...base, generic: true }).generic).toBe(true);
    expect(mapPlacement({ ...base, generic: false }).generic).toBe(false);
  });
});
