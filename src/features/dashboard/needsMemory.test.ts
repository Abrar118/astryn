import { describe, expect, it } from "vitest";
import { dismiss, isDismissed, isNew, markSeen, restore, type NeedsMemory } from "./needsMemory";

const empty: NeedsMemory = { seen: null, dismissed: {} };
const a = { key: "a", version: "1" };
const DAY = 24 * 60 * 60_000;

describe("needs memory", () => {
  it("calls nothing new on a first run, then whatever is unseen or changed", () => {
    expect(isNew(empty, a)).toBe(false);
    const looked = markSeen(empty, [a], 0);
    expect(isNew(looked, a)).toBe(false);
    expect(isNew(looked, { ...a, version: "2" })).toBe(true);
    expect(isNew(looked, { key: "b", version: "1" })).toBe(true);
  });

  it("keeps what was seen from a source that is not loaded right now", () => {
    const looked = markSeen(markSeen(empty, [a], 0), [{ key: "b", version: "1" }], DAY);
    expect(isNew(looked, a)).toBe(false);
  });

  it("dismisses one version only and forgets old entries", () => {
    const gone = dismiss(empty, a, 0);
    expect(isDismissed(gone, a)).toBe(true);
    expect(isDismissed(gone, { ...a, version: "2" })).toBe(false);
    expect(isDismissed(restore(gone, "a"), a)).toBe(false);
    expect(Object.keys(dismiss(gone, { key: "b", version: "1" }, 61 * DAY).dismissed)).toEqual(["b"]);
  });
});
