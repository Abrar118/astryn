// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { ModuleId, ModulesView } from "@/lib/commands";
import { MODULE_IDS, MODULES } from "@/lib/modules";

const invoke = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("@tauri-apps/plugin-notification", () => ({
  isPermissionGranted: vi.fn(async () => false),
  requestPermission: vi.fn(async () => "denied"),
  sendNotification: vi.fn(),
}));
vi.mock("goey-toast", () => ({
  gooeyToast: { success: vi.fn(), error: vi.fn(), info: vi.fn(), warning: vi.fn() },
}));

class ResizeObserverStub {
  observe() {}
  unobserve() {}
  disconnect() {}
}
vi.stubGlobal("ResizeObserver", ResizeObserverStub);

import { AppShell } from "./AppShell";

function modulesView(enabled: ModuleId[]): ModulesView {
  return {
    onboarded: true,
    modules: MODULE_IDS.map((id) => ({
      id,
      kind: MODULES[id].kind,
      enabled: enabled.includes(id),
      available: true,
      missing: [],
    })),
    disabledScreens: [],
  };
}

function renderShell() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <AppShell />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  localStorage.clear();
  sessionStorage.clear();
  invoke.mockReset();
});

afterEach(() => {
  cleanup();
  localStorage.clear();
  sessionStorage.clear();
});

describe("AppShell invoke gating", () => {
  it("calls only core and GitHub commands when GitHub is the sole active module", async () => {
    invoke.mockImplementation(async (command: string) => {
      switch (command) {
        case "list_modules":
          return modulesView(["github"]);
        case "get_github_status":
          return { state: "connected", login: "octocat" };
        case "list_github_prs":
          return { prs: [], meta: [], favoriteRepos: [] };
        case "sync_github_prs":
          return [];
        default:
          return undefined;
      }
    });

    // Even if a disabled module's tab was persisted, it must never mount or invoke its commands.
    localStorage.setItem(
      "astryn.workspace",
      JSON.stringify({
        panes: [{ id: "pane-0", tabs: [{ id: "tab-0", view: "docs" }], activeTabId: "tab-0" }],
        focusedPaneId: "pane-0",
        ratio: 0.5,
        seq: 1,
      }),
    );

    renderShell();

    expect(await screen.findByRole("button", { name: /^Reviews:/ })).toBeTruthy();
    await waitFor(() => {
      const commands = invoke.mock.calls.map(([cmd]) => cmd as string);
      expect(commands).toContain("get_github_status");
      expect(commands).toContain("list_github_prs");
      expect(commands).toContain("sync_github_prs");
    });
    await act(async () => {});

    const allowed = new Set(["list_modules", "get_github_status", "list_github_prs", "sync_github_prs"]);
    const called = invoke.mock.calls.map(([cmd]) => cmd as string);
    const unexpected = called.filter((cmd) => !allowed.has(cmd));
    expect(unexpected).toEqual([]);
  });

  it("calls only list_modules when every module is off", async () => {
    invoke.mockImplementation(async (command: string) =>
      command === "list_modules" ? modulesView([]) : undefined,
    );

    renderShell();

    expect(await screen.findByText(/No modules are on/)).toBeTruthy();
    await act(async () => {});

    const called = invoke.mock.calls.map(([cmd]) => cmd as string);
    expect(called).toEqual(["list_modules"]);
  });
});
