// @vitest-environment jsdom
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";

const detail = vi.hoisted(() => ({ value: undefined as unknown }));
const update = vi.hoisted(() => vi.fn());
const mutation = vi.hoisted(() => () => ({ mutate: vi.fn(), mutateAsync: vi.fn(), isPending: false }));

vi.mock("react-router-dom", () => ({ useSearchParams: () => [new URLSearchParams(), vi.fn()] }));
vi.mock("@/lib/tabs", () => ({ useWorkspace: () => ({ openIssueTab: vi.fn() }) }));
vi.mock("@/features/issues/IssueContextMenu", () => ({ useIssueMenu: () => ({ openMenu: vi.fn() }) }));
vi.mock("./DescriptionEditor", () => ({
  DescriptionEditor: ({ markdown, editable }: { markdown: string; editable: boolean }) => (
    <div data-testid="description" data-editable={String(editable)}>{markdown}</div>
  ),
  ReadOnlyDescription: ({ markdown }: { markdown: string }) => <p>{markdown}</p>,
  makeUserResolver: () => () => undefined,
}));
vi.mock("./comments/CommentComposer", () => ({ CommentComposer: () => <button type="button">Send comment</button> }));
vi.mock("@/features/local-tasks/QuickAdd", () => ({ QuickAdd: ({ label }: { label: string }) => <button type="button">{label}</button> }));
vi.mock("@/lib/taskQueries", () => ({ useUpdateTask: () => ({ mutate: update, mutateAsync: update }), useDeleteTask: mutation }));
vi.mock("@/lib/localTaskQueries", () => ({
  useLocalTaskDetail: () => ({ data: detail.value, isError: false }),
  useLocalTree: () => ({
    data: {
      spaces: [{ id: "lt_s", name: "Personal", position: 0 }],
      lists: [],
      statuses: [],
      sprints: [{ id: "lt_sp", spaceId: "lt_s", number: 1, name: "Sprint 1", startDate: null, endDate: null }],
      labels: [],
    },
  }),
  useLocalTasks: () => ({ data: [] }),
  useAddChecklistItem: mutation,
  useUpdateChecklistItem: mutation,
  useDeleteChecklistItem: mutation,
  useAddLocalAttachment: mutation,
  useDeleteLocalAttachment: mutation,
  useAddLocalComment: mutation,
  useUpdateLocalComment: mutation,
  useDeleteLocalComment: mutation,
  useCreateLocalLabel: mutation,
  useCreateLocalRelation: mutation,
  useDeleteLocalRelation: mutation,
}));

import { LocalTaskDetail } from "@/features/local-tasks/LocalTaskDetail";
import { TaskDetailView, type DetailModel } from "./TaskDetailView";

beforeAll(() => {
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} unobserve() {} });
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

const baseModel: DetailModel = {
  id: "x1",
  identifier: "X-1",
  title: "A read-only task",
  description: "Body",
  trail: "Elsewhere",
  url: null,
  branchName: null,
  providerName: "Elsewhere",
  parent: null,
  state: { id: "s1", type: "started", name: "Doing", color: "#d99a2b" },
  statuses: [{ id: "s1", name: "Doing", type: "started", color: "#d99a2b" }],
  priority: 2,
  assigneeId: null,
  assignees: [],
  dueDate: null,
  estimate: null,
  estimateOptions: [1, 2],
  cycle: null,
  labels: [{ id: "l1", name: "bug", color: "#ff0000" }],
  labelOptions: [],
  project: null,
  children: [],
  hasMoreChildren: false,
  relations: [],
  hasMoreRelations: false,
  attachments: [],
  attachmentsTruncated: false,
  timeline: [],
  hasMoreActivity: false,
  mentionUsers: [],
  onOpenLink: () => {},
  allowAttach: false,
};

describe("TaskDetailView", () => {
  it("renders read-only, with no edit controls, when the tracker passes no actions", () => {
    render(<TaskDetailView model={baseModel} mode="page" onClose={() => {}} />);
    expect((screen.getByLabelText("Issue title") as HTMLTextAreaElement).disabled).toBe(true);
    expect(screen.getByTestId("description").dataset.editable).toBe("false");
    expect(screen.getByText("Doing")).toBeTruthy();
    expect(screen.getByText("bug")).toBeTruthy();
    // Properties are plain readings, not menus.
    expect(screen.getByTitle("Status").closest("button")).toBeNull();
    expect(screen.getByTitle("Priority").closest("button")).toBeNull();
    expect(screen.queryByTitle("Add label")).toBeNull();
    expect(screen.queryByRole("button", { name: "Send comment" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Delete" })).toBeNull();
  });
});

describe("a local task in the neutral detail", () => {
  const task = {
    id: "lt_1", identifier: "TASK-1", title: "Write spec", description: "Outline it", dueDate: null, startedAt: null,
    priority: 3, url: "", stateId: "todo", stateName: "To do", stateType: "unstarted", stateColor: "#999999",
    assigneeId: "lt_me", assigneeName: "Me", teamId: "lt_l", teamKey: "TASK", projectId: "lt_s", projectName: "Personal",
    parentId: null, estimate: 2, cycleName: null, cycleNumber: null, milestoneName: null, linkCount: 0, prCount: 0,
    attachmentsTruncated: false, createdAt: "2026-10-01T00:00:00Z", updatedAt: "2026-10-01T00:00:00Z", labels: [],
    startDate: null, spaceId: "lt_s", sprintId: null, position: 1, listName: "Tasks", checklistDone: 1, checklistTotal: 2,
    statuses: [{ id: "todo", scopeId: "lt_s", name: "To do", category: "unstarted", color: "#999999", position: 0 }],
    subtasks: [],
    checklist: [
      { id: "c1", taskId: "lt_1", body: "Draft", done: true, position: 0 },
      { id: "c2", taskId: "lt_1", body: "Review", done: false, position: 1 },
    ],
    relations: [],
    comments: [{ id: "k1", taskId: "lt_1", body: "First note", createdAt: "2026-10-02T00:00:00Z", updatedAt: "2026-10-02T00:00:00Z" }],
    attachments: [],
    parent: null,
  };

  it("uses Linear's layout and adds the local-only fields beside it", () => {
    detail.value = task;
    render(<LocalTaskDetail id="lt_1" mode="drawer" onClose={() => {}} />);
    // The shared header, title, properties rail, activity and composer…
    expect(screen.getByText("TASK-1")).toBeTruthy();
    expect((screen.getByLabelText("Issue title") as HTMLTextAreaElement).value).toBe("Write spec");
    expect(screen.getByRole("complementary", { name: "Properties" })).toBeTruthy();
    expect(screen.getByTitle("Status")).toBeTruthy();
    expect(screen.getByTitle("Sprint")).toBeTruthy();
    expect(screen.getByTitle("Add label")).toBeTruthy();
    expect(screen.getByText("First note")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Send comment" })).toBeTruthy();
    // …plus the local-only start date, checklist and sub-issue add.
    expect(screen.getByTitle("Start date")).toBeTruthy();
    expect(screen.getByRole("button", { name: /^Checklist/ })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Add sub-issue" })).toBeTruthy();
  });
});
