import { useMemo } from "react";
import { statusHue } from "@/lib/statusHue";
import { useScheme, useThemePreference } from "@/lib/theme";
import type { CalendarIssue } from "@/lib/commands";
import { isOverdue } from "@/lib/dates";

// Linear priority order: 0 none, 1 urgent, 2 high, 3 medium, 4 low.
const PRIORITY_COLORS = [
  "var(--muted-foreground)",
  "var(--destructive)",
  "var(--warning)",
  "var(--info)",
  "var(--muted-foreground)",
];

/** Resolve an issue's accent color (by state or priority) + overdue flag. */
export function eventAccent(
  i: CalendarIssue,
  colorBy: "state" | "priority",
  today: string,
): { color: string; overdue: boolean } {
  const color =
    colorBy === "priority"
      ? PRIORITY_COLORS[i.priority] ?? "var(--muted-foreground)"
      : statusHue(i.stateColor) || "var(--muted-foreground)";
  return { color, overdue: isOverdue(i.dueDate, i.stateType, today) };
}

/** Any CSS color (hex from Linear data or a theme `var(--…)`) at the given alpha (for soft chip fills). */
export function tint(color: string, alpha: number): string {
  return `color-mix(in oklab, ${color.trim()} ${Math.round(alpha * 100)}%, transparent)`;
}

type Rgb = [number, number, number];

const toLinear = (v: number) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);

/** Linear-light sRGB (0..1) of a `#rgb`/`#rrggbb`, `rgb()` or `oklch()` color; null if unrecognised. */
function parseLinearRgb(css: string): Rgb | null {
  const c = css.trim().toLowerCase();
  const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/.exec(c)?.[1];
  if (hex) {
    const full = hex.length === 3 ? [...hex].map((d) => d + d).join("") : hex;
    return [0, 2, 4].map((i) => toLinear(parseInt(full.slice(i, i + 2), 16) / 255)) as Rgb;
  }
  const rgb = /^rgba?\(\s*(\d+)[\s,]+(\d+)[\s,]+(\d+)/.exec(c);
  if (rgb) return [1, 2, 3].map((i) => toLinear(Number(rgb[i]) / 255)) as Rgb;
  const ok = /^oklch\(\s*([\d.]+)(%?)\s+([\d.]+)\s+([\d.]+)/.exec(c);
  if (ok) {
    const L = Number(ok[1]) / (ok[2] ? 100 : 1);
    const hue = (Number(ok[4]) * Math.PI) / 180;
    const a = Number(ok[3]) * Math.cos(hue);
    const b = Number(ok[3]) * Math.sin(hue);
    const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3;
    const m = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3;
    const s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3;
    return [
      4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
      -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
      -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
    ].map((v) => Math.min(1, Math.max(0, v))) as Rgb;
  }
  return null;
}

/** Resolve a theme `var(--token)` to its current value (a no-op for literal colors). */
function resolveVar(color: string): string {
  const name = /^var\((--[\w-]+)\)$/.exec(color.trim())?.[1];
  if (!name || typeof document === "undefined") return color;
  return getComputedStyle(document.documentElement).getPropertyValue(name);
}

/** WCAG relative luminance of a CSS color, or null if it cannot be read. */
export function luminance(color: string): number | null {
  const rgb = parseLinearRgb(resolveVar(color));
  return rgb && 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
}

/**
 * Black or white text, whichever contrasts more with `fill` (at least 4.58:1 either
 * way, so AA). Falls back to the theme foreground when the fill cannot be read.
 */
export function readableOn(fill: string): string {
  const y = luminance(fill);
  if (y === null) return "var(--foreground)";
  return y > 0.179 ? "#000000" : "#ffffff";
}

/** `readableOn` for a rendered chip, recomputed when the theme changes (theme tokens resolve per theme). */
export function useReadableOn(fill: string): string {
  const pref = useThemePreference();
  const scheme = useScheme();
  // pref/scheme are the cache keys: a theme switch changes what `var(--token)` fills resolve to.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  return useMemo(() => readableOn(fill), [fill, pref, scheme]);
}
