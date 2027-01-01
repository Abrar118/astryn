import { describe, expect, it } from "vitest";
import {
  coverageText,
  missingText,
  newestSafeArticleUrl,
  outletLeanLabel,
  outletName,
  outletsText,
  safeLink,
  storySnippet,
  timeAgo,
} from "./newsTypes";

describe("newsTypes helpers", () => {
  it("formats short relative timeAgo labels", () => {
    const now = 1_700_000_000_000;
    expect(timeAgo(now, now)).toBe("now");
    expect(timeAgo(now + 5_000, now)).toBe("now");
    expect(timeAgo(now - 59_000, now)).toBe("now");
    expect(timeAgo(now - 12 * 60_000, now)).toBe("12m");
    expect(timeAgo(now - 3 * 3_600_000, now)).toBe("3h");
    expect(timeAgo(now - 2 * 86_400_000, now)).toBe("2d");
  });

  it("formats outletsText for empty, single, and multiple outlets", () => {
    expect(outletsText([])).toBe("");
    expect(outletsText([{ name: "BBC News" }])).toBe("BBC News");
    expect(
      outletsText([
        { name: "BBC News" },
        { name: "Reuters" },
        { name: "AP" },
        { name: "DW" },
        { name: "The Guardian" },
      ]),
    ).toBe("BBC News + 4");
  });

  it("formats coverageText omitting zero counts", () => {
    expect(coverageText({ left: 2, centre: 3, right: 1, unrated: 2 })).toBe(
      "2 left, 3 centre, 1 right, 2 not rated",
    );
    expect(coverageText({ left: 0, centre: 2, right: 0, unrated: 1 })).toBe(
      "2 centre, 1 not rated",
    );
    expect(coverageText({ left: 0, centre: 0, right: 0, unrated: 0 })).toBe("");
  });

  it("formats missingText for missing right, missing left, and none", () => {
    expect(missingText({ missing: "right" })).toBe(
      "No right-leaning source has covered this.",
    );
    expect(missingText({ missing: "left" })).toBe(
      "No left-leaning source has covered this.",
    );
    expect(missingText({ missing: null })).toBeNull();
  });

  it("allows only https links in safeLink", () => {
    expect(safeLink("https://example.com/story?a=1")).toBe("https://example.com/story?a=1");
    expect(safeLink("http://example.com/story")).toBeNull();
    expect(safeLink("javascript:alert(1)")).toBeNull();
    expect(safeLink("data:text/html,<script>alert(1)</script>")).toBeNull();
    expect(safeLink("not a url")).toBeNull();
    expect(safeLink(null)).toBeNull();
    expect(safeLink("")).toBeNull();
  });

  it("resolves outlet names, lean labels, snippets, and newest safe URL", () => {
    const outlets = [
      { id: "bbc", name: "BBC", lean: "centre" as const },
      { id: "daily-star", name: "The Daily Star", lean: null },
    ];
    expect(outletName(outlets, "bbc")).toBe("BBC");
    expect(outletName(outlets, "unknown")).toBe("unknown");
    expect(outletLeanLabel(outlets, "bbc")).toBe("centre");
    expect(outletLeanLabel(outlets, "daily-star")).toBe("not rated");

    expect(
      storySnippet({
        summary: { summary: "Neutral recap.", agreed: [], differs: [], framing: [] },
        articles: [{ id: 1, outlet: "bbc", title: "T", summary: "Longer raw text", url: "https://a", publishedMs: 1 }],
      }),
    ).toBe("Neutral recap.");
    expect(
      storySnippet({
        summary: null,
        articles: [
          { id: 1, outlet: "bbc", title: "T", summary: "Short.", url: "https://a", publishedMs: 1 },
          { id: 2, outlet: "wsj", title: "T2", summary: "A much longer summary line.", url: "https://b", publishedMs: 2 },
        ],
      }),
    ).toBe("A much longer summary line.");

    expect(
      newestSafeArticleUrl([
        { url: "https://old.example/1", publishedMs: 10 },
        { url: "http://insecure.example/2", publishedMs: 30 },
        { url: "https://new.example/3", publishedMs: 20 },
      ]),
    ).toBe("https://new.example/3");
  });
});
