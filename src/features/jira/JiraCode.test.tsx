// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, renderHook, screen } from "@testing-library/react";
import type { GithubPr } from "@/lib/commands";

const data = vi.hoisted(() => ({
  github: undefined as unknown[] | undefined,
  gitlab: undefined as unknown[] | undefined,
  codeHost: true,
}));
const setActiveView = vi.hoisted(() => vi.fn());
const dashboard = (prs: unknown[] | undefined) => ({ data: prs && { prs } });

vi.mock("@/lib/tabs", () => ({ useWorkspace: () => ({ setActiveView }) }));
vi.mock("@/lib/queries", async (original) => ({ ...(await original<object>()), useGithubPrs: () => dashboard(data.github) }));
vi.mock("@/lib/gitlabQueries", async (original) => ({ ...(await original<object>()), useGitlabMrs: () => dashboard(data.gitlab) }));
vi.mock("@/lib/bitbucketQueries", () => ({ useBitbucketPrs: () => dashboard(undefined) }));
vi.mock("@/lib/modules", async (original) => ({
  ...(await original<object>()),
  useModules: () => ({ hasCapability: () => data.codeHost }),
}));
vi.mock("@/features/drawer/TaskDetailView", () => ({
  DrawerSection: ({ title, children }: { title: string; children: React.ReactNode }) => <section aria-label={title}>{children}</section>,
}));

import { useRequestedPr } from "@/features/prs/requestedPr";
import { JiraCode } from "./JiraCode";

const pr = (number: number, over: Partial<GithubPr> = {}) =>
  ({
    id: `g/app#${number}`, bucket: "mine", repo: "g/app", number, title: `Change ${number}`, draft: false,
    mergeable: "mergeable", ciStatus: "none", reviewDecision: null, updatedAt: `2026-12-0${number}T00:00:00Z`,
    jiraIssues: [{ id: "jr_1", identifier: "PROJ-1" }], ...over,
  }) as GithubPr;

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  Object.assign(data, { github: undefined, gitlab: undefined, codeHost: true });
});

describe("JiraCode", () => {
  it("lists every merge request naming the ticket once, open ones first, with its pipeline", () => {
    data.gitlab = [
      pr(1, { bucket: "merged", updatedAt: "2026-12-09T00:00:00Z" }),
      pr(2, { ciStatus: "failure" }),
      pr(2, { ciStatus: "failure", bucket: "repo:g/app" }),
      pr(3, { jiraIssues: [] }),
    ];
    data.github = [pr(4, { id: "o/r#4", repo: "o/r", ciStatus: "success" })];
    render(<JiraCode ticketId="jr_1" identifier="PROJ-1" />);
    expect(screen.getAllByRole("button").map((b) => b.getAttribute("aria-label"))).toEqual([
      "Open Change 4, Open, Pipeline passed",
      "Open Change 2, CI failing, Pipeline failed",
      "Open Change 1, Merged",
    ]);
    expect(screen.getByText("g/app!2")).toBeTruthy();
    expect(screen.getByText("o/r#4")).toBeTruthy();
  });

  it("opens the merge request on its own page and closes the drawer", () => {
    data.gitlab = [pr(2)];
    const onNavigate = vi.fn();
    render(<JiraCode ticketId="jr_1" identifier="PROJ-1" onNavigate={onNavigate} />);
    fireEvent.click(screen.getByRole("button"));
    expect(setActiveView).toHaveBeenCalledWith("gitlab-mrs");
    expect(onNavigate).toHaveBeenCalled();
    expect(renderHook(() => useRequestedPr("gitlab")).result.current).toBe("g/app#2");
    expect(renderHook(() => useRequestedPr("github")).result.current).toBeNull();
  });

  it("says how to link when nothing matches, and hides without a code host", () => {
    data.gitlab = [];
    const { rerender } = render(<JiraCode ticketId="jr_1" identifier="PROJ-1" />);
    expect(screen.getByText(/Put PROJ-1 in a branch name or title/)).toBeTruthy();
    data.codeHost = false;
    rerender(<JiraCode ticketId="jr_1" identifier="PROJ-1" />);
    expect(screen.queryByLabelText("Merge requests")).toBeNull();
  });
});
