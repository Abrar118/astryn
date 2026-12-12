// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";

const setParams = vi.hoisted(() => vi.fn());
const createTask = vi.hoisted(() => vi.fn());
const state = vi.hoisted(() => ({
  trackers: ["linear", "local-tasks"] as string[],
  tasks: [] as unknown[],
  statuses: [] as unknown[],
  tree: undefined as unknown,
}));

vi.mock("react-router-dom", () => ({ useSearchParams: () => [new URLSearchParams(), setParams] }));
vi.mock("@/lib/queries", () => ({ useConnectionStatus: () => ({ data: { state: "connected" } }) }));
vi.mock("@/lib/tabs", () => ({ useWorkspace: () => ({ setActiveView: vi.fn() }) }));
vi.mock("./IssueContextMenu", () => ({ useIssueMenu: () => ({ openMenu: vi.fn() }) }));
vi.mock("@/lib/taskQueries", () => ({
  useActiveTrackers: () => state.trackers,
  useTasks: () => ({ data: state.tasks }),
  useTaskStatuses: () => ({ data: state.statuses }),
  useTaskUsers: () => ({ data: [] }),
  useTaskFilterOptions: () => ({ data: { teams: [], projects: [] } }),
  useViewer: () => ({ ids: {}, viewerIds: [], name: null }),
  useUpdateTask: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/lib/localTaskQueries", () => ({
  useLocalTree: () => ({ data: state.tree }),
  useCreateLocalTask: () => ({ mutate: createTask, isPending: false }),
  useCreateLocalSpace: () => ({ mutate: vi.fn() }),
  useCreateLocalList: () => ({ mutate: vi.fn() }),
  useRenameLocalSpace: () => ({ mutate: vi.fn() }),
  useDeleteLocalSpace: () => ({ mutate: vi.fn() }),
  useUpdateLocalList: () => ({ mutate: vi.fn() }),
  useDeleteLocalList: () => ({ mutate: vi.fn() }),
}));

import { IssuesView } from "./IssuesView";

function task(id: string, over: Record<string, unknown> = {}) {
  return {
    id, identifier: `T-${id}`, title: `Task ${id}`, description: null, dueDate: null, startedAt: null, priority: 0,
    url: "", stateId: "todo", stateName: "To do", stateType: "unstarted", stateColor: "#999999", assigneeId: null,
    assigneeName: null, teamId: "team1", teamKey: "T", projectId: null, projectName: null, parentId: null,
    estimate: null, cycleName: null, cycleNumber: null, milestoneName: null, linkCount: 0, prCount: 0,
    attachmentsTruncated: false, createdAt: "2026-10-01T00:00:00Z", updatedAt: "2026-10-01T00:00:00Z", labels: [],
    ...over,
  };
}

const linearTask = task("lin1", { title: "Linear issue", stateId: "lin_todo", stateName: "Todo" });
const localTask = task("lt_1", {
  title: "Local task", teamId: "lt_list", projectId: "lt_space", startDate: null, spaceId: "lt_space",
  sprintId: null, position: 1, listName: "Tasks", checklistDone: 0, checklistTotal: 0,
});

beforeEach(() => {
  localStorage.clear();
  state.trackers = ["linear", "local-tasks"];
  state.tasks = [linearTask, localTask];
  state.statuses = [
    { id: "lin_todo", name: "Todo", type: "unstarted", color: "#999999", teamId: "team1" },
    { id: "todo", name: "To do", type: "unstarted", color: "#999999", teamId: "lt_list" },
  ];
  state.tree = {
    spaces: [{ id: "lt_space", name: "Personal", position: 0 }],
    lists: [{ id: "lt_list", spaceId: "lt_space", name: "Tasks", key: "TASK", position: 0 }],
    statuses: [],
    sprints: [],
    labels: [],
  };
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

const pickSource = (name: string) => {
  fireEvent.click(screen.getByRole("button", { name: /sources|Linear|Local tasks/ }));
  fireEvent.click(screen.getByText(name));
};

describe("IssuesView Jira tasks", () => {
  const jiraTask = task("jr_1", { identifier: "PROJ-1", title: "Jira ticket", teamId: "jr_10", teamKey: "PROJ", stateId: "jr_3", stateName: "Doing" });

  it("lists a Jira ticket and gives its board card no drag affordance", () => {
    localStorage.setItem("astryn.issues-view", JSON.stringify({ viewMode: "board", groupBy: "status" }));
    state.trackers = ["linear", "jira"];
    state.tasks = [linearTask, jiraTask];
    state.statuses = [
      { id: "lin_todo", name: "Todo", type: "unstarted", color: "#999999", teamId: "team1" },
      { id: "jr_3", name: "Doing", type: "started", color: "#f2c94c", teamId: "jr_10" },
    ];
    render(<IssuesView />);
    const jira = screen.getByText("Jira ticket").closest("[aria-roledescription]");
    const linear = screen.getByText("Linear issue").closest("[aria-roledescription]");
    expect(jira?.getAttribute("aria-disabled")).toBe("true");
    expect(linear?.getAttribute("aria-disabled")).toBe("false");
  });

  it("offers Jira as a source of its own", () => {
    state.trackers = ["linear", "jira"];
    state.tasks = [linearTask, jiraTask];
    render(<IssuesView />);
    expect(screen.getByText("Jira ticket")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /sources/i }));
    fireEvent.click(screen.getByText("Jira"));
    expect(screen.queryByText("Linear issue")).toBeNull();
    expect(screen.getByText("Jira ticket")).toBeTruthy();
  });
});

describe("IssuesView sources", () => {
  it("lists every tracker's tasks in one list by default", () => {
    render(<IssuesView />);
    expect(screen.getByText("Linear issue")).toBeTruthy();
    expect(screen.getByText("Local task")).toBeTruthy();
    expect(screen.getByRole("navigation", { name: "Spaces and lists" })).toBeTruthy();
  });

  it("narrows to one source and remembers it", () => {
    render(<IssuesView />);
    pickSource("Local tasks");
    expect(screen.queryByText("Linear issue")).toBeNull();
    expect(screen.getByText("Local task")).toBeTruthy();
    expect(JSON.parse(localStorage.getItem("astryn.issues-view") ?? "{}").source).toBe("local-tasks");

    pickSource("Linear");
    expect(screen.queryByText("Local task")).toBeNull();
    expect(screen.getByText("Linear issue")).toBeTruthy();
    // Local-only scope controls only belong to a source that includes local tasks.
    expect(screen.queryByRole("navigation", { name: "Spaces and lists" })).toBeNull();
  });

  it("hides the picker with a single tracker", () => {
    state.trackers = ["local-tasks"];
    render(<IssuesView />);
    expect(screen.queryByRole("button", { name: /All sources/ })).toBeNull();
    expect(screen.getByText("Local task")).toBeTruthy();
  });

  it("falls back to all sources when the saved one is no longer active", () => {
    localStorage.setItem("astryn.issues-view", JSON.stringify({ source: "local-tasks" }));
    state.trackers = ["linear"];
    render(<IssuesView />);
    expect(screen.getByText("Linear issue")).toBeTruthy();
  });

  it("scopes local tasks by the sidebar list", () => {
    render(<IssuesView />);
    const nav = screen.getByRole("navigation", { name: "Spaces and lists" });
    fireEvent.click(within(nav).getByText("Tasks"));
    expect(screen.queryByText("Linear issue")).toBeNull();
    expect(screen.getByText("Local task")).toBeTruthy();
  });

  it("adds a local task with N into the selected list", () => {
    render(<IssuesView />);
    fireEvent.keyDown(window, { key: "n" });
    const input = screen.getByRole("textbox", { name: "New task title" });
    fireEvent.change(input, { target: { value: "Write spec" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(createTask).toHaveBeenCalledWith({ listId: "lt_list", title: "Write spec" }, expect.anything());
  });
});
