// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import type { GithubPr } from "@/lib/commands";

const openIssueTab = vi.hoisted(() => vi.fn());
vi.mock("@/lib/tabs", () => ({ useWorkspace: () => ({ openIssueTab }) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));

import { PrRow } from "./PrRow";

const base: GithubPr = {
  id: "o/r#42", bucket: "mine", repo: "o/r", number: 42, title: "Add widget", draft: false,
  mergeable: "mergeable", ciStatus: "success", reviewDecision: "changes_requested",
  authorLogin: "octocat", authorAvatar: "https://a/x.png", commentCount: 3, branch: "eng-9", baseBranch: "main",
  url: "https://x", linearIdentifier: "ENG-9", linearIssueId: "iss-1", updatedAt: "2026-06-20T00:00:00Z",
  mergedAt: null, additions: 120, deletions: 8, changedFiles: 5,
  linearStateName: null, linearStateType: null, linearStateColor: null, linearPriority: null, jiraIssues: [], reviewers: [],
};

afterEach(cleanup);

describe("PrRow", () => {
  it("opens the drawer selection from click and Enter", () => {
    const onOpen = vi.fn();
    render(<PrRow pr={base} onOpen={onOpen} />);
    const row = screen.getByRole("button", { name: /Add widget pull request/i });
    fireEvent.click(row);
    fireEvent.keyDown(row, { key: "Enter" });
    expect(onOpen).toHaveBeenCalledTimes(2);
    expect(onOpen.mock.calls[0][1]).toBe(row);
  });

  it("keeps independent actions outside the full-row selection button", () => {
    render(<PrRow pr={base} />);
    const row = screen.getByRole("button", {
      name: /Add widget pull request/i,
    });
    expect(within(row).queryByRole("button")).toBeNull();
    expect(screen.getByRole("button", { name: /Open ENG-9/i })).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: /Actions for Add widget/i }),
    ).toBeInTheDocument();
  });

  it("opens row actions from right click and the context-menu keyboard shortcut", () => {
    const onOpenMenu = vi.fn();
    render(<PrRow pr={base} onOpenMenu={onOpenMenu} />);
    const row = screen.getByRole("button", { name: /Add widget pull request/i });
    fireEvent.contextMenu(row, { clientX: 40, clientY: 60 });
    fireEvent.keyDown(row, { key: "F10", shiftKey: true });
    expect(onOpenMenu).toHaveBeenCalledTimes(2);
    expect(onOpenMenu.mock.calls[0][0]).toBe(base);
    expect(onOpenMenu.mock.calls[0][1]).toEqual({ x: 40, y: 60 });
  });

  it("shows core fields, avatar, relative time, and changes-requested badge", () => {
    render(<PrRow pr={base} />);
    expect(screen.getByText("Add widget")).toBeInTheDocument();
    expect(screen.getByText("#42")).toBeInTheDocument();
    expect(screen.getByText("octocat")).toBeInTheDocument();
    expect(screen.getByText("o/r")).toBeInTheDocument();
    expect(screen.getByText(/changes requested/i)).toBeInTheDocument();
    expect(screen.getByRole("img")).toHaveAttribute("src", "https://a/x.png");
    expect(screen.getByTestId("pr-updated").textContent).not.toBe("");
  });

  it("opens the linked Linear issue when the chip is clicked", () => {
    const onOpen = vi.fn();
    render(<PrRow pr={base} onOpen={onOpen} />);
    fireEvent.click(screen.getByRole("button", { name: /ENG-9/ }));
    expect(openIssueTab).toHaveBeenCalledWith("iss-1");
    expect(onOpen).not.toHaveBeenCalled();
  });

  it("opens each linked Jira ticket from its chip", () => {
    const ticket = (n: number) => ({ id: `jr_${n}`, identifier: `PROJ-${n}`, title: "Fix login", stateName: "Doing", stateType: "started", stateColor: "#fff" });
    const onOpen = vi.fn();
    render(<PrRow pr={{ ...base, jiraIssues: [ticket(1), ticket(2)] }} onOpen={onOpen} />);
    expect(screen.getByRole("button", { name: "Open PROJ-1" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Open PROJ-2" }));
    expect(openIssueTab).toHaveBeenCalledWith("jr_2");
    expect(onOpen).not.toHaveBeenCalled();
  });

  it("renders no Linear chip without a matched issue id", () => {
    render(<PrRow pr={{ ...base, linearIssueId: null }} />);
    expect(screen.queryByRole("button", { name: /ENG-9/ })).toBeNull();
  });

  it("shows a conflict badge only when conflicting", () => {
    const { rerender } = render(<PrRow pr={{ ...base, mergeable: "conflicting" }} />);
    expect(screen.getByText(/conflict/i)).toBeInTheDocument();
    rerender(<PrRow pr={{ ...base, mergeable: "mergeable" }} />);
    expect(screen.queryByText(/conflict/i)).toBeNull();
  });

  it("marks drafts with a legend and leaves open PRs unlabelled", () => {
    const { rerender } = render(<PrRow pr={{ ...base, reviewDecision: null }} />);
    expect(screen.queryByText("draft")).toBeNull();
    expect(screen.getByRole("button", { name: /Add widget pull request, open/i })).toBeInTheDocument();
    rerender(<PrRow pr={{ ...base, reviewDecision: null, draft: true }} />);
    expect(screen.getByText("draft")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Add widget pull request, draft/i })).toBeInTheDocument();
  });

  it("names the worst state on the row's health lamp", () => {
    const { rerender } = render(<PrRow pr={{ ...base, mergeable: "conflicting", ciStatus: "failure" }} />);
    expect(screen.getByRole("button", { name: /pull request, merge conflict/i })).toBeInTheDocument();
    rerender(<PrRow pr={{ ...base, ciStatus: "failure" }} />);
    expect(screen.getByRole("button", { name: /pull request, ci failing/i })).toBeInTheDocument();
    rerender(<PrRow pr={base} />);
    expect(screen.getByRole("button", { name: /pull request, changes requested/i })).toBeInTheDocument();
    rerender(<PrRow pr={{ ...base, reviewDecision: "approved" }} />);
    expect(screen.getByRole("button", { name: /pull request, approved/i })).toBeInTheDocument();
  });

  it.each([
    ["success", "CI passing"],
    ["failure", "CI failing"],
    ["pending", "CI pending"],
  ] as const)("renders a CI badge for %s", (ci, label) => {
    render(<PrRow pr={{ ...base, ciStatus: ci }} />);
    expect(screen.getByText(label)).toBeInTheDocument();
  });

  it.each(["none", null] as const)("renders no CI badge for %s", (ci) => {
    render(<PrRow pr={{ ...base, ciStatus: ci }} />);
    expect(screen.queryByText(/^CI /)).toBeNull();
  });

  it.each([
    ["approved", /approved/i],
    ["changes_requested", /changes requested/i],
    ["review_required", /review required/i],
  ] as const)("renders the %s review label", (decision, re) => {
    render(<PrRow pr={{ ...base, reviewDecision: decision }} />);
    expect(screen.getByText(re)).toBeInTheDocument();
  });

  it("renders no review label when null", () => {
    render(<PrRow pr={{ ...base, reviewDecision: null, reviewers: [] }} />);
    expect(screen.queryByText(/approved|changes requested|review required/i)).toBeNull();
  });

  it("shows the viewer's own review verdict over the aggregate decision", () => {
    // PR aggregate still says review_required, but the viewer requested changes.
    render(
      <PrRow
        pr={{
          ...base,
          reviewDecision: "review_required",
          reviewers: [{ login: "me", avatar: null, state: "changes_requested" }],
        }}
        viewerLogin="me"
      />,
    );
    expect(screen.getByText(/you requested changes/i)).toBeInTheDocument();
    expect(screen.queryByText(/review required/i)).toBeNull();
  });

  it("renders a diff stat with additions and deletions", () => {
    render(<PrRow pr={base} />);
    expect(screen.getByText("+120")).toBeInTheDocument();
    expect(screen.getByText("−8")).toBeInTheDocument();
  });

  it("shows the linked Linear issue state when present", () => {
    render(<PrRow pr={{ ...base, linearStateName: "In Review", linearStateType: "started", linearStateColor: "#f2c94c" }} />);
    expect(screen.getByText("In Review")).toBeInTheDocument();
  });
});
