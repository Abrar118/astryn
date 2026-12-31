// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";

const active = vi.hoisted(() => ({
  ids: ["linear", "slack", "teams"] as string[],
  off: [] as { module: string; screen: string }[],
}));
const teamsLoaded = vi.hoisted(() => vi.fn());

vi.mock("@/lib/modules", async (orig) => ({
  ...(await orig<typeof import("@/lib/modules")>()),
  useModules: () => ({
    isActive: (id: string) => active.ids.includes(id),
    isScreenOn: (screen: string, id: string) =>
      active.ids.includes(id) && !active.off.some((d) => d.module === id && d.screen === screen),
  }),
}));
vi.mock("./InboxView", () => ({
  InboxView: ({ sourceTabs }: { sourceTabs?: ReactNode }) => <div>{sourceTabs}<p>linear page</p></div>,
}));
vi.mock("@/features/slack/SlackPage", () => ({ SlackPage: () => <p>slack page</p> }));
vi.mock("@/features/teams/TeamsPage", () => {
  teamsLoaded();
  return { TeamsPage: () => <p>teams page</p> };
});
vi.mock("@/features/google-chat/GoogleChatPage", () => ({ GoogleChatPage: () => <p>google chat page</p> }));
vi.mock("@/features/gmail/GmailPage", () => ({ GmailPage: () => <p>gmail page</p> }));

import { InboxPage } from "./InboxPage";

afterEach(() => {
  cleanup();
  localStorage.clear();
  active.ids = ["linear", "slack", "teams"];
  active.off = [];
});

describe("InboxPage", () => {
  it("shows one tab per active source and opens on the first", async () => {
    active.ids = ["slack", "teams"];
    render(<InboxPage />);
    expect(screen.getAllByRole("tab").map((t) => t.getAttribute("aria-label"))).toEqual(["Slack", "Teams"]);
    expect(await screen.findByText("slack page")).toBeTruthy();
  });

  it("adds Google Chat and Gmail tabs, in order, when those modules are active", async () => {
    active.ids = ["linear", "slack", "teams", "google-chat", "gmail"];
    render(<InboxPage />);
    expect(await screen.findByText("linear page")).toBeTruthy();
    expect(screen.getAllByRole("tab").map((t) => t.getAttribute("aria-label"))).toEqual(["Linear", "Slack", "Teams", "Google Chat", "Gmail"]);
    // Only the open tab spells out its name; the rest are icon-only.
    expect(screen.getByRole("tab", { name: "Linear" }).textContent).toBe("Linear");
    expect(screen.getByRole("tab", { name: "Slack" }).textContent).toBe("");
    fireEvent.click(screen.getByRole("tab", { name: "Gmail" }));
    expect(await screen.findByText("gmail page")).toBeTruthy();
    fireEvent.click(screen.getByRole("tab", { name: "Google Chat" }));
    expect(await screen.findByText("google chat page")).toBeTruthy();
  });

  it("switches with the arrow keys and remembers the source", async () => {
    const { unmount } = render(<InboxPage />);
    fireEvent.keyDown(await screen.findByRole("tab", { name: "Linear" }), { key: "ArrowRight" });
    expect(await screen.findByText("slack page")).toBeTruthy();
    expect(screen.getByRole("tab", { name: "Slack" }).getAttribute("aria-selected")).toBe("true");
    unmount();
    render(<InboxPage />);
    expect(await screen.findByText("slack page")).toBeTruthy();
  });

  it("falls back to the first source when the remembered one is off", async () => {
    localStorage.setItem("astryn.inbox.source", "teams");
    active.ids = ["linear", "slack"];
    render(<InboxPage />);
    expect(await screen.findByText("linear page")).toBeTruthy();
  });

  it("shows no tab strip for a single source", async () => {
    active.ids = ["linear"];
    render(<InboxPage />);
    expect(await screen.findByText("linear page")).toBeTruthy();
    expect(screen.queryByRole("tablist")).toBeNull();
  });

  it("never imports a disabled provider's page module", async () => {
    active.ids = ["linear", "slack"];
    render(<InboxPage />);
    expect(await screen.findByText("linear page")).toBeTruthy();
    expect(screen.queryByRole("tab", { name: "Teams" })).toBeNull();
    expect(teamsLoaded).not.toHaveBeenCalled();
  });

  it("hides only the source whose Inbox switch is off", async () => {
    active.ids = ["linear", "slack", "teams"];
    active.off = [{ module: "slack", screen: "inbox" }];
    render(<InboxPage />);
    expect(await screen.findByText("linear page")).toBeTruthy();
    expect(screen.getAllByRole("tab").map((t) => t.getAttribute("aria-label"))).toEqual(["Linear", "Teams"]);
    expect(screen.queryByRole("tab", { name: "Slack" })).toBeNull();
  });
});
