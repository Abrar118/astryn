// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import type {
  AssistantBrief,
  AssistantStatus,
  DocsSource,
  GithubPr,
  IssueListItem,
  Notification,
  RankedItem,
  ScreenSwitch,
  SlackCatchup,
} from "@/lib/commands";

const setActiveView = vi.hoisted(() => vi.fn());
const setParams = vi.hoisted(() => vi.fn());
const useNotificationsCall = vi.hoisted(() => vi.fn());
const invalidateQueries = vi.hoisted(() => vi.fn());
const labelAttentionMock = vi.hoisted(() => vi.fn());
const runAssistantBriefMock = vi.hoisted(() => vi.fn());
const listAttentionMock = vi.hoisted(() => vi.fn());
const askAssistant = vi.hoisted(() => vi.fn());
const openGmailThreadMock = vi.hoisted(() => vi.fn((..._args: unknown[]) => Promise.resolve()));
const openGoogleChatMessageMock = vi.hoisted(() => vi.fn((..._args: unknown[]) => Promise.resolve()));
const openSlackMessageMock = vi.hoisted(() => vi.fn((..._args: unknown[]) => Promise.resolve()));
const openTeamsMessageMock = vi.hoisted(() => vi.fn((..._args: unknown[]) => Promise.resolve()));
const moduleOn = vi.hoisted(() => ({ current: (_id: string): boolean => true }));
const screensOff = vi.hoisted(() => ({ current: [] as ScreenSwitch[] }));

const assistantState = vi.hoisted(() => ({
  status: {
    data: {
      enabled: false,
      configured: false,
      router: "off",
      ourModel: null,
      ourModelLoaded: false,
      otherModel: null,
    } as AssistantStatus | undefined,
    isLoading: false,
    isError: false,
  },
  attention: {
    data: undefined as RankedItem[] | undefined,
    isLoading: false,
    isError: false,
  },
  brief: {
    data: null as AssistantBrief | null | undefined,
    isLoading: false,
    isError: false,
  },
}));

function issue(overrides: Partial<IssueListItem> = {}): IssueListItem {
  return {
    id: "issue-101",
    identifier: "GAM-101",
    title: "Finalize onboarding flow",
    description: null,
    dueDate: "2020-07-20",
    startedAt: null,
    priority: 1,
    url: "https://linear.app/issue/GAM-101",
    stateId: "state-1",
    stateName: "In Progress",
    stateType: "started",
    stateColor: "#818cf8",
    assigneeId: "viewer",
    assigneeName: "Abrar",
    teamId: "team-1",
    teamKey: "GAM",
    projectId: null,
    projectName: null,
    parentId: null,
    estimate: null,
    cycleName: null,
    cycleNumber: null,
    milestoneName: null,
    linkCount: 0,
    prCount: 1,
    attachmentsTruncated: false,
    createdAt: "2026-07-20T10:00:00Z",
    updatedAt: "2026-07-25T10:00:00Z",
    labels: [],
    ...overrides,
  };
}

function pr(overrides: Partial<GithubPr> = {}): GithubPr {
  return {
    id: "gam/app#218",
    bucket: "needs_review",
    repo: "gam/app",
    number: 218,
    title: "Billing retry policy",
    draft: false,
    mergeable: "mergeable",
    ciStatus: "success",
    reviewDecision: "review_required",
    authorLogin: "rafi",
    authorAvatar: null,
    commentCount: 2,
    branch: "gam-101",
    baseBranch: "main",
    url: "https://github.com/gam/app/pull/218",
    linearIdentifier: "GAM-101",
    linearIssueId: "issue-101",
    updatedAt: "2026-07-25T10:00:00Z",
    mergedAt: null,
    additions: 20,
    deletions: 3,
    changedFiles: 2,
    linearStateName: "In Progress",
    linearStateType: "started",
    linearStateColor: "#818cf8",
    linearPriority: 1,
    reviewers: [],
    jiraIssues: [],
    ...overrides,
  };
}

function notification(overrides: Partial<Notification> = {}): Notification {
  return {
    id: "notification-1",
    kind: "issueCommentMention",
    createdAt: "2026-07-25T10:00:00Z",
    read: false,
    actorName: "Rafi",
    issueId: "issue-101",
    issueIdentifier: "GAM-101",
    issueTitle: "Finalize onboarding flow",
    issueStateType: "started",
    issueStateColor: "#818cf8",
    issueProjectName: null,
    ...overrides,
  };
}

const catchup: SlackCatchup = {
  conversations: [{
    id: "dm-1",
    kind: "dm",
    name: "Nadia",
    partnerUserId: "user-1",
    unreadCount: 2,
    hasMention: true,
    unreadThreads: 1,
    latestTs: "100.1",
    latestSnippet: "Can you review this?",
  }],
  mentions: [{
    conversationId: "dm-1",
    ts: "100.1",
    threadTs: null,
    userId: "user-1",
    userName: "Nadia",
    userAvatar: null,
    text: "Can you review this?",
    isMention: true,
    linearIdentifier: "GAM-101",
    linearIssueId: "issue-101",
    createdAt: "2026-07-25T10:00:00Z",
  }],
  threads: [{
    conversationId: "dm-1",
    conversationName: "Nadia",
    threadTs: "100.0",
    unreadReplies: 1,
    hasMention: true,
    latestTs: "100.1",
  }],
  lastSyncedAt: "2026-07-25T10:00:00Z",
};

const docsSource: DocsSource = {
  id: "gam/docs@main",
  kind: "github",
  name: "Product docs",
  owner: "gam",
  repo: "docs",
  branch: "main",
  location: null,
  url: "https://github.com/gam/docs",
  lastSyncedAt: "2026-07-25T09:00:00Z",
  fileCount: 42,
  truncated: false,
  available: true,
};

const queryState = vi.hoisted(() => ({
  issues: {
    data: [] as IssueListItem[] | undefined,
    isLoading: false,
    isError: false,
  },
  me: {
    data: { viewerId: "viewer", viewerName: "Abrar" } as {
      viewerId: string;
      viewerName: string;
    } | null | undefined,
    isLoading: false,
    isError: false,
  },
  connectionStatus: {
    data: { state: "connected", name: "Abrar" } as
      | { state: "connected"; name: string }
      | { state: "unverified" }
      | { state: "not_configured" }
      | undefined,
    isLoading: false,
    isError: false,
  },
  notifications: {
    data: { notifications: [] as Notification[], hasMore: false } as {
      notifications: Notification[];
      hasMore: boolean;
    } | undefined,
    isLoading: false,
    isError: false,
  },
  githubStatus: {
    data: { state: "connected", login: "abrar" } as const,
    isLoading: false,
    isError: false,
  },
  githubPrs: {
    data: { prs: [] as GithubPr[], meta: [] } as {
      prs: GithubPr[];
      meta: { lastSyncedAt: string | null }[];
    } | undefined,
    isLoading: false,
    isError: false,
  },
  slackStatus: {
    data: { state: "connected", workspaceName: "GAM", userName: "Abrar" } as const,
    isLoading: false,
    isError: false,
  },
  slackCatchup: {
    data: undefined as SlackCatchup | undefined,
    isLoading: false,
    isError: false,
  },
  docsStatus: {
    data: { tokenPresent: true, sourceCount: 1 },
    isLoading: false,
    isError: false,
  },
  docsSources: {
    data: [] as DocsSource[] | undefined,
    isLoading: false,
    isError: false,
  },
}));

vi.mock("@/lib/taskQueries", () => ({
  useTasks: () => queryState.issues,
  useViewer: () => ({
    ids: {},
    viewerIds: queryState.me.data ? [queryState.me.data.viewerId] : [],
    name: queryState.me.data?.viewerName ?? null,
    isLoading: queryState.me.isLoading,
    isError: queryState.me.isError,
  }),
}));

vi.mock("@/lib/queries", () => ({
  useConnectionStatus: () => queryState.connectionStatus,
  useNotifications: (options?: unknown) => {
    useNotificationsCall(options);
    return queryState.notifications;
  },
  useGithubStatus: () => queryState.githubStatus,
  useGithubPrs: () => queryState.githubPrs,
  useSlackStatus: () => queryState.slackStatus,
  useSlackCatchup: () => queryState.slackCatchup,
  useDocsStatus: () => queryState.docsStatus,
  useDocsSources: () => queryState.docsSources,
}));

// The later sources are off unless a test turns them on.
const LATER = ["gitlab", "google-chat", "google-calendar"];
vi.mock("@/lib/gitlabQueries", () => ({
  useGitlabMrs: () => ({ data: undefined, isError: false, isLoading: false }),
  useGitlabStatus: () => ({ data: undefined, isError: false, isLoading: false }),
}));
vi.mock("@/lib/googleQueries", () => ({
  useGoogleChatCatchup: () => ({ data: undefined, isError: false }),
  useGoogleEvents: () => ({ data: undefined, isError: false }),
  useGoogleReady: () => ({ ready: false, needsReconnect: false, loaded: false }),
}));
vi.mock("@tanstack/react-query", async (orig) => ({
  ...(await orig<typeof import("@tanstack/react-query")>()),
  useQueryClient: () => ({ invalidateQueries }),
}));

vi.mock("@/lib/commands", async (orig) => ({
  ...(await orig<typeof import("@/lib/commands")>()),
  labelAttention: (...args: unknown[]) => labelAttentionMock(...args),
  runAssistantBrief: (...args: unknown[]) => runAssistantBriefMock(...args),
  listAttention: (...args: unknown[]) => listAttentionMock(...args),
}));

vi.mock("@/lib/assistantQueries", async (orig) => ({
  ...(await orig<typeof import("@/lib/assistantQueries")>()),
  useAssistantStatus: () => assistantState.status,
  useAttention: () => {
    if (moduleOn.current("llm") && assistantState.status.data?.enabled) {
      listAttentionMock();
    }
    return assistantState.attention;
  },
  useBrief: () => assistantState.brief,
}));

vi.mock("@/lib/assistantPanel", () => ({
  useAssistantPanel: () => ({
    open: false,
    setOpen: vi.fn(),
    toggle: vi.fn(),
    ask: askAssistant,
    takeSeed: vi.fn(() => null),
    seedVersion: 0,
  }),
}));

vi.mock("./openMessage", async (orig) => ({
  ...(await orig<typeof import("./openMessage")>()),
  openGmailThread: (...args: unknown[]) => openGmailThreadMock(...args),
  openGoogleChatMessage: (...args: unknown[]) => openGoogleChatMessageMock(...args),
  openSlackMessage: (...args: unknown[]) => openSlackMessageMock(...args),
  openTeamsMessage: (...args: unknown[]) => openTeamsMessageMock(...args),
}));

vi.mock("@/lib/modules", async (orig) => ({
  ...(await orig<typeof import("@/lib/modules")>()),
  useModules: () => ({ isActive: (id: string) => moduleOn.current(id), hasCapability: () => true, disabledScreens: screensOff.current, ready: true }),
}));
vi.mock("@/lib/tabs", () => ({
  useWorkspace: () => ({ setActiveView }),
}));

vi.mock("react-router-dom", () => ({
  useSearchParams: () => [new URLSearchParams(), setParams],
}));

import { DashboardPage } from "./DashboardPage";

function setPopulatedFixtures() {
  queryState.connectionStatus = { data: { state: "connected", name: "Abrar" }, isLoading: false, isError: false };
  queryState.issues = { data: [issue()], isLoading: false, isError: false };
  queryState.me = {
    data: { viewerId: "viewer", viewerName: "Abrar" },
    isLoading: false,
    isError: false,
  };
  queryState.notifications = {
    data: { notifications: [notification()], hasMore: false },
    isLoading: false,
    isError: false,
  };
  queryState.githubPrs = {
    data: { prs: [pr()], meta: [] },
    isLoading: false,
    isError: false,
  };
  queryState.slackCatchup = { data: catchup, isLoading: false, isError: false };
  queryState.docsSources = { data: [docsSource], isLoading: false, isError: false };
}

beforeEach(() => {
  localStorage.clear();
  setPopulatedFixtures();
  setActiveView.mockReset();
  setParams.mockReset();
  useNotificationsCall.mockReset();
  invalidateQueries.mockReset();
  labelAttentionMock.mockReset().mockResolvedValue(undefined);
  runAssistantBriefMock.mockReset();
  listAttentionMock.mockReset();
  askAssistant.mockReset();
  openGmailThreadMock.mockClear();
  openGoogleChatMessageMock.mockClear();
  openSlackMessageMock.mockClear();
  openTeamsMessageMock.mockClear();
  assistantState.status = {
    data: {
      enabled: false,
      configured: false,
      router: "off",
      ourModel: null,
      ourModelLoaded: false,
      otherModel: null,
    },
    isLoading: false,
    isError: false,
  };
  assistantState.attention = { data: undefined, isLoading: false, isError: false };
  assistantState.brief = { data: null, isLoading: false, isError: false };
  moduleOn.current = (id) => !LATER.includes(id);
  screensOff.current = [];
});

afterEach(() => {
  vi.useRealTimers();
  cleanup();
});

const readout = (label: string) => screen.queryByRole("button", { name: new RegExp(`^${label}:`) });

describe("DashboardPage module gating", () => {
  it("shows the quiet empty state when no source module is on", () => {
    moduleOn.current = () => false;
    render(<DashboardPage />);
    expect(screen.getByText(/No modules are on/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Open Settings" }));
    expect(setActiveView).toHaveBeenCalledWith("settings");
    expect(readout("Overdue")).toBeNull();
  });

  it("drops the Inbox readout and items while Linear is off", () => {
    moduleOn.current = (id) => id !== "linear" && !LATER.includes(id);
    render(<DashboardPage />);
    expect(readout("Inbox")).toBeNull();
    expect(readout("Mentions")).toBeTruthy();
    expect(useNotificationsCall).toHaveBeenCalledWith({ enabled: false });
  });

  it("shows one readout per active source and nothing for sources that are off", () => {
    const labels = () => within(screen.getByRole("list", { name: "Counts" }))
      .getAllByRole("button").map((b) => b.getAttribute("aria-label")?.split(":")[0]);
    const { unmount } = render(<DashboardPage />);
    expect(labels()).toEqual(["Reviews", "Inbox", "Mentions"]);
    unmount();
    moduleOn.current = (id) => id === "github";
    render(<DashboardPage />);
    expect(labels()).toEqual(["Reviews"]);
  });

  it("links Overdue to Issues when shown, else Calendar", () => {
    const { unmount } = render(<DashboardPage />);
    fireEvent.click(readout("Overdue")!);
    expect(setActiveView).toHaveBeenLastCalledWith("list");
    unmount();
    screensOff.current = [
      { module: "linear", screen: "list" },
      { module: "local-tasks", screen: "list" },
      { module: "jira", screen: "list" },
      { module: "google-tasks", screen: "list" },
    ];
    render(<DashboardPage />);
    fireEvent.click(readout("Overdue")!);
    expect(setActiveView).toHaveBeenLastCalledWith("calendar");
  });

  it("always opens Calendar from the This week section link", () => {
    render(<DashboardPage />);
    fireEvent.click(screen.getByRole("button", { name: "Open calendar" }));
    expect(setActiveView).toHaveBeenCalledWith("calendar");
  });

  it("drops the readouts, dial and agenda of modules that are off", () => {
    moduleOn.current = (id) => id === "github";
    render(<DashboardPage />);
    expect(readout("Reviews")).toBeTruthy();
    for (const label of ["Overdue", "Inbox", "Mentions"]) expect(readout(label)).toBeNull();
    expect(screen.queryByRole("group", { name: "Due in the next 7 days" })).toBeNull();
    expect(screen.queryByRole("heading", { name: "This week" })).toBeNull();
  });
});

describe("DashboardPage", () => {
  it("renders the date, counts and the attention queue", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-07-26T06:00:00Z"));
    render(<DashboardPage />);
    expect(screen.getByRole("heading", { level: 1, name: "Sunday, July 26" })).toBeTruthy();
    expect(within(readout("Overdue")!).getByText("1")).toBeTruthy();
    const queue = screen.getByRole("list", { name: "Needs you" });
    expect(within(queue).getAllByText("GAM-101").length).toBeGreaterThan(0);
    expect(within(queue).getByText("Overdue since Jul 20")).toBeTruthy();
  });

  it("observes notifications without starting their live provider request", () => {
    render(<DashboardPage />);
    expect(useNotificationsCall).toHaveBeenCalledWith({ enabled: false });
  });

  it("shows Inbox as not cached instead of reporting a false zero", () => {
    queryState.notifications = {
      data: undefined,
      isLoading: false,
      isError: false,
    };
    render(<DashboardPage />);
    const inbox = screen.getByRole("button", { name: "Inbox: not cached. Ask the assistant what needs an answer" });
    expect(within(inbox).getByText("—")).toBeTruthy();
  });

  it("opens the assistant with the unanswered question when clicking the Inbox or Mentions readout", () => {
    render(<DashboardPage />);
    fireEvent.click(readout("Inbox")!);
    expect(askAssistant).toHaveBeenCalledWith("What do I need to answer?");
    askAssistant.mockReset();
    fireEvent.click(readout("Mentions")!);
    expect(askAssistant).toHaveBeenCalledWith("What do I need to answer?");
  });

  it("offers setup instead of a zero when GitHub or Slack is not connected", () => {
    const github = queryState.githubStatus;
    const slackStatus = queryState.slackStatus;
    queryState.githubStatus = { data: { state: "not_configured" }, isLoading: false, isError: false } as never;
    queryState.slackStatus = { data: { state: "not_configured" }, isLoading: false, isError: false } as never;
    try {
      render(<DashboardPage />);
      const reviews = screen.getByRole("button", { name: "Reviews: not connected. Open pull requests" });
      expect(within(reviews).getByText("set up")).toBeTruthy();
      expect(screen.getByRole("button", { name: /^Mentions: not connected/ })).toBeTruthy();
      fireEvent.click(reviews);
      expect(setActiveView).toHaveBeenCalledWith("settings");
    } finally {
      queryState.githubStatus = github;
      queryState.slackStatus = slackStatus;
    }
  });

  it("asks to set up Linear instead of showing an empty Inbox count", () => {
    queryState.connectionStatus = { data: { state: "not_configured" }, isLoading: false, isError: false };
    render(<DashboardPage />);
    const inbox = screen.getByRole("button", { name: "Inbox: not connected. Set up Linear" });
    expect(within(inbox).getByText("set up")).toBeTruthy();
    fireEvent.click(inbox);
    expect(setActiveView).toHaveBeenCalledWith("settings");
  });

  it("draws the week as a dial with one stop per day", () => {
    render(<DashboardPage />);
    const dial = screen.getByRole("group", { name: "Due in the next 7 days" });
    expect(within(dial).getAllByRole("button")).toHaveLength(7);
    expect(within(dial).getByRole("button", { name: /^Today, / })).toBeTruthy();
  });

  it("recalculates Dhaka date metrics after midnight while mounted", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-07-26T17:59:30Z"));
    queryState.issues = {
      data: [issue({ dueDate: "2026-07-26" })],
      isLoading: false,
      isError: false,
    };

    render(<DashboardPage />);
    expect(within(readout("Overdue")!).getByText("0")).toBeTruthy();

    act(() => {
      vi.advanceTimersByTime(60_000);
    });
    expect(within(readout("Overdue")!).getByText("1")).toBeTruthy();
    expect(screen.getByText(/Monday, July 27/)).toBeTruthy();
  });

  it("does not turn an unavailable uncached source into zero or a calm queue", () => {
    queryState.issues = { data: undefined, isLoading: false, isError: true };
    queryState.notifications = {
      data: { notifications: [], hasMore: false },
      isLoading: false,
      isError: false,
    };
    queryState.githubPrs = {
      data: { prs: [], meta: [] },
      isLoading: false,
      isError: false,
    };
    queryState.slackCatchup = {
      data: { conversations: [], mentions: [], threads: [], lastSyncedAt: null },
      isLoading: false,
      isError: false,
    };

    render(<DashboardPage />);
    expect(within(readout("Overdue")!).getByText("—")).toBeTruthy();
    expect(screen.getByText("Some caches are unavailable")).toBeTruthy();
    expect(screen.queryByText("Nothing urgent right now")).toBeNull();
  });

  it("uses the local Linear connection state instead of inferring setup from viewer cache", () => {
    queryState.connectionStatus = {
      data: { state: "unverified" },
      isLoading: false,
      isError: false,
    };
    queryState.me = { data: null, isLoading: false, isError: false };

    render(<DashboardPage />);
    expect(screen.getByRole("button", {
      name: /Linear Cached: Connection not verified/i,
    })).toBeTruthy();
  });

  it("opens a Linear attention item in the issue drawer", () => {
    render(<DashboardPage />);
    fireEvent.click(screen.getByRole("button", { name: "Open GAM-101" }));
    expect(setParams).toHaveBeenCalledWith({ issue: "issue-101" });
  });

  it("gives the queue one tab stop and moves through it with j / k", () => {
    render(<DashboardPage />);
    const rows = within(screen.getByRole("list", { name: "Needs you" })).getAllByRole("button", { name: /^Open/ });
    expect(rows.length).toBeGreaterThan(1);
    expect(rows.filter((r) => r.tabIndex === 0)).toHaveLength(1);
    rows[0].focus();
    fireEvent.keyDown(rows[0], { key: "j" });
    expect(document.activeElement).toBe(rows[1]);
    expect(rows[1].tabIndex).toBe(0);
    fireEvent.keyDown(rows[1], { key: "k" });
    expect(document.activeElement).toBe(rows[0]);
  });

  const names = (list: string) => {
    const el = screen.queryByRole("list", { name: list });
    return el ? within(el).queryAllByRole("button", { name: /^Open/ }).map((b) => b.getAttribute("aria-label")) : [];
  };

  it("lists what arrived since the last look on its own", () => {
    vi.useFakeTimers();
    const first = render(<DashboardPage />);
    // A first run has nothing to compare with.
    expect(screen.queryByText("New since you last looked")).toBeNull();
    vi.advanceTimersByTime(5_000);
    first.unmount();

    queryState.githubPrs = {
      data: { prs: [pr(), pr({ id: "gam/app#300", number: 300 })], meta: [] }, isLoading: false, isError: false,
    };
    render(<DashboardPage />);
    expect(names("New since you last looked")).toEqual(["Open github gam/app #300"]);
    expect(names("Needs you")).not.toContain("Open github gam/app #300");
    // The mark stays while you look, and goes once you leave the window.
    act(() => { vi.advanceTimersByTime(5_000); });
    expect(names("New since you last looked")).toHaveLength(1);
    act(() => { window.dispatchEvent(new Event("blur")); });
    expect(names("New since you last looked")).toHaveLength(0);
    expect(names("Needs you")).toContain("Open github gam/app #300");
  });

  it("dismisses an item until it changes, and restores it", () => {
    const name = "Open github gam/app #218";
    const { unmount } = render(<DashboardPage />);
    fireEvent.click(screen.getByRole("button", { name: "Dismiss gam/app #218" }));
    expect(names("Needs you")).not.toContain(name);
    fireEvent.click(screen.getByRole("button", { name: "1 dismissed" }));
    fireEvent.click(screen.getByRole("button", { name: "Restore gam/app #218" }));
    expect(names("Needs you")).toContain(name);

    // By keyboard: x dismisses the focused row and the next one takes focus.
    const row = screen.getByRole("button", { name });
    row.focus();
    fireEvent.keyDown(row, { key: "x" });
    expect(names("Needs you")).not.toContain(name);
    expect(document.activeElement?.getAttribute("aria-label")).toMatch(/^Open/);
    unmount();

    render(<DashboardPage />);
    expect(names("Needs you")).not.toContain(name);
    cleanup();
    queryState.githubPrs = {
      data: { prs: [pr({ updatedAt: "2026-07-27T10:00:00Z" })], meta: [] }, isLoading: false, isError: false,
    };
    render(<DashboardPage />);
    expect([...names("Needs you"), ...names("New since you last looked")]).toContain(name);
  });

  it("shows my in-progress tickets with their merge request, and marks a newly assigned one", () => {
    vi.useFakeTimers();
    const ticket = (n: number) => issue({ id: `jr_${n}`, identifier: `PROJ-${n}`, title: `Ticket ${n}`, stateType: "started", dueDate: null });
    const jiraIssues = [{ id: "jr_1", identifier: "PROJ-1", title: "x", stateName: null, stateType: "started", stateColor: "" }];
    queryState.issues = { data: [ticket(1)], isLoading: false, isError: false };
    queryState.githubPrs = {
      data: { prs: [pr({ bucket: "mine", ciStatus: "failure", jiraIssues })], meta: [] }, isLoading: false, isError: false,
    };
    const first = render(<DashboardPage />);
    const list = () => within(screen.getByRole("list", { name: "My tickets" }));
    expect(list().getByText("Pipeline failed")).toBeInTheDocument();
    expect(list().queryByText("new")).toBeNull();
    vi.advanceTimersByTime(5_000);
    first.unmount();

    queryState.issues = { data: [ticket(1), ticket(2)], isLoading: false, isError: false };
    render(<DashboardPage />);
    const rows = list().getAllByRole("button");
    expect(rows[0].textContent).toContain("Ticket 2new");
    expect(rows[1].textContent).not.toContain("new");
    fireEvent.click(rows[0]);
    expect(setParams).toHaveBeenCalledWith({ issue: "jr_2" });
  });

  it("keeps overdue work out of the week agenda", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-07-26T06:00:00Z"));
    queryState.issues = {
      data: [issue(), issue({ id: "issue-102", identifier: "GAM-102", dueDate: "2026-07-28" })],
      isLoading: false,
      isError: false,
    };
    render(<DashboardPage />);
    expect(screen.getByRole("button", { name: "Open GAM-102 from this week" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Open GAM-101 from this week" })).toBeNull();
  });

  it("navigates from the reviews readout to pull requests", () => {
    render(<DashboardPage />);
    fireEvent.click(readout("Reviews")!);
    expect(setActiveView).toHaveBeenCalledWith("prs");
  });

  it("keeps cached task content visible while Slack is loading", () => {
    queryState.slackCatchup = { data: undefined, isLoading: true, isError: false };
    render(<DashboardPage />);
    expect(screen.getAllByText("GAM-101").length).toBeGreaterThan(0);
    expect(within(readout("Mentions")!).getByText("—")).toBeTruthy();
  });

  it("renders a calm empty attention state", () => {
    queryState.issues = { data: [], isLoading: false, isError: false };
    queryState.notifications = {
      data: { notifications: [], hasMore: false },
      isLoading: false,
      isError: false,
    };
    queryState.githubPrs = {
      data: { prs: [], meta: [] },
      isLoading: false,
      isError: false,
    };
    queryState.slackCatchup = { data: {
      conversations: [],
      mentions: [],
      threads: [],
      lastSyncedAt: null,
    }, isLoading: false, isError: false };

    render(<DashboardPage />);
    expect(screen.getByText("Nothing urgent right now")).toBeTruthy();
  });

  it("does not claim the attention queue is empty while caches are loading", () => {
    queryState.issues = { data: [], isLoading: true, isError: false };
    queryState.notifications = {
      data: { notifications: [], hasMore: false },
      isLoading: true,
      isError: false,
    };
    queryState.githubPrs = {
      data: { prs: [], meta: [] },
      isLoading: true,
      isError: false,
    };
    queryState.slackCatchup = { data: undefined, isLoading: true, isError: false };

    render(<DashboardPage />);
    expect(screen.getByText("Reading cached attention…")).toBeTruthy();
    expect(screen.queryByText("Nothing urgent right now")).toBeNull();
  });

  it("marks a provider source unavailable when its cached read fails", () => {
    queryState.githubPrs = {
      data: { prs: [], meta: [] },
      isLoading: false,
      isError: true,
    };
    render(<DashboardPage />);
    expect(screen.getByRole("button", { name: /GitHub Unavailable/i })).toBeTruthy();
  });
});

describe("DashboardPage assistant integration", () => {
  const enableAssistant = () => {
    assistantState.status = {
      data: {
        enabled: true,
        configured: true,
        router: "ready",
        ourModel: "Qwen",
        ourModelLoaded: true,
        otherModel: null,
      },
      isLoading: false,
      isError: false,
    };
  };

  const rankedItem = (overrides: Partial<RankedItem> = {}): RankedItem => ({
    key: "mail:acct1:thread-1",
    version: "v1",
    source: "mail",
    context: "Ada",
    title: "Budget review",
    detail: "Unread",
    rank: 3,
    sortAt: "2026-12-30T03:00:00Z",
    priority: "urgent",
    reason: "Blocking release",
    action: "Reply today",
    labelled: null,
    ...overrides,
  });

  it("keeps the usual list and skips attention calls when the assistant is off", () => {
    render(<DashboardPage />);
    expect(listAttentionMock).not.toHaveBeenCalled();
    expect(screen.queryByRole("heading", { name: "Brief" })).toBeNull();
    expect(screen.queryByText(/Ordered by Qwen/)).toBeNull();
    const queue = screen.getByRole("list", { name: "Needs you" });
    expect(within(queue).getByText("Overdue since Jul 20")).toBeTruthy();
    expect(screen.getByText("j / k to move · enter to open · x to dismiss")).toBeTruthy();
  });

  it("falls back to the usual order with an error line when attention fails", () => {
    enableAssistant();
    assistantState.attention = { data: undefined, isLoading: false, isError: true };
    render(<DashboardPage />);
    expect(screen.getByText("The assistant's order isn't available. Showing the usual order.")).toBeTruthy();
    expect(screen.getByText("Overdue since Jul 20")).toBeTruthy();
    expect(screen.queryByText(/Ordered by Qwen/)).toBeNull();
  });

  it("shows assistant order label, reason/action, and navigates mail and bitbucket rows", () => {
    enableAssistant();
    assistantState.brief = {
      data: {
        day: "2026-12-30",
        content: "Focus on budget review.",
        byModel: false,
        createdAt: "2026-12-30T03:02:00Z",
      },
      isLoading: false,
      isError: false,
    };
    assistantState.attention = {
      data: [
        rankedItem(),
        rankedItem({
          key: "pr:bitbucket:ws/repo:7",
          source: "pr",
          context: "ws/repo #7",
          title: "Fix retry",
          detail: "Review requested",
          priority: "today",
          reason: null,
          action: null,
        }),
      ],
      isLoading: false,
      isError: false,
    };
    render(<DashboardPage />);
    expect(screen.getByText("Ordered by Qwen, 09:02")).toBeTruthy();
    expect(screen.getByText("Blocking release · Reply today")).toBeTruthy();
    expect(screen.getByText("j / k to move · enter to open · x to dismiss · u / n to label")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Open mail Ada" }));
    expect(openGmailThreadMock).toHaveBeenCalledWith("acct1", "thread-1");
    expect(setActiveView).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Open bitbucket ws/repo #7" }));
    expect(setActiveView).toHaveBeenCalledWith("bitbucket-prs");
  });

  it("labels rows via buttons and u/n keys without opening the row", async () => {
    enableAssistant();
    assistantState.attention = {
      data: [rankedItem({ labelled: true })],
      isLoading: false,
      isError: false,
    };
    render(<DashboardPage />);

    const row = screen.getByRole("button", { name: "Open mail Ada" });
    const urgentBtn = screen.getByRole("button", { name: "Urgent" });
    const notUrgentBtn = screen.getByRole("button", { name: "Not urgent" });
    expect(urgentBtn.getAttribute("aria-pressed")).toBe("true");
    expect(notUrgentBtn.getAttribute("aria-pressed")).toBe("false");

    fireEvent.click(notUrgentBtn);
    expect(labelAttentionMock).toHaveBeenCalledWith("mail:acct1:thread-1", false);
    expect(setActiveView).not.toHaveBeenCalled();
    expect(setParams).not.toHaveBeenCalled();

    await act(async () => {
      await Promise.resolve();
    });
    expect(invalidateQueries).toHaveBeenCalledWith({ queryKey: ["assistant", "attention"] });
    expect(invalidateQueries).toHaveBeenCalledWith({ queryKey: ["assistant", "label-stats"] });

    labelAttentionMock.mockClear();
    row.focus();
    fireEvent.keyDown(row, { key: "u" });
    expect(labelAttentionMock).toHaveBeenCalledWith("mail:acct1:thread-1", true);
    fireEvent.keyDown(row, { key: "n" });
    expect(labelAttentionMock).toHaveBeenCalledWith("mail:acct1:thread-1", false);
    expect(setActiveView).not.toHaveBeenCalled();
  });

  it("exposes skipped rows behind a toggle button", () => {
    enableAssistant();
    assistantState.attention = {
      data: [
        rankedItem({ key: "mail:acct1:keep", context: "Boss", title: "Urgent note", priority: "today" }),
        rankedItem({ key: "mail:acct1:skip-1", context: "Newsletter", title: "Weekly digest", priority: "ignore", rank: 4 }),
      ],
      isLoading: false,
      isError: false,
    };
    render(<DashboardPage />);
    expect(screen.queryByText("Weekly digest")).toBeNull();
    const toggle = screen.getByRole("button", { name: "1 the assistant would skip" });
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    const skippedList = screen.getByRole("list", { name: "Skipped by the assistant" });
    expect(within(skippedList).getByText("Weekly digest")).toBeTruthy();
  });

  it("renders empty brief state, persists collapse, and confirms before replacing another model", async () => {
    enableAssistant();
    assistantState.attention = { data: [], isLoading: false, isError: false };
    assistantState.brief = { data: null, isLoading: false, isError: false };
    render(<DashboardPage />);
    expect(screen.getByText("No brief yet.")).toBeTruthy();

    let rejectFirst!: (err: unknown) => void;
    runAssistantBriefMock.mockImplementationOnce(
      () => new Promise((_, reject) => {
        rejectFirst = reject;
      }),
    );
    const updateBtn = screen.getByRole("button", { name: "Update" });
    fireEvent.click(updateBtn);
    expect(runAssistantBriefMock).toHaveBeenCalledTimes(1);
    expect(runAssistantBriefMock).toHaveBeenCalledWith(false);
    expect(screen.getByRole("button", { name: "Working…" })).toHaveProperty("disabled", true);

    await act(async () => {
      rejectFirst("Another model is loaded: Mistral-7B");
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(screen.getByText("Mistral-7B is loaded. Replace it?")).toBeTruthy();
    expect(runAssistantBriefMock).toHaveBeenCalledTimes(1);

    runAssistantBriefMock.mockResolvedValueOnce({
      day: "2026-12-30",
      content: "Updated brief",
      byModel: true,
      createdAt: "2026-12-30T03:05:00Z",
    });
    fireEvent.click(screen.getByRole("button", { name: "Replace" }));
    expect(runAssistantBriefMock).toHaveBeenCalledTimes(2);
    expect(runAssistantBriefMock).toHaveBeenLastCalledWith(true);

    await act(async () => {
      await Promise.resolve();
    });
    expect(invalidateQueries).toHaveBeenCalledWith({ queryKey: ["assistant", "brief"] });

    const collapseBtn = screen.getByRole("button", { name: "Collapse brief" });
    fireEvent.click(collapseBtn);
    expect(localStorage.getItem("astryn.briefCollapsed")).toBe("true");
    expect(screen.queryByText("No brief yet.")).toBeNull();
  });

  it("renders HTML in brief content and row reason as plain text", () => {
    enableAssistant();
    const htmlBrief = "<img src=x onerror=alert(1)><b>bold</b>\nline two";
    const htmlReason = "<script>alert(1)</script> urgent";
    assistantState.brief = {
      data: {
        day: "2026-12-30",
        content: htmlBrief,
        byModel: true,
        createdAt: "2026-12-30T03:02:00Z",
      },
      isLoading: false,
      isError: false,
    };
    assistantState.attention = {
      data: [rankedItem({ reason: htmlReason, action: "<i>Check</i>" })],
      isLoading: false,
      isError: false,
    };

    const { container } = render(<DashboardPage />);
    expect(container.querySelector("script")).toBeNull();
    expect(container.querySelector("img")).toBeNull();
    expect(screen.getByText(/<img src=x onerror=alert\(1\)><b>bold<\/b>/)).toBeTruthy();
    expect(screen.getByText("<script>alert(1)</script> urgent · <i>Check</i>")).toBeTruthy();
  });

  it("hides Plan my week when the assistant is off or the llm module is off", () => {
    const { unmount } = render(<DashboardPage />);
    expect(screen.queryByRole("button", { name: "Plan my week" })).toBeNull();
    expect(screen.getByRole("button", { name: "Open calendar" })).toBeTruthy();
    unmount();

    enableAssistant();
    moduleOn.current = (id) => id !== "llm" && !LATER.includes(id);
    render(<DashboardPage />);
    expect(screen.queryByRole("button", { name: "Plan my week" })).toBeNull();
    expect(screen.getByRole("button", { name: "Open calendar" })).toBeTruthy();
  });

  it("shows Plan my week next to Open calendar when enabled and seeds the assistant", () => {
    enableAssistant();
    render(<DashboardPage />);
    const planBtn = screen.getByRole("button", { name: "Plan my week" });
    const calBtn = screen.getByRole("button", { name: "Open calendar" });
    expect(planBtn).toBeTruthy();
    expect(calBtn).toBeTruthy();

    fireEvent.click(planBtn);
    expect(askAssistant).toHaveBeenCalledTimes(1);
    expect(askAssistant).toHaveBeenCalledWith(
      "Show my week and suggest a plan: what is overdue, which days are too full, and what I should move.",
    );

    fireEvent.click(calBtn);
    expect(setActiveView).toHaveBeenCalledWith("calendar");
  });

  it("hides the order label when no row has a priority", () => {
    enableAssistant();
    assistantState.brief = {
      data: {
        day: "2026-12-30",
        content: "Morning brief.",
        byModel: true,
        createdAt: "2026-12-30T03:02:00Z",
      },
      isLoading: false,
      isError: false,
    };
    assistantState.attention = {
      data: [rankedItem({ priority: null, reason: null, action: null })],
      isLoading: false,
      isError: false,
    };
    render(<DashboardPage />);
    expect(screen.queryByText(/Ordered by Qwen/)).toBeNull();
  });
});
