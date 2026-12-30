// @vitest-environment jsdom
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AssistantStatus, ModuleId, ModulesView } from "@/lib/commands";

const IDS: ModuleId[] = ["linear", "github", "slack", "llm", "docs", "reports", "link-previews", "local-tasks"];
let view: ModulesView;

const listenMock = vi.hoisted(() => vi.fn(() => Promise.resolve(() => undefined)));
const assistantStatusMock = vi.hoisted(() =>
  vi.fn(
    async (): Promise<AssistantStatus> => ({
      enabled: false,
      configured: false,
      router: "off",
      ourModel: null,
      ourModelLoaded: false,
      otherModel: null,
    }),
  ),
);

vi.mock("@tauri-apps/api/event", () => ({ listen: listenMock }));
vi.mock("@/lib/commands", async (orig) => ({
  ...(await orig<typeof import("@/lib/commands")>()),
  listModules: vi.fn(async () => view),
  setEnabledModules: vi.fn(async () => view),
  assistantStatus: assistantStatusMock,
  listAssistantApprovals: vi.fn(async () => []),
}));
vi.mock("goey-toast", () => ({ gooeyToast: { success: vi.fn(), error: vi.fn() } }));
vi.mock("@/lib/queries", () => ({ useSyncLoop: () => ({ isSyncing: false, refresh: vi.fn() }) }));
vi.mock("@/lib/useBackgroundSync", () => ({ useBackgroundSync: vi.fn() }));
vi.mock("@/features/alerts/useAlerts", () => ({ useAlerts: vi.fn() }));
vi.mock("@/lib/tabs", () => ({
  WorkspaceProvider: ({ children }: { children: ReactNode }) => <>{children}</>,
  useWorkspace: () => ({ active: { view: "dashboard" }, setActiveView: vi.fn(), addTab: vi.fn() }),
}));
vi.mock("@/components/SplitLayout", () => ({ SplitLayout: () => <div data-testid="split" /> }));
vi.mock("@/features/drawer/TaskDrawer", () => ({ TaskDrawer: () => null }));
vi.mock("@/features/issues/IssueContextMenu", () => ({
  IssueMenuProvider: ({ children }: { children: ReactNode }) => <>{children}</>,
}));
vi.mock("@/features/command/CommandPalette", () => ({
  CommandPaletteProvider: ({ children }: { children: ReactNode }) => <div data-testid="shortcuts">{children}</div>,
}));

import { AppShell } from "./AppShell";

function mk(onboarded: boolean): ModulesView {
  return {
    onboarded,
    modules: IDS.map((id) => ({ id, kind: "feature", enabled: false, available: true, missing: [] })),
    disabledScreens: [],
  };
}

function renderIt() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <AppShell />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
});
afterEach(() => {
  cleanup();
  localStorage.clear();
});

describe("AppShell", () => {
  it("shows the picker instead of the workspace when not onboarded", async () => {
    view = mk(false);
    renderIt();
    expect(await screen.findByRole("heading", { name: /choose your tools/i })).toBeTruthy();
    expect(screen.queryByTestId("split")).toBeNull();
    expect(screen.queryByRole("button", { name: "Today" })).toBeNull();
    // Global shortcuts (palette, new tab, close tab, resync, create) are not registered behind the picker.
    expect(screen.queryByTestId("shortcuts")).toBeNull();
  });

  it("with nothing enabled offers only Today and Settings", async () => {
    view = mk(true);
    renderIt();
    expect(await screen.findByTestId("split")).toBeTruthy();
    expect(screen.getByTestId("shortcuts")).toBeTruthy();
    expect(screen.queryByRole("heading", { name: /choose your tools/i })).toBeNull();
    const labels = screen.getAllByRole("button").map((b) => b.getAttribute("aria-label"));
    expect(labels).toEqual(["Collapse sidebar", "Today", "Refresh", "Settings"]);
    expect(listenMock).not.toHaveBeenCalled();
  });

  it("wires assistant button and events only when llm module and assistant are enabled", async () => {
    view = {
      onboarded: true,
      modules: IDS.map((id) => ({ id, kind: "feature", enabled: id === "llm", available: true, missing: [] })),
      disabledScreens: [],
    };
    assistantStatusMock.mockResolvedValue({
      enabled: false,
      configured: true,
      router: "off",
      ourModel: null,
      ourModelLoaded: false,
      otherModel: null,
    });
    const { unmount } = renderIt();
    expect(await screen.findByTestId("split")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Assistant/ })).toBeNull();
    expect(listenMock).not.toHaveBeenCalled();
    unmount();

    assistantStatusMock.mockResolvedValue({
      enabled: true,
      configured: true,
      router: "ready",
      ourModel: "Qwen",
      ourModelLoaded: true,
      otherModel: null,
    });
    renderIt();
    expect(await screen.findByRole("button", { name: "Assistant" })).toBeTruthy();
    expect(listenMock).toHaveBeenCalledWith("assistant-brief-changed", expect.any(Function));
    expect(listenMock).toHaveBeenCalledWith("assistant-approvals-changed", expect.any(Function));
  });
});
