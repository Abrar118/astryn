// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { cleanup, renderHook, act } from "@testing-library/react";
import {
  HIDDEN_TASKS_KEY,
  TASK_PRIORITIES,
  isTaskShown,
  parseHidden,
  setTaskFilterHidden,
  showAllTasks,
  trackerKey,
  useHiddenTaskFilters,
} from "./taskFilters";

beforeEach(() => {
  showAllTasks();
  localStorage.clear();
});

afterEach(() => {
  cleanup();
});

describe("parseHidden", () => {
  it("returns an empty array for null, malformed JSON, and non-arrays", () => {
    for (const raw of [null, "not json", "{}", '"status:completed"', "42", "true"]) {
      expect(parseHidden(raw)).toEqual([]);
    }
  });

  it("drops non-strings and removes duplicates", () => {
    expect(parseHidden('["status:completed", 1, null, true, {}, "priority:0", "status:completed"]')).toEqual([
      "status:completed",
      "priority:0",
    ]);
  });
});

describe("hidden task filter store", () => {
  it("hides, shows again, and clears all while keeping snapshots stable", () => {
    const { result } = renderHook(() => useHiddenTaskFilters());
    const initial = result.current;
    expect(initial).toEqual([]);

    act(() => setTaskFilterHidden("status:completed", true));
    expect(result.current).toEqual(["status:completed"]);
    expect(JSON.parse(localStorage.getItem(HIDDEN_TASKS_KEY) ?? "[]")).toEqual(["status:completed"]);

    const afterHide = result.current;
    act(() => setTaskFilterHidden("status:completed", true));
    expect(result.current).toBe(afterHide);

    act(() => setTaskFilterHidden("priority:0", true));
    expect(result.current).toEqual(["status:completed", "priority:0"]);

    act(() => setTaskFilterHidden("status:completed", false));
    expect(result.current).toEqual(["priority:0"]);

    act(() => showAllTasks());
    expect(result.current).toEqual([]);
    expect(JSON.parse(localStorage.getItem(HIDDEN_TASKS_KEY) ?? "[]")).toEqual([]);
  });
});

describe("TASK_PRIORITIES", () => {
  it("uses PRIORITY_ORDER keys from Urgent through No priority", () => {
    expect(TASK_PRIORITIES.map((p) => p.key)).toEqual([
      "priority:1",
      "priority:2",
      "priority:3",
      "priority:4",
      "priority:0",
    ]);
  });
});

describe("isTaskShown", () => {
  const linearTask = { id: "abc", stateType: "started", priority: 2 };
  const jiraTask = { id: "jr_123", stateType: "started", priority: 2 };

  it("shows everything when nothing is hidden", () => {
    expect(isTaskShown(linearTask, [])).toBe(true);
    expect(isTaskShown(jiraTask, [])).toBe(true);
    expect(isTaskShown({ id: "abc", stateType: "custom", priority: 0 }, [])).toBe(true);
  });

  it("filters by tracker prefix", () => {
    expect(isTaskShown(jiraTask, [trackerKey("jira")])).toBe(false);
    expect(isTaskShown(linearTask, [trackerKey("jira")])).toBe(true);
    expect(isTaskShown(linearTask, [trackerKey("linear")])).toBe(false);
    expect(isTaskShown(jiraTask, [trackerKey("linear")])).toBe(true);
  });

  it("filters by status group including triage counted as Backlog", () => {
    expect(isTaskShown({ id: "abc", stateType: "triage", priority: 2 }, ["status:backlog"])).toBe(false);
    expect(isTaskShown({ id: "abc", stateType: "backlog", priority: 2 }, ["status:backlog"])).toBe(false);
    expect(isTaskShown({ id: "abc", stateType: "started", priority: 2 }, ["status:backlog"])).toBe(true);
    expect(isTaskShown({ id: "abc", stateType: "completed", priority: 2 }, ["status:completed"])).toBe(false);
  });

  it("filters by priority key", () => {
    expect(isTaskShown({ id: "abc", stateType: "started", priority: 1 }, ["priority:1"])).toBe(false);
    expect(isTaskShown({ id: "abc", stateType: "started", priority: 2 }, ["priority:1"])).toBe(true);
  });

  it("never hides an unknown stateType by status", () => {
    expect(
      isTaskShown(
        { id: "abc", stateType: "unknown-state", priority: 2 },
        ["status:backlog", "status:unstarted", "status:started", "status:completed", "status:canceled"],
      ),
    ).toBe(true);
  });
});
