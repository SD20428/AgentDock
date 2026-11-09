/**
 * Terminal display preferences (per viewer, this machine only) and the
 * terminal colour theme.
 *
 * * Font size is shared by every terminal view and survives an app restart
 *   (localStorage; a blocked storage just falls back to the default).
 * * The ANSI palette is tuned for the dark terminal background: every
 *   foreground colour PowerShell uses (commands, strings, parameters in dark
 *   gray, warnings, errors) stays readable, while colours stay distinct.
 */

export const FONT_MIN = 10;
export const FONT_MAX = 24;
export const FONT_DEFAULT = 15;
export const LINE_HEIGHT = 1.2;
const KEY = "agentdock.terminal.fontSize";

export function clampFont(n: number): number {
  if (!Number.isFinite(n)) return FONT_DEFAULT;
  return Math.min(FONT_MAX, Math.max(FONT_MIN, Math.round(n)));
}

export function loadFontSize(): number {
  try {
    const v = globalThis.localStorage?.getItem(KEY);
    return v === null || v === undefined ? FONT_DEFAULT : clampFont(Number(v));
  } catch {
    return FONT_DEFAULT;
  }
}

const listeners = new Set<(n: number) => void>();
let current: number | null = null;

export function fontSize(): number {
  if (current === null) current = loadFontSize();
  return current;
}

/** Set (and persist) the font size of every terminal view. */
export function setFontSize(n: number): number {
  const v = clampFont(n);
  current = v;
  try {
    globalThis.localStorage?.setItem(KEY, String(v));
  } catch {
    // Storage unavailable: the size still applies until the app closes.
  }
  listeners.forEach((f) => f(v));
  return v;
}

export function onFontSize(f: (n: number) => void): () => void {
  listeners.add(f);
  return () => listeners.delete(f);
}

export const TERMINAL_BACKGROUND = "#020617";

/** xterm.js theme: 16 ANSI colours readable on `TERMINAL_BACKGROUND`. */
export const TERMINAL_THEME = {
  background: TERMINAL_BACKGROUND,
  foreground: "#e5e7eb",
  cursor: "#38bdf8",
  cursorAccent: TERMINAL_BACKGROUND,
  selectionBackground: "#1e40af",
  selectionForeground: "#ffffff",
  selectionInactiveBackground: "#334155",
  // "black" is mostly used as a background by programs; as text it is lifted
  // by xterm's minimum contrast ratio instead of disappearing.
  black: "#1e293b",
  red: "#f87171",
  green: "#4ade80",
  yellow: "#facc15",
  blue: "#60a5fa",
  magenta: "#e879f9",
  cyan: "#22d3ee",
  white: "#e2e8f0",
  // PowerShell / PSReadLine print parameters and comments in dark gray.
  brightBlack: "#94a3b8",
  brightRed: "#fca5a5",
  brightGreen: "#86efac",
  brightYellow: "#fde68a",
  brightBlue: "#93c5fd",
  brightMagenta: "#f5d0fe",
  brightCyan: "#a5f3fc",
  brightWhite: "#ffffff",
} as const;

/** Foreground colours that must be readable as text (all but black). */
export const TEXT_COLORS = [
  "foreground",
  "red",
  "green",
  "yellow",
  "blue",
  "magenta",
  "cyan",
  "white",
  "brightBlack",
  "brightRed",
  "brightGreen",
  "brightYellow",
  "brightBlue",
  "brightMagenta",
  "brightCyan",
  "brightWhite",
] as const;

/** Safety net applied by xterm.js to every cell (WCAG AA for normal text). */
export const MIN_CONTRAST = 4.5;

function luminance(hex: string): number {
  const n = parseInt(hex.slice(1), 16);
  const ch = [(n >> 16) & 255, (n >> 8) & 255, n & 255].map((c) => {
    const v = c / 255;
    return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * ch[0] + 0.7152 * ch[1] + 0.0722 * ch[2];
}

/** WCAG contrast ratio of two #rrggbb colours. */
export function contrast(a: string, b: string): number {
  const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
}
