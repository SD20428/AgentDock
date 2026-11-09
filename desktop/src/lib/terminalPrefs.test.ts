import { describe, expect, it } from "vitest";
import { clampFont, contrast, FONT_DEFAULT, FONT_MAX, FONT_MIN, MIN_CONTRAST, TERMINAL_BACKGROUND, TERMINAL_THEME, TEXT_COLORS } from "./terminalPrefs";

describe("terminal prefs", () => {
  it("clamps font size", () => {
    expect(clampFont(3)).toBe(FONT_MIN);
    expect(clampFont(99)).toBe(FONT_MAX);
    expect(clampFont(NaN)).toBe(FONT_DEFAULT);
    expect(clampFont(14.6)).toBe(15);
  });
  it("every text colour is readable on the background and colours stay distinct", () => {
    for (const k of TEXT_COLORS) expect(contrast(TERMINAL_THEME[k], TERMINAL_BACKGROUND), k).toBeGreaterThanOrEqual(MIN_CONTRAST);
    const values = TEXT_COLORS.map((k) => TERMINAL_THEME[k]);
    expect(new Set(values).size).toBe(values.length);
  });
});
