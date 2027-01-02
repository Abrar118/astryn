import { describe, expect, it } from "vitest";
import { piecesWith } from "./noteHighlight";

describe("piecesWith", () => {
  it("finds a quote that runs over several pieces, whatever the spacing", () => {
    expect(piecesWith(["The quick ", "brown", " fox jumps"], "quick\nbrown fox")).toEqual([0, 1, 2]);
    expect(piecesWith(["এক দুই", "তিন"], "দুই তিন")).toEqual([0, 1]);
  });

  it("marks nothing for a missing or empty quote", () => {
    expect(piecesWith(["abc"], "xyz")).toEqual([]);
    expect(piecesWith(["abc"], "  ")).toEqual([]);
  });
});
