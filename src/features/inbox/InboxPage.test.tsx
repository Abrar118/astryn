// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";

const active = vi.hoisted(() => ({ ids: ["linear", "slack", "teams"] as string[] }));

vi.mock("@/lib/modules", async (orig) => ({
  ...(await orig<typeof import("@/lib/modules")>()),
  useModules: () => ({ isActive: (id: string) => active.ids.includes(id) }),
}));
vi.mock("./InboxView", () => ({
  InboxView: ({ sourceTabs }: { sourceTabs?: ReactNode }) => <div>{sourceTabs}<p>linear page</p></div>,
}));
vi.mock("@/features/slack/SlackPage", () => ({ SlackPage: () => <p>slack page</p> }));
vi.mock("@/features/teams/TeamsPage", () => ({ TeamsPage: () => <p>teams page</p> }));
vi.mock("@/features/google-chat/GoogleChatPage", () => ({ GoogleChatPage: () => <p>google chat page</p> }));
vi.mock("@/features/gmail/GmailPage", () => ({ GmailPage: () => <p>gmail page</p> }));

import { InboxPage } from "./InboxPage";

afterEach(() => {
  cleanup();
  localStorage.clear();
  active.ids = ["linear", "slack", "teams"];
});

describe("InboxPage", () => {
  it("shows one tab per active source and opens on the first", () => {
    active.ids = ["slack", "teams"];
    render(<InboxPage />);
    expect(screen.getAllByRole("tab").map((t) => t.getAttribute("aria-label"))).toEqual(["Slack", "Teams"]);
    expect(screen.getByText("slack page")).toBeTruthy();
  });

  it("adds Google Chat and Gmail tabs, in order, when those modules are active", () => {
    active.ids = ["linear", "slack", "teams", "google-chat", "gmail"];
    render(<InboxPage />);
    expect(screen.getAllByRole("tab").map((t) => t.getAttribute("aria-label"))).toEqual(["Linear", "Slack", "Teams", "Google Chat", "Gmail"]);
    // Only the open tab spells out its name; the rest are icon-only.
    expect(screen.getByRole("tab", { name: "Linear" }).textContent).toBe("Linear");
    expect(screen.getByRole("tab", { name: "Slack" }).textContent).toBe("");
    fireEvent.click(screen.getByRole("tab", { name: "Gmail" }));
    expect(screen.getByText("gmail page")).toBeTruthy();
    fireEvent.click(screen.getByRole("tab", { name: "Google Chat" }));
    expect(screen.getByText("google chat page")).toBeTruthy();
  });

  it("switches with the arrow keys and remembers the source", () => {
    const { unmount } = render(<InboxPage />);
    fireEvent.keyDown(screen.getByRole("tab", { name: "Linear" }), { key: "ArrowRight" });
    expect(screen.getByText("slack page")).toBeTruthy();
    expect(screen.getByRole("tab", { name: "Slack" }).getAttribute("aria-selected")).toBe("true");
    unmount();
    render(<InboxPage />);
    expect(screen.getByText("slack page")).toBeTruthy();
  });

  it("falls back to the first source when the remembered one is off", () => {
    localStorage.setItem("astryn.inbox.source", "teams");
    active.ids = ["linear", "slack"];
    render(<InboxPage />);
    expect(screen.getByText("linear page")).toBeTruthy();
  });

  it("shows no tab strip for a single source", () => {
    active.ids = ["linear"];
    render(<InboxPage />);
    expect(screen.queryByRole("tablist")).toBeNull();
    expect(screen.getByText("linear page")).toBeTruthy();
  });
});
