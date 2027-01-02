import { describe, expect, it } from "vitest";
import { approvalsByMessage, type ActivityStep } from "./chatActivity";

const waiting = (approval?: number): ActivityStep => ({
  kind: "tool",
  name: "set_reminder",
  args: "{}",
  ok: true,
  result: "",
  approval,
});

describe("approvalsByMessage", () => {
  it("puts each card under the newest answer that asked for it", () => {
    const map = approvalsByMessage([
      { id: 1, activity: [waiting(5), waiting(6)] },
      { id: 2, activity: [{ kind: "thinking", text: "…" }, waiting()] },
      { id: 3, activity: [waiting(5)] },
      { id: 4 },
    ]);
    expect([...map.entries()].sort((a, b) => a[0] - b[0])).toEqual([
      [1, [6]],
      [3, [5]],
    ]);
  });
});
