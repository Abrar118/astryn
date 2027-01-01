// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import type { ReactNode } from "react";
import type { ScreenSwitch } from "./commands";

const mods = vi.hoisted(() => ({ ids: new Set<string>(["linear"]), screensOff: [] as ScreenSwitch[], data: {} }));
vi.mock("./modules", async (orig) => ({
  ...(await orig<typeof import("./modules")>()),
  useModules: () => ({
    data: mods.data, // stable until a test changes the module state
    isActive: (id: string) => mods.ids.has(id),
    disabledScreens: mods.screensOff,
  }),
}));

import { resolvePlaceView } from "./placeMemory";
import { WorkspaceProvider, useWorkspace } from "./tabs";
import { requestSettingsSectionAcrossReload, takeRequestedSection } from "@/features/settings/settingsSection";

const wrapper = ({ children }: { children: ReactNode }) => <WorkspaceProvider>{children}</WorkspaceProvider>;

afterEach(() => {
  cleanup();
  localStorage.clear();
  sessionStorage.clear();
  takeRequestedSection();
  mods.ids = new Set(["linear"]);
  mods.screensOff = [];
  mods.data = {};
});

describe("workspace openers", () => {
  it("remembers the last screen of a sidebar place, also when picked in the other pane", () => {
    mods.ids = new Set(["linear", "github"]);
    const { result } = renderHook(() => useWorkspace(), { wrapper });
    act(() => result.current.setActiveView("prs"));
    expect(resolvePlaceView("work", ["list", "prs"])).toBe("prs");
    act(() => result.current.openViewInRightSplit("dashboard"));
    act(() => result.current.setPaneView(result.current.panes[0].id, "list"));
    expect(resolvePlaceView("work", ["list", "prs"])).toBe("list");
  });

  it("cannot open a switched-off screen", () => {
    mods.screensOff = [{ module: "linear", screen: "list" }];
    const { result } = renderHook(() => useWorkspace(), { wrapper });
    act(() => result.current.setActiveView("calendar"));
    act(() => result.current.setActiveView("list"));
    expect(result.current.active.view).toBe("calendar");
    act(() => result.current.addTab("list"));
    expect(result.current.active.view).toBe("dashboard");
  });

  it("falls back to the dashboard for a new tab of an inactive module", () => {
    mods.ids = new Set();
    const { result } = renderHook(() => useWorkspace(), { wrapper });
    act(() => result.current.addTab());
    expect(result.current.tabs.map((t) => t.view)).not.toContain("calendar");
    act(() => result.current.openIssueTab("iss-1"));
    expect(result.current.tabs.some((t) => t.view === "issue")).toBe(false);
  });

  it("closes open tabs of a screen that is switched off", () => {
    const { result, rerender } = renderHook(() => useWorkspace(), { wrapper });
    act(() => result.current.addTab("list"));
    expect(result.current.tabs.some((t) => t.view === "list")).toBe(true);
    mods.screensOff = [{ module: "linear", screen: "list" }];
    mods.data = {};
    rerender();
    expect(result.current.tabs.some((t) => t.view === "list")).toBe(false);
  });

  it("opens Settings after a module-disable reload even if another tab was active", () => {
    localStorage.setItem(
      "astryn.workspace",
      JSON.stringify({
        panes: [{ id: "pane-0", tabs: [{ id: "tab-0", view: "dashboard" }], activeTabId: "tab-0" }],
        focusedPaneId: "pane-0",
        ratio: 0.5,
        seq: 1,
      }),
    );
    requestSettingsSectionAcrossReload("modules");
    const { result } = renderHook(() => useWorkspace(), { wrapper });
    expect(result.current.active.view).toBe("settings");
    expect(takeRequestedSection()).toBe("modules");
  });
});
