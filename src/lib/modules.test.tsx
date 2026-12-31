// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest";
import { renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import type { ModuleId } from "@/lib/commands";

const listModules = vi.hoisted(() => vi.fn());
vi.mock("@/lib/commands", () => ({ listModules }));

import { CAPABILITY_PROVIDERS, MODULES, SWITCHABLE_SCREENS, VIEW_META, screenListedUnder, screenOnFor, tabActive, useModules, viewActive, visibleViews } from "./modules";

const wrap = () => {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return ({ children }: { children: ReactNode }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>;
};

describe("view registry", () => {
  it("hides views of inactive modules but keeps core", () => {
    const active = (id: ModuleId) => id === "github";
    expect(visibleViews(active)).toEqual(["dashboard", "prs", "settings"]);
  });
  it("shows tracker views while any tracker module is on", () => {
    expect(visibleViews((id) => id === "linear")).toEqual(expect.arrayContaining(["calendar", "list", "inbox"]));
    expect(viewActive("calendar", () => false)).toBe(false);
  });
  it("shows the Inbox while any notification or chat module is on", () => {
    for (const id of ["linear", "slack", "teams"] as const) expect(viewActive("inbox", (m) => m === id)).toBe(true);
    expect(viewActive("inbox", (id) => id === "github")).toBe(false);
    expect(visibleViews((id) => id === "teams")).toEqual(["dashboard", "inbox", "settings"]);
  });
  it("shows tracker screens for any tracker, including local tasks", () => {
    const local = (id: ModuleId) => id === "local-tasks";
    expect(visibleViews(local)).toEqual(["dashboard", "calendar", "list", "settings"]);
    expect(viewActive("inbox", local)).toBe(false);
  });
  it("lists a capability-owned screen under every module that provides one of its capabilities", () => {
    expect(screenListedUnder("list", "linear")).toBe(true);
    expect(screenListedUnder("list", "local-tasks")).toBe(true);
    expect(screenListedUnder("list", "google-tasks")).toBe(true);
    expect(screenListedUnder("list", "github")).toBe(false);
    for (const id of ["linear", "slack", "teams"] as const) expect(screenListedUnder("inbox", id)).toBe(true);
    expect(screenListedUnder("inbox", "local-tasks")).toBe(false);
  });
  it("derives the missing-capability hint from the providers", () => {
    expect(CAPABILITY_PROVIDERS.tracker).toBe("a task tracker — turn on Linear, Local tasks, Jira or Google Tasks");
    expect(CAPABILITY_PROVIDERS["code-host"]).toBe("a code host — turn on GitHub, Bitbucket or GitLab");
  });
  it("issue tabs follow their own tracker", () => {
    expect(viewActive("issue", () => false)).toBe(false);
    expect(viewActive("issue", (id) => id === "linear")).toBe(true);
    const tab = { id: "t1", view: "issue" as const, issueId: "0b6c7c4e-uuid" };
    expect(tabActive(tab, (id) => id === "linear")).toBe(true);
    expect(tabActive(tab, () => false)).toBe(false);
    expect(tabActive({ id: "t2", view: "calendar" }, (id) => id === "linear")).toBe(true);
  });
  it("hides switched-off screens per module and never Calendar, Dashboard or Settings", () => {
    const linear = (id: ModuleId) => id === "linear";
    const both = (id: ModuleId) => id === "linear" || id === "jira";
    const linearOff = SWITCHABLE_SCREENS.map((screen) => ({ module: "linear" as const, screen }));
    expect(visibleViews(linear, [{ module: "linear", screen: "inbox" }])).toEqual(["dashboard", "calendar", "list", "settings"]);
    expect(visibleViews(linear, linearOff)).toEqual(["dashboard", "calendar", "settings"]);
    expect(viewActive("inbox", linear, [{ module: "linear", screen: "inbox" }])).toBe(false);
    expect(viewActive("inbox", linear, [])).toBe(true);
    expect(viewActive("issue", linear, linearOff)).toBe(true);

    expect(screenOnFor("list", "linear", [{ module: "linear", screen: "list" }])).toBe(false);
    expect(screenOnFor("list", "jira", [{ module: "linear", screen: "list" }])).toBe(true);
    expect(viewActive("list", both, [{ module: "linear", screen: "list" }])).toBe(true);
    expect(
      viewActive("list", both, [
        { module: "linear", screen: "list" },
        { module: "jira", screen: "list" },
      ]),
    ).toBe(false);
  });
  it("only module-owned screens are switchable", () => {
    for (const s of SWITCHABLE_SCREENS) expect(VIEW_META[s].module).not.toBe("core");
    expect(SWITCHABLE_SCREENS).not.toContain("calendar");
  });
});

describe("MODULES", () => {
  it("pins every manifest entry", () => {
    const manifest = Object.fromEntries(
      Object.entries(MODULES).map(([id, { kind, provides, requires, optional }]) => [id, { kind, provides, requires, optional }]),
    );
    expect(manifest).toEqual({
      linear: { kind: "provider", provides: ["tracker", "notifications"], requires: [], optional: [] },
      github: { kind: "provider", provides: ["code-host", "docs-source"], requires: [], optional: [] },
      bitbucket: { kind: "provider", provides: ["code-host"], requires: [], optional: [] },
      gitlab: { kind: "provider", provides: ["code-host"], requires: [], optional: [] },
      slack: { kind: "provider", provides: ["chat"], requires: [], optional: [] },
      llm: { kind: "provider", provides: ["llm"], requires: [], optional: [] },
      // Local folders need no provider, so a docs source is optional.
      docs: { kind: "feature", provides: [], requires: [], optional: ["docs-source"] },
      reports: { kind: "feature", provides: [], requires: ["tracker"], optional: ["code-host", "llm"] },
      "link-previews": { kind: "feature", provides: [], requires: [], optional: [] },
      "local-tasks": { kind: "provider", provides: ["tracker"], requires: [], optional: [] },
      teams: { kind: "provider", provides: ["chat"], requires: [], optional: [] },
      clickup: { kind: "provider", provides: ["docs-source"], requires: [], optional: [] },
      "google-calendar": { kind: "provider", provides: ["calendar"], requires: [], optional: [] },
      "google-tasks": { kind: "provider", provides: ["tracker"], requires: [], optional: [] },
      jira: { kind: "provider", provides: ["tracker"], requires: [], optional: [] },
      "google-drive": { kind: "provider", provides: ["docs-source"], requires: [], optional: [] },
      "google-chat": { kind: "provider", provides: ["chat"], requires: [], optional: [] },
      gmail: { kind: "provider", provides: ["mail"], requires: [], optional: [] },
      "google-classroom": { kind: "provider", provides: [], requires: [], optional: [] },
      news: { kind: "feature", provides: [], requires: [], optional: [] },
    });
  });
});

describe("useModules", () => {
  it("reports nothing active while loading, then derives capabilities from active providers", async () => {
    listModules.mockReturnValue(new Promise(() => {}));
    const loading = renderHook(() => useModules(), { wrapper: wrap() });
    expect(loading.result.current.ready).toBe(false);
    expect(loading.result.current.isActive("linear")).toBe(false);

    const mod = (id: string, enabled: boolean) => ({ id, kind: "provider", enabled, available: true, missing: [] });
    listModules.mockResolvedValue({ onboarded: true, modules: [mod("github", true), mod("linear", false)], disabledScreens: [] });
    const loaded = renderHook(() => useModules(), { wrapper: wrap() });
    await waitFor(() => expect(loaded.result.current.ready).toBe(true));
    expect(loaded.result.current.hasCapability("docs-source")).toBe(true);
    expect(loaded.result.current.hasCapability("tracker")).toBe(false);
  });

  it("applies the screen layer and exposes load failures for a retry", async () => {
    const mod = (id: string) => ({ id, kind: "provider", enabled: true, available: true, missing: [] });
    const off = [{ module: "linear", screen: "inbox" }];
    listModules.mockResolvedValue({ onboarded: true, modules: [mod("linear")], disabledScreens: off });
    const { result } = renderHook(() => useModules(), { wrapper: wrap() });
    await waitFor(() => expect(result.current.ready).toBe(true));
    expect(result.current.disabledScreens).toEqual(off);
    expect(result.current.isScreenOn("inbox", "linear")).toBe(false);
    expect(result.current.isScreenOn("list", "linear")).toBe(true);
    expect(result.current.isViewActive("inbox")).toBe(false);
    expect(result.current.isViewActive("list")).toBe(true);

    listModules.mockRejectedValue("Internal error.");
    const failed = renderHook(() => useModules(), { wrapper: wrap() });
    await waitFor(() => expect(failed.result.current.isError).toBe(true));
    listModules.mockResolvedValue({ onboarded: true, modules: [mod("linear")], disabledScreens: [] });
    await failed.result.current.refetch();
    await waitFor(() => expect(failed.result.current.ready).toBe(true));
  });
});
