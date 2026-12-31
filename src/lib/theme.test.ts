import { readFileSync } from "node:fs";
import { describe, it, expect } from "vitest";
import { DEFAULT_THEME, parseTheme, resolveTheme, THEMES } from "./theme";

function oklchLightness(raw: string): number {
  const oklch = raw.match(/oklch\(\s*([\d.]+)/);
  if (oklch) return Number(oklch[1]);
  const hex = raw.match(/^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i);
  if (!hex) throw new Error(`Unsupported color: ${raw}`);
  const lin = (h: string) => {
    const c = parseInt(h, 16) / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  };
  const [r, g, b] = [lin(hex[1]), lin(hex[2]), lin(hex[3])];
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  return 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s;
}

function themeTokens(css: string, id: string): Record<string, string> {
  const block = css.match(new RegExp(`\\[data-theme="${id}"\\]\\s*\\{([^}]*)\\}`))?.[1] ?? "";
  const out: Record<string, string> = {};
  for (const m of block.matchAll(/--([\w-]+):\s*([^;]+);/g)) out[m[1]] = m[2].trim();
  return out;
}

describe("DEFAULT_THEME and THEMES", () => {
  it("lists Astryn Dark and Astryn Light first as the defaults", () => {
    expect(THEMES[0]).toEqual({ id: "astryn-dark", label: "Astryn Dark", scheme: "dark" });
    expect(THEMES[1]).toEqual({ id: "astryn-light", label: "Astryn Light", scheme: "light" });
    expect(DEFAULT_THEME).toEqual({ mode: "astryn-dark", dark: "astryn-dark", light: "astryn-light" });
  });
});

describe("parseTheme", () => {
  it("accepts a fixed theme or auto with a dark/light pair", () => {
    expect(parseTheme('{"mode":"stone","dark":"charcoal","light":"stone"}')).toEqual({
      mode: "stone",
      dark: "charcoal",
      light: "stone",
    });
    expect(parseTheme('{"mode":"auto","dark":"graphite","light":"paper"}').mode).toBe("auto");
    expect(parseTheme('{"mode":"astryn-light","dark":"astryn-dark","light":"astryn-light"}').mode).toBe("astryn-light");
  });

  it("falls back per field on unknown ids or a theme in the wrong scheme slot", () => {
    expect(parseTheme('{"mode":"neon","dark":"paper","light":"charcoal"}')).toEqual(DEFAULT_THEME);
    for (const raw of [null, "nope", "[1]", '"x"']) expect(parseTheme(raw)).toEqual(DEFAULT_THEME);
  });
});

describe("resolveTheme", () => {
  it("uses the fixed theme regardless of the OS", () => {
    expect(resolveTheme({ ...DEFAULT_THEME, mode: "paper" }, true)).toBe("paper");
  });

  it("follows the OS in auto mode", () => {
    const pref = { mode: "auto", dark: "charcoal", light: "stone" } as const;
    expect(resolveTheme(pref, true)).toBe("charcoal");
    expect(resolveTheme(pref, false)).toBe("stone");
  });
});

describe("themes.css", () => {
  it("defines every theme with the same token set including primary-text and glass", () => {
    const css = readFileSync("src/styles/themes.css", "utf8");
    const tokenSets = THEMES.map(({ id }) => Object.keys(themeTokens(css, id)).sort());
    expect(tokenSets[0]).toContain("success");
    expect(tokenSets[0]).toContain("primary-text");
    expect(tokenSets[0]).toContain("glass");
    for (const set of tokenSets) expect(set).toEqual(tokenSets[0]);
  });

  it("keeps Astryn Dark and Astryn Light mapped to the approved mockup values", () => {
    const css = readFileSync("src/styles/themes.css", "utf8");
    const dark = themeTokens(css, "astryn-dark");
    expect(dark.sidebar).toBe("#08090a");
    expect(dark.background).toBe("#0d0e0f");
    expect(dark.card).toBe("#1c1d20");
    expect(dark.popover).toBe("#222327");
    expect(dark.muted).toBe("#27282c");
    expect(dark.secondary).toBe("#27282c");
    expect(dark.accent).toBe("#313237");
    expect(dark.primary).toBe("#5e61d2");
    expect(dark["primary-text"]).toBe("#a8acf9");
    expect(dark.ring).toBe("#a8acf9");
    expect(dark.border).toBe("rgb(255 255 255 / 0.055)");

    const light = themeTokens(css, "astryn-light");
    expect(light.sidebar).toBe("#e4e6ea");
    expect(light.background).toBe("#eef0f2");
    expect(light.card).toBe("#ffffff");
    expect(light.popover).toBe("#ffffff");
    expect(light.muted).toBe("#e7e9ed");
    expect(light.secondary).toBe("#e7e9ed");
    expect(light.accent).toBe("#e6e8ec");
    expect(light.primary).toBe("#5e61d2");
    expect(light["primary-text"]).toBe("#4a4dbe");
    expect(light.ring).toBe("#4a4dbe");
    expect(light.border).toBe("rgb(16 18 27 / 0.06)");
  });

  it("gives the 13 older themes clear card/surface separation without outlines", () => {
    const css = readFileSync("src/styles/themes.css", "utf8");
    for (const theme of THEMES.slice(2)) {
      const t = themeTokens(css, theme.id);
      const bg = oklchLightness(t.background);
      const card = oklchLightness(t.card);
      const popover = oklchLightness(t.popover);
      const muted = oklchLightness(t.muted);
      const secondary = oklchLightness(t.secondary);
      const accent = oklchLightness(t.accent);
      expect(t["primary-text"]).toBe(t.primary);
      expect(t.border).toContain("6%");
      if (theme.scheme === "dark") {
        expect(card - bg, `${theme.id} card step`).toBeGreaterThanOrEqual(0.045);
        expect(popover - bg, `${theme.id} popover step`).toBeGreaterThanOrEqual(0.07);
        expect(muted, `${theme.id} muted > card`).toBeGreaterThan(card);
        expect(secondary, `${theme.id} secondary > card`).toBeGreaterThan(card);
        expect(accent, `${theme.id} accent > card`).toBeGreaterThan(card);
      } else {
        expect(bg, `${theme.id} light bg`).toBeGreaterThanOrEqual(0.955);
        expect(bg, `${theme.id} light bg`).toBeLessThanOrEqual(0.975);
        expect(card, `${theme.id} white card`).toBeGreaterThanOrEqual(0.999);
      }
    }
  });
});
