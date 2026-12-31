// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";

const setParams = vi.hoisted(() => vi.fn());
const createTask = vi.hoisted(() => vi.fn());
const updateTask = vi.hoisted(() => vi.fn());
const dnd = vi.hoisted(() => ({ onDragEnd: undefined as undefined | ((e: unknown) => void), disabled: {} as Record<string, boolean> }));
const state = vi.hoisted(() => ({
  trackers: ["linear", "local-tasks"] as string[],
  screensOff: [] as { module: string; screen: string }[],
  tasks: [] as unknown[],
  statuses: [] as unknown[],
  tree: undefined as unknown,
  teams: [] as unknown[],
}));

// Drag events can't be produced in jsdom, so the context hands its drop handler to the test.
vi.mock("@dnd-kit/core", () => ({
  DndContext: ({ children, onDragEnd }: { children: React.ReactNode; onDragEnd: (e: unknown) => void }) => {
    dnd.onDragEnd = onDragEnd;
    return <>{children}</>;
  },
  DragOverlay: () => null,
  KeyboardSensor: class {},
  PointerSensor: class {},
  pointerWithin: () => [],
  useSensor: () => ({}),
  useSensors: () => [],
  useDraggable: ({ id, disabled }: { id: string; disabled?: boolean }) => {
    dnd.disabled[id] = !!disabled;
    return { attributes: {}, listeners: {}, setNodeRef: () => {}, isDragging: false };
  },
  useDroppable: () => ({ setNodeRef: () => {}, isOver: false }),
}));
vi.mock("react-router-dom", () => ({ useSearchParams: () => [new URLSearchParams(), setParams] }));
vi.mock("@/lib/queries", () => ({ useConnectionStatus: () => ({ data: { state: "connected" } }) }));
vi.mock("@/lib/tabs", () => ({ useWorkspace: () => ({ setActiveView: vi.fn() }) }));
vi.mock("./IssueContextMenu", () => ({ useIssueMenu: () => ({ openMenu: vi.fn() }) }));
vi.mock("@/lib/modules", async (orig) => ({
  ...(await orig<typeof import("@/lib/modules")>()),
  useModules: () => ({
    isActive: (id: string) => state.trackers.includes(id),
    disabledScreens: state.screensOff,
    isScreenOn: (screen: string, id: string) =>
      state.trackers.includes(id) && !state.screensOff.some((d) => d.module === id && d.screen === screen),
  }),
}));
vi.mock("@/lib/taskQueries", () => ({
  useActiveTrackers: () => state.trackers,
  useTasks: () => ({ data: state.tasks }),
  useTaskStatuses: () => ({ data: state.statuses }),
  useTaskUsers: () => ({ data: [] }),
  useTaskFilterOptions: () => ({ data: { teams: state.teams, projects: [] } }),
  useViewer: () => ({ ids: {}, viewerIds: [], name: null }),
  useUpdateTask: () => ({ mutate: updateTask }),
  useCreateTask: () => ({ mutate: createTask, isPending: false }),
}));
vi.mock("@/lib/localTaskQueries", () => ({
  useLocalTree: () => ({ data: state.tree }),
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

const local = (n: number, over: Record<string, unknown> = {}) =>
  task(`lt_${n}`, {
    title: `Local ${n}`, teamId: "lt_list", projectId: "lt_space", startDate: null, spaceId: "lt_space",
    sprintId: null, position: n, listName: "Tasks", checklistDone: 0, checklistTotal: 0, ...over,
  });

const linearTask = task("lin1", { title: "Linear issue", stateId: "lin_todo", stateName: "Todo" });
const localTask = task("lt_1", {
  title: "Local task", teamId: "lt_list", projectId: "lt_space", startDate: null, spaceId: "lt_space",
  sprintId: null, position: 1, listName: "Tasks", checklistDone: 0, checklistTotal: 0,
});

beforeEach(() => {
  localStorage.clear();
  state.trackers = ["linear", "local-tasks"];
  state.screensOff = [];
  state.tasks = [linearTask, localTask];
  state.teams = [];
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
    expect(screen.getByText("Jira ticket")).toBeTruthy();
    expect(dnd.disabled.jr_1).toBe(true);
    expect(dnd.disabled.lin1).toBe(false);
  });

  it("shows every Jira board column, empty ones too, in the board's order", () => {
    localStorage.setItem("astryn.issues-view", JSON.stringify({ viewMode: "board", groupBy: "status" }));
    state.trackers = ["jira"];
    state.tasks = [
      jiraTask,
      task("jr_2", { title: "Shipped ticket", teamId: "jr_10", stateId: "jr_6", stateName: "Released", stateType: "completed" }),
    ];
    const s = (id: string, name: string, type: string, column: string, rank: number) => ({
      id, name, type, color: "#999999", teamId: "jr_10", column, rank,
    });
    state.statuses = [
      s("jr_1", "Open", "unstarted", "Ready", 0),
      s("jr_9", "In QA", "started", "QA", 1),
      s("jr_5", "Closed", "completed", "Shipped", 2),
      s("jr_6", "Released", "completed", "Shipped", 2),
      s("jr_3", "Doing", "started", "Doing", 3),
    ];
    render(<IssuesView />);
    const headers = screen.getAllByText(/^(Ready|QA|Shipped|Doing)$/).map((el) => el.textContent);
    expect(headers).toEqual(["Ready", "QA", "Shipped", "Doing"]);
    // A card lands in the column its status belongs to.
    const shipped = screen.getByText("Shipped").closest("div")!.parentElement!;
    expect(within(shipped).getByText("Shipped ticket")).toBeTruthy();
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

  it("hides only a tracker whose Tickets switch is off and falls back from saved source and filters", () => {
    localStorage.setItem(
      "astryn.issues-view",
      JSON.stringify({ source: "local-tasks", filters: { teamId: "lt_list" } }),
    );
    state.trackers = ["linear", "local-tasks"];
    state.screensOff = [{ module: "local-tasks", screen: "list" }];
    state.teams = [
      { id: "team1", key: "LIN" },
      { id: "lt_list", key: "TASK" },
    ];
    render(<IssuesView />);
    expect(screen.getByText("Linear issue")).toBeTruthy();
    expect(screen.queryByText("Local task")).toBeNull();
    expect(screen.queryByRole("navigation", { name: "Spaces and lists" })).toBeNull();
    expect(screen.queryByRole("button", { name: /All sources/ })).toBeNull();
    expect(screen.queryByRole("button", { name: "Add task" })).toBeNull();
    const teamSelect = screen.getByRole("combobox", { name: "Team" });
    expect(within(teamSelect).getByRole("option", { name: "LIN" })).toBeTruthy();
    expect(within(teamSelect).queryByRole("option", { name: "TASK" })).toBeNull();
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

  it("highlights no local scope while another tracker's team filter is on", () => {
    render(<IssuesView />);
    const nav = screen.getByRole("navigation", { name: "Spaces and lists" });
    expect(within(nav).getByRole("button", { name: "All tasks" }).getAttribute("aria-current")).toBe("page");
    cleanup();

    localStorage.setItem("astryn.issues-view", JSON.stringify({ filters: { teamId: "team1" } }));
    render(<IssuesView />);
    const scoped = screen.getByRole("navigation", { name: "Spaces and lists" });
    expect(within(scoped).getByRole("button", { name: "All tasks" }).getAttribute("aria-current")).toBeNull();
    expect(within(scoped).getByText("Tasks").closest("button")?.getAttribute("aria-current")).toBeNull();
  });
});

describe("IssuesView Google Tasks", () => {
  const google = (n: number, over: Record<string, unknown> = {}) =>
    task(`gt_${n}`, {
      title: `Google ${n}`, teamId: "gt_L1", teamKey: "Home", assigneeId: "gt_me", assigneeName: "Me",
      stateId: "gt_todo", stateName: "To do", ...over,
    });

  beforeEach(() => {
    state.trackers = ["linear", "google-tasks"];
    state.tasks = [linearTask, google(1), google(2, { parentId: "gt_1" })];
    state.statuses = [
      { id: "lin_todo", name: "Todo", type: "unstarted", color: "#999999", teamId: "team1" },
      { id: "gt_todo", name: "To do", type: "unstarted", color: "#a3a6b4", teamId: "gt_L1" },
      { id: "gt_done", name: "Done", type: "completed", color: "#4b9e6a", teamId: "gt_L1" },
    ];
    state.teams = [{ id: "gt_L1", key: "Home" }];
  });

  it("lists Google tasks beside the other trackers and nests sub-tasks", () => {
    render(<IssuesView />);
    expect(screen.getByText("Linear issue")).toBeTruthy();
    expect(screen.getByText("Google 1")).toBeTruthy();
    expect(screen.getByText("Google 2")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Hide sub-issues" }));
    expect(screen.queryByText("Google 2")).toBeNull();
  });

  it("locks the dock view to Google Tasks: no source, assignee or project controls, lists as the scope", () => {
    render(<IssuesView lockedSource="google-tasks" />);
    expect(screen.getByRole("heading", { name: /Google Tasks/ })).toBeTruthy();
    expect(screen.getByText("Google 1")).toBeTruthy();
    expect(screen.queryByText("Linear issue")).toBeNull();
    expect(screen.queryByRole("button", { name: /All sources/ })).toBeNull();
    expect(screen.queryByRole("combobox", { name: "Project" })).toBeNull();
    expect(screen.queryByRole("button", { name: /All assignees/ })).toBeNull();
    expect(screen.getByRole("combobox", { name: "List" })).toBeTruthy();
    // Its display settings are its own: the main page's saved source is left alone.
    expect(localStorage.getItem("astryn.issues-view:google-tasks")).not.toBeNull();
    expect(localStorage.getItem("astryn.issues-view")).toBeNull();
  });

  it("adds a Google task with N into the first list", () => {
    render(<IssuesView lockedSource="google-tasks" />);
    fireEvent.keyDown(window, { key: "n" });
    const input = screen.getByRole("textbox", { name: "New task title" });
    fireEvent.change(input, { target: { value: "Pay rent" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(createTask).toHaveBeenCalledWith({ listId: "gt_L1", title: "Pay rent" }, expect.anything());
  });

  it("adds into the status group's own status", () => {
    render(<IssuesView lockedSource="google-tasks" />);
    // Every status group can add; the first is "To do".
    fireEvent.click(screen.getAllByRole("button", { name: "Add task" })[0]);
    const input = screen.getByRole("textbox", { name: "New task title" });
    fireEvent.change(input, { target: { value: "Plan" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(createTask).toHaveBeenCalledWith({ listId: "gt_L1", statusId: "gt_todo", title: "Plan" }, expect.anything());
  });
});

describe("IssuesView hand-ordered trackers", () => {
  it("adds a task into the status group it's added from", () => {
    render(<IssuesView />);
    // Only the local list's "To do" group can create (Linear's "Todo" can't).
    fireEvent.click(screen.getByRole("button", { name: "Add task" }));
    const input = screen.getByRole("textbox", { name: "New task title" });
    fireEvent.change(input, { target: { value: "Plan" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(createTask).toHaveBeenCalledWith({ listId: "lt_list", statusId: "todo", title: "Plan" }, expect.anything());
  });

  it("offers no inline add when only Linear is shown", () => {
    state.trackers = ["linear"];
    state.tasks = [linearTask];
    render(<IssuesView />);
    expect(screen.queryByRole("button", { name: "Add task" })).toBeNull();
  });

  it("nests a local sub-task under its parent, and folds it", () => {
    state.tasks = [local(1), local(2, { parentId: "lt_1" })];
    render(<IssuesView />);
    expect(screen.getByText("Local 2")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Hide sub-issues" }));
    expect(screen.queryByText("Local 2")).toBeNull();
  });

  it("leaves Linear sub-issues flat", () => {
    state.tasks = [task("lin1"), task("lin2", { parentId: "lin1" })];
    render(<IssuesView />);
    expect(screen.queryByRole("button", { name: "Hide sub-issues" })).toBeNull();
    expect(screen.getByText("Task lin2")).toBeTruthy();
  });

  it("drops a card before another with a new position", () => {
    localStorage.setItem("astryn.issues-view", JSON.stringify({ viewMode: "board", source: "local-tasks" }));
    state.tasks = [local(1), local(2), local(3)];
    render(<IssuesView />);
    dnd.onDragEnd?.({ active: { id: "lt_3" }, over: { id: "card:lt_1" } });
    expect(updateTask).toHaveBeenCalledWith({ id: "lt_3", patch: { position: 0 } });
  });

  it("changes status and position together when dropped into another column", () => {
    localStorage.setItem("astryn.issues-view", JSON.stringify({ viewMode: "board", source: "local-tasks" }));
    state.statuses = [
      { id: "lt_todo", name: "To do", type: "unstarted", color: "#999999", teamId: "lt_list" },
      { id: "lt_doing", name: "Doing", type: "started", color: "#d99a2b", teamId: "lt_list" },
    ];
    state.tasks = [local(1, { stateId: "lt_todo" }), local(2, { stateId: "lt_doing", stateName: "Doing", stateType: "started", position: 5 })];
    render(<IssuesView />);
    dnd.onDragEnd?.({ active: { id: "lt_1" }, over: { id: "card:lt_2" } });
    expect(updateTask).toHaveBeenCalledWith({ id: "lt_1", patch: { stateId: "lt_doing", position: 4 } });
  });
});
