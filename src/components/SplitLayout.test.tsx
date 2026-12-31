// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { Pane } from "@/lib/paneModel";

// jsdom has no ResizeObserver; SplitLayout constructs one when split.
class ResizeObserverStub {
  observe() {}
  unobserve() {}
  disconnect() {}
}
vi.stubGlobal("ResizeObserver", ResizeObserverStub);

const SPLIT_PANES = (): Pane[] => [
  { id: "pane-0", tabs: [{ id: "tab-0", view: "calendar" }], activeTabId: "tab-0" },
  { id: "pane-1", tabs: [{ id: "tab-1", view: "list" }], activeTabId: "tab-1" },
];

const ws = vi.hoisted(() => ({
  panes: [
    { id: "pane-0", tabs: [{ id: "tab-0", view: "calendar" }], activeTabId: "tab-0" },
    { id: "pane-1", tabs: [{ id: "tab-1", view: "list" }], activeTabId: "tab-1" },
  ] as Pane[],
  focusedPaneId: "pane-0",
  ratio: 0.5,
  setActiveView: vi.fn(),
  setPaneView: vi.fn(),
  addTabIn: vi.fn(),
  openViewInRightSplit: vi.fn(),
  splitTabRight: vi.fn(),
  swapPanes: vi.fn(),
  setRatio: vi.fn(),
  focusPane: vi.fn(),
  selectTab: vi.fn(),
  moveTabToOtherPane: vi.fn(),
  moveTab: vi.fn(),
}));
vi.mock("@/lib/tabs", () => ({ useWorkspace: () => ws }));
vi.mock("@/lib/taskQueries", () => ({ useTasks: () => ({ data: [] }) }));
vi.mock("@/lib/modules", async (orig) => ({
  ...(await orig<typeof import("@/lib/modules")>()),
  useModules: () => ({ isActive: () => true, disabledScreens: [], hasCapability: () => true, ready: true }),
}));
vi.mock("./PaneTabStrip", () => ({
  PaneTabStrip: ({ pane }: { pane: { id: string } }) => <div data-testid={`strip-${pane.id}`} />,
  tabIcon: () => null,
  tabLabel: () => "",
}));
vi.mock("@/features/calendar/CalendarPage", () => ({ CalendarPage: () => <div>cal</div> }));
vi.mock("@/features/issues/IssuesView", () => ({ IssuesView: () => <div>list</div> }));
vi.mock("@/features/inbox/InboxView", () => ({ InboxView: () => <div>inbox</div> }));
vi.mock("@/features/settings/Settings", () => ({ Settings: () => <div>settings</div> }));
vi.mock("@/features/drawer/IssuePage", () => ({ IssuePage: () => <div>issue</div> }));

import { SplitLayout } from "./SplitLayout";

afterEach(() => {
  cleanup();
  ws.panes = SPLIT_PANES();
  ws.focusedPaneId = "pane-0";
  ws.ratio = 0.5;
  ws.setActiveView.mockReset();
  ws.setPaneView.mockReset();
  ws.addTabIn.mockReset();
  ws.openViewInRightSplit.mockReset();
  ws.splitTabRight.mockReset();
  ws.swapPanes.mockReset();
  ws.setRatio.mockReset();
});

describe("SplitLayout", () => {
  it("hides the tab strip when there is one pane with one tab", () => {
    ws.panes = [{ id: "pane-0", tabs: [{ id: "tab-0", view: "calendar" }], activeTabId: "tab-0" }];
    render(<SplitLayout />);
    expect(screen.queryByTestId("strip-pane-0")).toBeNull();
    expect(screen.queryByLabelText("Swap panes")).toBeNull();
  });

  it("shows the tab strip when a single pane has more than one tab", () => {
    ws.panes = [
      {
        id: "pane-0",
        tabs: [
          { id: "tab-0", view: "calendar" },
          { id: "tab-1", view: "list" },
        ],
        activeTabId: "tab-0",
      },
    ];
    render(<SplitLayout />);
    expect(screen.getByTestId("strip-pane-0")).toBeTruthy();
  });

  it("renders a strip per pane and the swap button when split", () => {
    render(<SplitLayout />);
    expect(screen.getByTestId("strip-pane-0")).toBeTruthy();
    expect(screen.getByTestId("strip-pane-1")).toBeTruthy();
    expect(screen.getByLabelText("Swap panes")).toBeTruthy();
  });

  it("shows group tabs inside a pane and routes selection to that pane", () => {
    render(<SplitLayout />);
    const calTablist = screen.getByRole("tablist", { name: "Calendar views" });
    expect(calTablist).toBeTruthy();
    fireEvent.click(screen.getByRole("tab", { name: "This Week" }));
    expect(ws.setPaneView).toHaveBeenCalledWith("pane-0", "this-week");
  });

  it("ArrowRight on the divider nudges the ratio up", () => {
    render(<SplitLayout />);
    fireEvent.keyDown(screen.getByRole("separator"), { key: "ArrowRight" });
    expect(ws.setRatio).toHaveBeenCalled();
  });

  it("pointer-drag updates the ratio and removes listeners on pointer up", () => {
    render(<SplitLayout />);
    fireEvent.pointerDown(screen.getByRole("separator"));
    window.dispatchEvent(new MouseEvent("pointermove", { clientX: 100 }));
    expect(ws.setRatio).toHaveBeenCalled();
    ws.setRatio.mockReset();
    window.dispatchEvent(new MouseEvent("pointerup"));
    window.dispatchEvent(new MouseEvent("pointermove", { clientX: 200 }));
    expect(ws.setRatio).not.toHaveBeenCalled(); // listener torn down
  });

  it("removes drag listeners when unmounted mid-drag", () => {
    const { unmount } = render(<SplitLayout />);
    fireEvent.pointerDown(screen.getByRole("separator"));
    unmount();
    window.dispatchEvent(new MouseEvent("pointermove", { clientX: 100 }));
    expect(ws.setRatio).not.toHaveBeenCalled();
  });
});
