// @vitest-environment jsdom
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ScreenSwitch } from "@/lib/commands";

// jsdom doesn't implement scrollIntoView — stub it so palette effects don't throw.
beforeAll(() => {
  window.HTMLElement.prototype.scrollIntoView = vi.fn();
});

const ws = vi.hoisted(() => ({
  panes: [{ id: "pane-0", tabs: [{ id: "tab-1", view: "calendar" }], activeTabId: "tab-1" }],
  openIssueInRightSplit: vi.fn(),
  setActiveView: vi.fn(),
  addTab: vi.fn(),
  closeTab: vi.fn(),
  openDocTab: vi.fn(),
  splitTabRight: vi.fn(),
  swapPanes: vi.fn(),
  active: { id: "tab-1", view: "calendar" },
}));
const setParams = vi.hoisted(() => vi.fn());
vi.mock("@/lib/tabs", () => ({ useWorkspace: () => ws }));
const docHits = vi.hoisted(() => ({ current: [] as unknown[] }));
vi.mock("@/lib/queries", () => ({
  invalidateWorkspaceQueries: vi.fn(),
  reportSyncError: vi.fn(),
  useDocsSearch: () => ({ data: docHits.current }),
}));
vi.mock("@/lib/taskQueries", () => ({
  useTasks: () => ({ data: [{ id: "iss-1", identifier: "AB-1", title: "First", url: "u", stateColor: "#fff", labels: [] }] }),
}));
vi.mock("@tanstack/react-query", () => ({ useQueryClient: () => ({}) }));
vi.mock("react-router-dom", () => ({ useNavigate: () => vi.fn(), useSearchParams: () => [new URLSearchParams(), setParams] }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));
const modulesActive = vi.hoisted(() => ({ current: (_id: string): boolean => true }));
const capsActive = vi.hoisted(() => ({ current: (_cap: string): boolean => true }));
const screensOff = vi.hoisted(() => ({ current: [] as ScreenSwitch[] }));
const assistantEnabled = vi.hoisted(() => ({ current: false }));
const assistantPanel = vi.hoisted(() => ({
  open: false,
  setOpen: vi.fn(),
  toggle: vi.fn(),
}));
vi.mock("@/lib/assistantQueries", () => ({
  useAssistantStatus: () => ({ data: { enabled: assistantEnabled.current } }),
}));
vi.mock("@/lib/assistantPanel", () => ({
  useAssistantPanel: () => assistantPanel,
}));
vi.mock("@/lib/modules", async (orig) => ({
  ...(await orig<typeof import("@/lib/modules")>()),
  useModules: () => ({ isActive: (id: string) => modulesActive.current(id), hasCapability: (c: string) => capsActive.current(c), disabledScreens: screensOff.current, ready: true }),
}));
vi.mock("./CreateIssueModal", () => ({ CreateIssueModal: () => null }));

import { CommandPaletteProvider, useCommandPalette } from "./CommandPalette";

function Opener() {
  const { openPalette } = useCommandPalette();
  return <button onClick={openPalette}>open</button>;
}

afterEach(() => {
  cleanup();
  modulesActive.current = () => true;
  capsActive.current = () => true;
  screensOff.current = [];
  assistantEnabled.current = false;
  assistantPanel.setOpen.mockReset();
  assistantPanel.toggle.mockReset();
  ws.openIssueInRightSplit.mockReset();
  ws.setActiveView.mockReset();
  ws.addTab.mockReset();
  ws.openDocTab.mockReset();
  ws.splitTabRight.mockReset();
  ws.swapPanes.mockReset();
  docHits.current = [];
  setParams.mockReset();
});

async function openPalette() {
  render(
    <CommandPaletteProvider>
      <Opener />
    </CommandPaletteProvider>,
  );
  fireEvent.click(screen.getByText("open"));
  await screen.findByPlaceholderText(/type a command/i);
}

describe("CommandPalette right-split sub-mode", () => {
  it("routes a picked issue to openIssueInRightSplit after choosing the command", async () => {
    await openPalette();
    fireEvent.click(screen.getByText("Open issue in right split"));
    fireEvent.click(screen.getByText("First"));
    expect(ws.openIssueInRightSplit).toHaveBeenCalledWith("iss-1");
    expect(setParams).not.toHaveBeenCalled(); // did NOT open the drawer
  });

  it("first Escape exits the sub-mode without closing the palette", async () => {
    await openPalette();
    fireEvent.click(screen.getByText("Open issue in right split"));
    const input = screen.getByPlaceholderText(/pick an issue/i);
    fireEvent.keyDown(input, { key: "Escape" });
    expect(screen.getByPlaceholderText(/type a command/i)).toBeTruthy(); // back to normal mode
  });

  it("the visible Back control exits the sub-mode", async () => {
    await openPalette();
    fireEvent.click(screen.getByText("Open issue in right split"));
    fireEvent.click(screen.getByLabelText("Back"));
    expect(screen.getByPlaceholderText(/type a command/i)).toBeTruthy();
  });

  it("a second Escape closes the palette", async () => {
    await openPalette();
    fireEvent.click(screen.getByText("Open issue in right split"));
    fireEvent.keyDown(screen.getByPlaceholderText(/pick an issue/i), { key: "Escape" }); // -> normal mode
    fireEvent.keyDown(screen.getByPlaceholderText(/type a command/i), { key: "Escape" }); // -> closed
    expect(screen.queryByPlaceholderText(/type a command/i)).toBeNull();
  });
});

describe("CommandPalette navigation + shortcuts", () => {
  it("the Today command switches to the dashboard view", async () => {
    await openPalette();
    fireEvent.click(screen.getByText("Go to Today"));
    expect(ws.setActiveView).toHaveBeenCalledWith("dashboard");
  });

  it("offers Split pane right when single-pane so splitting stays reachable with a hidden tab strip", async () => {
    await openPalette();
    fireEvent.click(screen.getByText("Split pane right"));
    expect(ws.splitTabRight).toHaveBeenCalledWith("tab-1");
  });

  it("navigates to Calendar and no longer lists This Week", async () => {
    await openPalette();
    expect(screen.queryByText("Go to This Week")).toBeNull();
    fireEvent.click(screen.getByText("Go to Calendar"));
    expect(ws.setActiveView).toHaveBeenCalledWith("calendar");
  });

  it("the 'Go to Inbox' command switches the view and closes", async () => {
    await openPalette();
    fireEvent.click(screen.getByText("Go to Inbox"));
    expect(ws.setActiveView).toHaveBeenCalledWith("inbox");
    expect(screen.queryByPlaceholderText(/type a command/i)).toBeNull(); // closed
  });

  it("Cmd/Ctrl+T opens a new calendar tab from anywhere", () => {
    render(
      <CommandPaletteProvider>
        <div>app</div>
      </CommandPaletteProvider>,
    );
    fireEvent.keyDown(document, { key: "t", ctrlKey: true });
    expect(ws.addTab).toHaveBeenCalledWith("calendar");
  });

  it("Cmd/Ctrl+W closes the active tab (not the window)", () => {
    render(
      <CommandPaletteProvider>
        <div>app</div>
      </CommandPaletteProvider>,
    );
    fireEvent.keyDown(document, { key: "w", metaKey: true });
    expect(ws.closeTab).toHaveBeenCalledWith("tab-1");
  });
});

describe("CommandPalette module gating", () => {
  it("lists only core and inbox entries when only slack is active", async () => {
    modulesActive.current = (id) => id === "slack";
    await openPalette();
    expect(screen.getByText("Go to Today")).toBeTruthy();
    expect(screen.getByText("Go to Inbox")).toBeTruthy();
    expect(screen.getByText("Go to Settings")).toBeTruthy();
    expect(screen.queryByText("Go to Calendar")).toBeNull();
    expect(screen.queryByText("Go to Pull Requests")).toBeNull();
  });

  it("hides tracker commands and opens dashboard tabs when no tracker is on", async () => {
    capsActive.current = () => false;
    modulesActive.current = (id) => id !== "linear";
    await openPalette();
    for (const l of ["Create new issue", "Resync workspace", "Full resync", "Open issue in right split"]) {
      expect(screen.queryByText(l)).toBeNull();
    }
    fireEvent.click(screen.getByText("Open new tab"));
    expect(ws.addTab).toHaveBeenCalledWith("dashboard");
  });

  it("keeps Linear's create and resync off while another tracker is the only one on", async () => {
    modulesActive.current = (id) => id !== "linear";
    await openPalette();
    expect(screen.getByText("Open issue in right split")).toBeTruthy();
    for (const l of ["Create new issue", "Resync workspace", "Full resync"]) expect(screen.queryByText(l)).toBeNull();
  });

  it("omits switched-off screens from Go to", async () => {
    screensOff.current = [
      { module: "linear", screen: "inbox" },
      { module: "slack", screen: "inbox" },
      { module: "teams", screen: "inbox" },
      { module: "google-chat", screen: "inbox" },
      { module: "gmail", screen: "inbox" },
    ];
    await openPalette();
    expect(screen.queryByText("Go to Inbox")).toBeNull();
    expect(screen.queryByText("Go to This Week")).toBeNull();
    expect(screen.getByText("Go to Tickets")).toBeTruthy();
    expect(screen.getByText("Go to Calendar")).toBeTruthy();
  });

  it("offers Inbox, Docs and Reports when their modules are active", async () => {
    await openPalette();
    for (const l of ["Go to Inbox", "Go to Docs", "Go to Reports"]) expect(screen.getByText(l)).toBeTruthy();
  });

  it("hides Open assistant and ignores Ctrl/Cmd+J when the module or assistant is off", async () => {
    // Module on, assistant off.
    assistantEnabled.current = false;
    await openPalette();
    expect(screen.queryByText("Open assistant")).toBeNull();
    fireEvent.keyDown(document, { key: "j", ctrlKey: true });
    expect(assistantPanel.toggle).not.toHaveBeenCalled();
    cleanup();

    // Module off, assistant enabled flag still true.
    modulesActive.current = (id) => id !== "llm";
    assistantEnabled.current = true;
    await openPalette();
    expect(screen.queryByText("Open assistant")).toBeNull();
    fireEvent.keyDown(document, { key: "j", metaKey: true });
    expect(assistantPanel.toggle).not.toHaveBeenCalled();
  });

  it("toggles the assistant with Ctrl/Cmd+J and exposes Open assistant when enabled", async () => {
    assistantEnabled.current = true;
    await openPalette();
    fireEvent.keyDown(document, { key: "j", ctrlKey: true });
    expect(assistantPanel.toggle).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByText("Open assistant"));
    expect(assistantPanel.setOpen).toHaveBeenCalledWith(true);
  });
});

describe("CommandPalette docs", () => {
  it("lists matching docs and opens the picked one in a tab", async () => {
    docHits.current = [
      { sourceId: "s1", path: "hr.md", title: "Leave policy", headingPath: "Travel", startLine: 1, snippet: "vacation days", more: 0 },
    ];
    await openPalette();
    fireEvent.change(screen.getByPlaceholderText(/type a command/i), { target: { value: "vacation" } });
    fireEvent.click(await screen.findByText("Leave policy"));
    expect(ws.openDocTab).toHaveBeenCalledWith("s1", "hr.md");
  });
});
