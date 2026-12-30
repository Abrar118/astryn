// @vitest-environment jsdom
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";

const result = vi.hoisted(() => ({ value: undefined as unknown }));

vi.mock("react-router-dom", () => ({ useSearchParams: () => [new URLSearchParams(), vi.fn()] }));
vi.mock("@/lib/tabs", () => ({ useWorkspace: () => ({ openIssueTab: vi.fn() }) }));
vi.mock("@/features/issues/IssueContextMenu", () => ({ useIssueMenu: () => ({ openMenu: vi.fn() }) }));
vi.mock("@/features/drawer/DescriptionEditor", () => ({
  DescriptionEditor: ({ markdown, editable }: { markdown: string; editable: boolean }) => (
    <div data-testid="description" data-editable={String(editable)}>{markdown}</div>
  ),
  ReadOnlyDescription: ({ markdown }: { markdown: string }) => <p>{markdown}</p>,
  makeUserResolver: () => () => undefined,
}));
vi.mock("@/lib/jiraQueries", () => ({ useJiraIssueDetail: () => ({ data: result.value, isError: false }) }));

vi.mock("./JiraCode", () => ({ JiraCode: ({ identifier }: { identifier: string }) => <p>code for {identifier}</p> }));

import { JiraIssueDetail } from "./JiraIssueDetail";

beforeAll(() => {
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} unobserve() {} });
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

const detail = {
  id: "jr_1", identifier: "PROJ-1", title: "Fix login", description: "Steps to reproduce", dueDate: "2026-12-24",
  priority: 2, url: "https://acme.atlassian.net/browse/PROJ-1", stateId: "jr_3", stateName: "Doing", stateType: "started",
  stateColor: "#f2c94c", assigneeId: "jr_abc", assigneeName: "Ada", teamId: "jr_10", teamKey: "PROJ", parentId: null,
  cycleName: "Sprint 6", cycleNumber: 6, createdAt: "2026-11-01T09:00:00.000Z", updatedAt: "2026-12-05T10:00:00.000Z",
  labels: [{ id: "jr_label_x", name: "backend", color: null }], issueType: "Story", reporterName: "Bob", parent: null,
  subtasks: [], relations: [],
  comments: [{ id: "9", author: "Bob", body: "Looks good to me", createdAt: "2026-12-05T10:00:00.000Z", updatedAt: null }],
};

describe("JiraIssueDetail", () => {
  it("shows the ticket read-only: content and comments, no delete, no comment composer", () => {
    result.value = { source: "live", detail };
    render(<JiraIssueDetail id="jr_1" mode="page" onClose={() => {}} />);
    expect(screen.getAllByText("Fix login").length).toBeGreaterThan(0);
    expect(screen.getByText("Looks good to me")).toBeTruthy();
    expect(screen.getByText("code for PROJ-1")).toBeTruthy();
    expect(screen.getAllByText("Sprint 6").length).toBeGreaterThan(0);
    expect(screen.getAllByText("Bob").length).toBeGreaterThan(0);
    expect(screen.getByTestId("description").getAttribute("data-editable")).toBe("false");
    expect(screen.queryByRole("button", { name: /delete/i })).toBeNull();
    expect(screen.queryByRole("button", { name: /send comment|comment/i })).toBeNull();
    expect(screen.getByRole("button", { name: "Open in Jira" })).toBeTruthy();
  });

  it("says so when it is showing the cached copy", () => {
    result.value = { source: "cache", detail };
    render(<JiraIssueDetail id="jr_1" mode="drawer" onClose={() => {}} />);
    expect(screen.getByText(/last synced copy/)).toBeTruthy();
  });
});
