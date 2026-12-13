import { describe, expect, it } from "vitest";
import {
  GOOGLE_ME,
  LOCAL_ME,
  ME,
  READ_ONLY_MESSAGE,
  TRACKER_ADAPTERS,
  isReadOnly,
  patchGoogleDetail,
  resolveAllFilters,
  resolveFilters,
  trackerOf,
} from "./tracker";
import { TRACKER_MODULES, trackerModulesActive } from "./modules";

describe("trackerOf", () => {
  it("treats bare ids as Linear", () => {
    expect(trackerOf("0b6c7c4e-1b2a-4a7e-9a55-6f0b7c1d2e3f")).toBe("linear");
  });
  it("routes lt_ ids (tasks, users, lists) to local tasks", () => {
    expect(trackerOf("lt_0123456789abcdef01234567")).toBe("local-tasks");
    expect(trackerOf(LOCAL_ME)).toBe("local-tasks");
  });
});

describe("google-tasks adapter", () => {
  it("routes gt_ ids (tasks, lists, the viewer) to Google Tasks", () => {
    expect(trackerOf("gt_a1B-c_9")).toBe("google-tasks");
    expect(trackerOf(GOOGLE_ME)).toBe("google-tasks");
    // Other prefixes are untouched.
    expect(trackerOf("lt_abc")).toBe("local-tasks");
  });
  it("is an editable, nesting tracker without rich fields or hand ordering", () => {
    expect(TRACKER_ADAPTERS["google-tasks"].capabilities).toEqual({
      reorder: false,
      nestSubtasks: true,
      create: true,
      richFields: false,
    });
    expect(TRACKER_ADAPTERS["local-tasks"].capabilities.richFields).toBe(true);
  });
  it("has the viewer as its only identity and no relations", async () => {
    const adapter = TRACKER_ADAPTERS["google-tasks"];
    expect(await adapter.getViewer()).toEqual({ viewerId: GOOGLE_ME, viewerName: "" });
    expect(await adapter.listUsers()).toEqual([]);
    expect(await adapter.listRelations()).toEqual([]);
    await expect(adapter.createRelation("gt_a", "gt_b", "related")).rejects.toBeTruthy();
  });
  it("patches a cached detail with only the fields Google Tasks has", () => {
    const cached = {
      title: "Rent",
      dueDate: null,
      description: null,
      priority: 0,
      stateId: "gt_todo",
      stateName: "To do",
      stateType: "unstarted",
      stateColor: "#a3a6b4",
      statuses: [
        { id: "gt_todo", name: "To do", type: "unstarted", color: "#a3a6b4", teamId: "gt_L" },
        { id: "gt_done", name: "Done", type: "completed", color: "#4b9e6a", teamId: "gt_L" },
      ],
    };
    const next = patchGoogleDetail(cached, { stateId: "gt_done", dueDate: "2026-12-05", priority: 2 }) as unknown as typeof cached;
    expect(next.stateName).toBe("Done");
    expect(next.stateType).toBe("completed");
    expect(next.dueDate).toBe("2026-12-05");
    expect(next.priority).toBe(0);
  });
});

describe("jira adapter", () => {
  it("routes jr_ ids to Jira", () => {
    expect(trackerOf("jr_10001")).toBe("jira");
    expect(isReadOnly("jr_10001")).toBe(true);
    expect(isReadOnly("lt_1")).toBe(false);
    expect(isReadOnly("0b6c7c4e")).toBe(false);
  });
  it("is read-only: every write rejects without touching a command", async () => {
    const a = TRACKER_ADAPTERS.jira;
    expect(a.readOnly).toBe(true);
    await expect(a.update("jr_1", { title: "x" })).rejects.toBe(READ_ONLY_MESSAGE);
    await expect(a.remove("jr_1")).rejects.toBe(READ_ONLY_MESSAGE);
    await expect(a.createRelation("jr_1", "jr_2", "related")).rejects.toBe(READ_ONLY_MESSAGE);
  });
});

describe("local-tasks adapter", () => {
  it("has one user, the local viewer, and no display name", async () => {
    const adapter = TRACKER_ADAPTERS["local-tasks"];
    expect(await adapter.listUsers()).toEqual([{ id: LOCAL_ME, name: "Me" }]);
    expect(await adapter.getViewer()).toEqual({ viewerId: LOCAL_ME, viewerName: "" });
  });
  it("rejects duplicate relations, which local tasks don't have", async () => {
    await expect(TRACKER_ADAPTERS["local-tasks"].createRelation("lt_a", "lt_b", "duplicate")).rejects.toBeTruthy();
  });
});

describe("resolveFilters", () => {
  it("keeps plain filters as they are", () => {
    expect(resolveFilters("linear", { teamId: "t1", assigneeId: "u1" }, {})).toEqual({ teamId: "t1", assigneeId: "u1" });
  });

  it("swaps ME for the tracker's viewer id", () => {
    expect(resolveFilters("linear", { assigneeId: ME, projectId: "p" }, { linear: "v1" })).toEqual({
      assigneeId: "v1",
      projectId: "p",
    });
  });

  it("skips a tracker whose viewer is unknown when asked for ME", () => {
    expect(resolveFilters("linear", { assigneeId: ME }, {})).toBeNull();
  });
});

describe("resolveAllFilters", () => {
  it("resolves ME per tracker when a viewer is known", () => {
    expect(resolveAllFilters(["linear"], { assigneeId: ME }, { linear: "v1" })).toEqual([["linear", { assigneeId: "v1" }]]);
  });

  it("drops the assignee filter when no tracker knows its viewer, instead of showing nothing", () => {
    expect(resolveAllFilters(["linear"], { assigneeId: ME, teamId: "t" }, {})).toEqual([["linear", { teamId: "t" }]]);
  });
});

describe("tracker registry", () => {
  it("has an adapter for exactly the modules that provide the tracker capability", () => {
    expect([...TRACKER_MODULES].sort()).toEqual(Object.keys(TRACKER_ADAPTERS).sort());
  });

  it("is active while any tracker module is active", () => {
    expect(trackerModulesActive((id) => id === "linear")).toBe(true);
    expect(trackerModulesActive((id) => id === "local-tasks")).toBe(true);
    expect(trackerModulesActive(() => false)).toBe(false);
  });
});
