import { describe, it, expect } from "vitest";
import { luminance, readableOn } from "./eventStyle";

describe("readableOn", () => {
  it("picks dark text on light fills and light text on dark fills", () => {
    expect(readableOn("#f2c94c")).toBe("#000000"); // Linear yellow
    expect(readableOn("#ffffff")).toBe("#000000");
    expect(readableOn("#5e6ad2")).toBe("#ffffff"); // Linear indigo
    expect(readableOn("#000")).toBe("#ffffff");
  });

  it("reads oklch theme colors", () => {
    expect(readableOn("oklch(0.86 0.14 95)")).toBe("#000000");
    expect(readableOn("oklch(0.3 0.02 260)")).toBe("#ffffff");
  });

  it("holds 4.5:1 against the chosen text across a sweep of fills", () => {
    for (let v = 0; v <= 255; v += 5) {
      const fill = `#${v.toString(16).padStart(2, "0").repeat(3)}`;
      const text = readableOn(fill);
      const y = luminance(fill)!;
      const t = text === "#000000" ? 0 : 1;
      expect((Math.max(y, t) + 0.05) / (Math.min(y, t) + 0.05)).toBeGreaterThanOrEqual(4.5);
    }
  });

  it("falls back to the theme foreground for an unreadable color", () => {
    expect(readableOn("not-a-color")).toBe("var(--foreground)");
  });
});
