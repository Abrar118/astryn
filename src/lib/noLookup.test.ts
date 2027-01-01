import { describe, expect, it } from "vitest";
import { noLookup } from "./chatActivity";

describe("noLookup", () => {
  it("marks only recorded answers that read nothing", () => {
    const answer = { role: "assistant", contextUsed: 10 };
    const tool = { kind: "tool" as const, name: "get_chat", args: "{}", ok: true, result: "" };
    expect(noLookup(answer)).toBe(true);
    expect(noLookup({ ...answer, activity: [tool] })).toBe(false);
    // Older answers never recorded their lookups, and questions are not answers.
    expect(noLookup({ role: "assistant" })).toBe(false);
    expect(noLookup({ role: "user", contextUsed: 10 })).toBe(false);
  });
});
