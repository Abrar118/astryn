// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ModuleId, ScreenSwitch } from "@/lib/commands";

const setActiveView = vi.hoisted(() => vi.fn());
const addTab = vi.hoisted(() => vi.fn());
const openViewInRightSplit = vi.hoisted(() => vi.fn());
const activeView = vi.hoisted(() => ({ current: "dashboard" as string }));
const moduleOn = vi.hoisted(() => ({ current: (_id: ModuleId): boolean => true }));
const screensOff = vi.hoisted(() => ({ current: [] as ScreenSwitch[] }));
const assistantEnabled = vi.hoisted(() => ({ current: false }));
const assistantApprovals = vi.hoisted(() => ({ current: [] as { status: string }[] }));
const toggleAssistant = vi.hoisted(() => vi.fn());

vi.mock("@/lib/assistantQueries", () => ({
  useAssistantStatus: () => ({ data: { enabled: assistantEnabled.current } }),
  useApprovals: () => ({ data: assistantApprovals.current }),
}));
vi.mock("@/lib/assistantPanel", () => ({
  useAssistantPanel: () => ({ open: false, setOpen: vi.fn(), toggle: toggleAssistant }),
}));

vi.mock("@/lib/tabs", () => ({
  useWorkspace: () => ({
    active: { id: "tab-0", view: activeView.current },
    setActiveView,
    addTab,
    openViewInRightSplit,
  }),
}));
vi.mock("@/lib/modules", async (orig) => ({
  ...(await orig<typeof import("@/lib/modules")>()),
  useModules: () => ({
    isActive: (id: ModuleId) => moduleOn.current(id),
    disabledScreens: screensOff.current,
    hasCapability: () => true,
    ready: true,
  }),
}));

import { Sidebar, SIDEBAR_COLLAPSED_KEY } from "./Sidebar";
import { PaneGroupTabs } from "./PaneGroupTabs";
import { NAV_PLACES, NAV_VIEWS, sidebarEntries, visibleViews } from "@/lib/modules";
import { PLACE_LAST_VIEW_KEY, rememberPlaceView } from "@/lib/placeMemory";

function setWindowWidth(width: number) {
  Object.defineProperty(window, "innerWidth", { configurable: true, writable: true, value: width });
}

beforeEach(() => {
  localStorage.clear();
  setWindowWidth(1280);
  setActiveView.mockReset();
  addTab.mockReset();
  openViewInRightSplit.mockReset();
  activeView.current = "dashboard";
  moduleOn.current = () => true;
  screensOff.current = [];
  assistantEnabled.current = false;
  assistantApprovals.current = [];
  toggleAssistant.mockReset();
});

afterEach(() => {
  cleanup();
  localStorage.clear();
});

describe("sidebarEntries & navigation coverage", () => {
  it("maps every navigable view to exactly one place with no lost navigation", () => {
    const grouped = NAV_PLACES.flatMap((p) => p.views);
    expect(new Set(grouped).size).toBe(grouped.length);
    expect([...grouped].sort()).toEqual([...NAV_VIEWS].sort());
  });

  it("exposes every active view through sidebarEntries across module combinations", () => {
    const sets: ModuleId[][] = [
      [],
      ["github"],
      ["linear", "reports"],
      ["google-calendar", "docs"],
      ["linear", "google-tasks", "github", "gitlab", "bitbucket", "docs", "reports", "slack"],
    ];
    for (const enabled of sets) {
      const views = visibleViews((id) => enabled.includes(id));
      const entries = sidebarEntries(views);
      const reachable = entries.flatMap((e) => e.views);
      expect([...reachable].sort()).toEqual([...views].sort());
    }
  });

  it("omits places when none of their screens is active", () => {
    const coreOnly = sidebarEntries(visibleViews(() => false));
    expect(coreOnly.map((e) => e.place.id)).toEqual(["today", "settings"]);

    const githubOnly = sidebarEntries(visibleViews((id) => id === "github"));
    expect(githubOnly.map((e) => e.place.id)).toEqual(["today", "work", "settings"]);
    expect(githubOnly.find((e) => e.place.id === "work")?.views).toEqual(["prs"]);

    const linearNoWorkOrInbox = sidebarEntries(
      visibleViews((id) => id === "linear", [
        { module: "linear", screen: "list" },
        { module: "linear", screen: "inbox" },
      ]),
    );
    expect(linearNoWorkOrInbox.map((e) => e.place.id)).toEqual(["today", "calendar", "settings"]);
    expect(linearNoWorkOrInbox.find((e) => e.place.id === "calendar")?.views).toEqual(["calendar"]);
  });

  it("keeps Tickets in the sidebar until every active tracker has it off", () => {
    const both = (id: ModuleId) => id === "linear" || id === "jira";
    const onlyLinearOff = sidebarEntries(visibleViews(both, [{ module: "linear", screen: "list" }]));
    expect(onlyLinearOff.find((e) => e.place.id === "work")?.views).toEqual(["list"]);
    const allOff = sidebarEntries(
      visibleViews(both, [
        { module: "linear", screen: "list" },
        { module: "jira", screen: "list" },
      ]),
    );
    expect(allOff.find((e) => e.place.id === "work")).toBeUndefined();
  });
});

describe("Sidebar", () => {
  it("renders the active places plus Refresh and Settings", () => {
    render(<Sidebar isSyncing={false} refresh={() => {}} />);
    const labels = screen.getAllByRole("button").map((b) => b.getAttribute("aria-label"));
    expect(labels).toEqual(["Collapse sidebar", "Today", "Inbox", "Work", "Calendar", "News", "Docs", "Refresh", "Settings"]);
  });

  it("shows Assistant above Refresh with pending approval count only when llm and assistant are on", () => {
    assistantEnabled.current = true;
    assistantApprovals.current = [{ status: "pending" }, { status: "pending" }, { status: "done" }];
    const { unmount } = render(<Sidebar isSyncing={false} refresh={() => {}} />);
    const labels = screen.getAllByRole("button").map((b) => b.getAttribute("aria-label"));
    expect(labels).toEqual([
      "Collapse sidebar",
      "Today",
      "Inbox",
      "Work",
      "Calendar",
      "News",
      "Docs",
      "Assistant, 2 waiting",
      "Refresh",
      "Settings",
    ]);
    fireEvent.click(screen.getByRole("button", { name: "Assistant, 2 waiting" }));
    expect(toggleAssistant).toHaveBeenCalledTimes(1);
    unmount();

    // Turning off the llm module hides the button even when assistantEnabled is true.
    moduleOn.current = (id) => id !== "llm";
    render(<Sidebar isSyncing={false} refresh={() => {}} />);
    expect(screen.queryByRole("button", { name: /Assistant/ })).toBeNull();
  });

  it("opens a place's first screen when none is remembered, then opens the last used screen", () => {
    const { unmount } = render(<Sidebar isSyncing={false} refresh={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: "Work" }));
    expect(setActiveView).toHaveBeenLastCalledWith("list");

    rememberPlaceView("gitlab-mrs");
    unmount();

    render(<Sidebar isSyncing={false} refresh={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: "Work" }));
    expect(setActiveView).toHaveBeenLastCalledWith("gitlab-mrs");
  });

  it("falls back to the first active screen when the remembered screen is off", () => {
    localStorage.setItem(PLACE_LAST_VIEW_KEY, JSON.stringify({ work: "gitlab-mrs" }));
    moduleOn.current = (id) => id === "github";
    render(<Sidebar isSyncing={false} refresh={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: "Work" }));
    expect(setActiveView).toHaveBeenCalledWith("prs");
  });

  it("collapses to icons with tooltips and remembers the choice across reloads", () => {
    const { unmount } = render(<Sidebar isSyncing={false} refresh={() => {}} />);
    const aside = screen.getByLabelText("Primary navigation");
    expect(aside.getAttribute("data-collapsed")).toBe("false");
    expect(screen.getByText("Work")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Collapse sidebar" }));
    expect(aside.getAttribute("data-collapsed")).toBe("true");
    expect(localStorage.getItem(SIDEBAR_COLLAPSED_KEY)).toBe("1");
    expect(screen.getByRole("button", { name: "Work" }).textContent).toBe("Work"); // the tooltip

    unmount();
    render(<Sidebar isSyncing={false} refresh={() => {}} />);
    expect(screen.getByLabelText("Primary navigation").getAttribute("data-collapsed")).toBe("true");
    fireEvent.click(screen.getByRole("button", { name: "Expand sidebar" }));
    expect(localStorage.getItem(SIDEBAR_COLLAPSED_KEY)).toBe("0");
    expect(screen.getByLabelText("Primary navigation").getAttribute("data-collapsed")).toBe("false");
  });

  it("migrates legacy astryn.dockHidden=1 to collapsed and removes the old key", () => {
    localStorage.setItem("astryn.dockHidden", "1");
    render(<Sidebar isSyncing={false} refresh={() => {}} />);
    expect(screen.getByLabelText("Primary navigation").getAttribute("data-collapsed")).toBe("true");
    expect(localStorage.getItem(SIDEBAR_COLLAPSED_KEY)).toBe("1");
    expect(localStorage.getItem("astryn.dockHidden")).toBeNull();
  });

  it("migrates legacy astryn.dockHidden=0 to expanded and removes the old key", () => {
    localStorage.setItem("astryn.dockHidden", "0");
    render(<Sidebar isSyncing={false} refresh={() => {}} />);
    expect(screen.getByLabelText("Primary navigation").getAttribute("data-collapsed")).toBe("false");
    expect(localStorage.getItem(SIDEBAR_COLLAPSED_KEY)).toBe("0");
    expect(localStorage.getItem("astryn.dockHidden")).toBeNull();
  });

  it("auto-collapses in narrow windows without overwriting the saved desktop choice", () => {
    render(<Sidebar isSyncing={false} refresh={() => {}} />);
    const aside = screen.getByLabelText("Primary navigation");
    expect(aside.getAttribute("data-collapsed")).toBe("false");

    act(() => {
      setWindowWidth(820);
      window.dispatchEvent(new Event("resize"));
    });
    expect(aside.getAttribute("data-collapsed")).toBe("true");
    expect(localStorage.getItem(SIDEBAR_COLLAPSED_KEY)).toBeNull();

    act(() => {
      setWindowWidth(1280);
      window.dispatchEvent(new Event("resize"));
    });
    expect(aside.getAttribute("data-collapsed")).toBe("false");
  });

  it("opens a view in a new tab or right split from the context menu", () => {
    render(<Sidebar isSyncing={false} refresh={() => {}} />);
    fireEvent.contextMenu(screen.getByRole("button", { name: "Calendar" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Open Calendar in new tab" }));
    expect(addTab).toHaveBeenCalledWith("calendar");

    fireEvent.contextMenu(screen.getByRole("button", { name: "Docs" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Open Docs in right split" }));
    expect(openViewInRightSplit).toHaveBeenCalledWith("docs");
  });
});

describe("PaneGroupTabs", () => {
  it("shows a compact tablist when a place has more than one active screen", () => {
    const onSelect = vi.fn();
    render(
      <PaneGroupTabs paneId="pane-0" activeView="dashboard" panelId="pane-panel-pane-0" onSelect={onSelect} />,
    );
    const list = screen.getByRole("tablist", { name: "Today views" });
    expect(list).toBeTruthy();
    const tabs = screen.getAllByRole("tab");
    expect(tabs.map((t) => t.textContent)).toEqual(["Today", "Reports"]);
    expect(tabs[0].getAttribute("aria-selected")).toBe("true");
    expect(tabs[0].getAttribute("aria-controls")).toBe("pane-panel-pane-0");
    expect(tabs[0].tabIndex).toBe(0);
    expect(tabs[1].tabIndex).toBe(-1);

    fireEvent.click(tabs[1]);
    expect(onSelect).toHaveBeenCalledWith("reports");
  });

  it("renders nothing when a place has only one active screen or on an issue view", () => {
    const onSelect = vi.fn();
    moduleOn.current = (id) => id !== "reports";
    const { rerender } = render(
      <PaneGroupTabs paneId="pane-0" activeView="dashboard" panelId="pane-panel-pane-0" onSelect={onSelect} />,
    );
    expect(screen.queryByRole("tablist")).toBeNull();

    moduleOn.current = () => true;
    rerender(<PaneGroupTabs paneId="pane-0" activeView="inbox" panelId="pane-panel-pane-0" onSelect={onSelect} />);
    expect(screen.queryByRole("tablist")).toBeNull();

    rerender(<PaneGroupTabs paneId="pane-0" activeView="issue" panelId="pane-panel-pane-0" onSelect={onSelect} />);
    expect(screen.queryByRole("tablist")).toBeNull();
  });

  it("supports ArrowRight, ArrowLeft, Home, and End with wrapping", () => {
    const onSelect = vi.fn();
    moduleOn.current = (id) => id === "linear" || id === "github" || id === "gitlab";
    render(
      <PaneGroupTabs paneId="pane-0" activeView="list" panelId="pane-panel-pane-0" onSelect={onSelect} />,
    );
    const tabs = screen.getAllByRole("tab");
    expect(tabs.map((t) => t.textContent)).toEqual(["Tickets", "GitHub PRs", "GitLab MRs"]);

    tabs[0].focus();
    fireEvent.keyDown(tabs[0], { key: "ArrowRight" });
    expect(onSelect).toHaveBeenLastCalledWith("prs");
    expect(document.activeElement).toBe(tabs[1]);

    fireEvent.keyDown(tabs[1], { key: "End" });
    expect(onSelect).toHaveBeenLastCalledWith("gitlab-mrs");
    expect(document.activeElement).toBe(tabs[2]);

    // Wraps from last back to first
    fireEvent.keyDown(tabs[2], { key: "ArrowRight" });
    expect(onSelect).toHaveBeenLastCalledWith("list");
    expect(document.activeElement).toBe(tabs[0]);

    // Wraps from first back to last
    fireEvent.keyDown(tabs[0], { key: "ArrowLeft" });
    expect(onSelect).toHaveBeenLastCalledWith("gitlab-mrs");
    expect(document.activeElement).toBe(tabs[2]);

    fireEvent.keyDown(tabs[2], { key: "Home" });
    expect(onSelect).toHaveBeenLastCalledWith("list");
    expect(document.activeElement).toBe(tabs[0]);

  });
});
