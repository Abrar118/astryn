import { describe, expect, it } from "vitest";
import { lineDiff, pageChange } from "./lineDiff";

describe("lineDiff", () => {
  it("handles empty inputs", () => {
    expect(lineDiff("", "")).toEqual([]);
    expect(lineDiff("", "a\nb")).toEqual([
      { op: "add", text: "a" },
      { op: "add", text: "b" },
    ]);
    expect(lineDiff("a\nb", "")).toEqual([
      { op: "remove", text: "a" },
      { op: "remove", text: "b" },
    ]);
  });

  it("diffs changed middle lines while preserving common prefix and suffix", () => {
    expect(lineDiff("a\nb\nc\nd", "a\nx\nc\nd")).toEqual([
      { op: "same", text: "a" },
      { op: "remove", text: "b" },
      { op: "add", text: "x" },
      { op: "same", text: "c" },
      { op: "same", text: "d" },
    ]);
  });

  it("falls back to remove-then-add when remaining lines exceed 1,000,000 cells", () => {
    const oldMiddle = Array.from({ length: 1001 }, (_, i) => `old-${i}`);
    const newMiddle = Array.from({ length: 1001 }, (_, i) => `new-${i}`);
    const result = lineDiff(
      ["head", ...oldMiddle, "tail"].join("\n"),
      ["head", ...newMiddle, "tail"].join("\n"),
    );

    expect(result[0]).toEqual({ op: "same", text: "head" });
    expect(result.slice(1, 1002)).toEqual(
      oldMiddle.map((text) => ({ op: "remove", text })),
    );
    expect(result.slice(1002, 2003)).toEqual(
      newMiddle.map((text) => ({ op: "add", text })),
    );
    expect(result[2003]).toEqual({ op: "same", text: "tail" });
  });
});

describe("pageChange", () => {
  it("returns all content lines as added for a new page", () => {
    const payload = JSON.stringify({
      path: "notes/hello.md",
      before: null,
      content: "# Hello\nWorld",
    });

    expect(pageChange(payload)).toEqual({
      path: "notes/hello.md",
      isNew: true,
      lines: [
        { op: "add", text: "# Hello" },
        { op: "add", text: "World" },
      ],
    });
  });

  it("keeps unchanged runs of 6 lines and collapses runs longer than 6", () => {
    const sixSame = ["1", "2", "3", "4", "5", "6"];
    const noGap = pageChange(
      JSON.stringify({
        path: "notes/six.md",
        before: ["a", ...sixSame, "b"].join("\n"),
        content: ["A", ...sixSame, "B"].join("\n"),
      }),
    );

    expect(noGap?.isNew).toBe(false);
    expect(noGap?.lines.some((line) => line.op === "gap")).toBe(false);

    const sevenSame = ["1", "2", "3", "4", "5", "6", "7"];
    const withGap = pageChange(
      JSON.stringify({
        path: "notes/seven.md",
        before: ["a", ...sevenSame, "b"].join("\n"),
        content: ["A", ...sevenSame, "B"].join("\n"),
      }),
    );

    expect(withGap).toEqual({
      path: "notes/seven.md",
      isNew: false,
      lines: [
        { op: "remove", text: "a" },
        { op: "add", text: "A" },
        { op: "same", text: "1" },
        { op: "same", text: "2" },
        { op: "gap", count: 3 },
        { op: "same", text: "6" },
        { op: "same", text: "7" },
        { op: "remove", text: "b" },
        { op: "add", text: "B" },
      ],
    });
  });

  it("collapses leading and trailing unchanged runs longer than 6 with 2 lines beside the change", () => {
    const lines = ["1", "2", "3", "4", "5", "6", "7", "8"];
    const changed = pageChange(
      JSON.stringify({
        path: "notes/edges.md",
        before: [...lines, "mid", ...lines].join("\n"),
        content: [...lines, "MID", ...lines].join("\n"),
      }),
    );

    expect(changed).toEqual({
      path: "notes/edges.md",
      isNew: false,
      lines: [
        { op: "gap", count: 6 },
        { op: "same", text: "7" },
        { op: "same", text: "8" },
        { op: "remove", text: "mid" },
        { op: "add", text: "MID" },
        { op: "same", text: "1" },
        { op: "same", text: "2" },
        { op: "gap", count: 6 },
      ],
    });
  });

  it("returns null for malformed payloads", () => {
    expect(pageChange("not json")).toBeNull();
    expect(pageChange("[]")).toBeNull();
    expect(pageChange("null")).toBeNull();
    expect(pageChange(JSON.stringify({ path: "a.md", content: "hi" }))).toBeNull();
    expect(
      pageChange(JSON.stringify({ path: 1, before: null, content: "hi" })),
    ).toBeNull();
    expect(
      pageChange(JSON.stringify({ path: "a.md", before: 123, content: "hi" })),
    ).toBeNull();
    expect(
      pageChange(JSON.stringify({ path: "a.md", before: null, content: 42 })),
    ).toBeNull();
  });
});
