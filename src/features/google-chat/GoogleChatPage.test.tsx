// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ChatCatchup } from "@/lib/commands";

const hooks = vi.hoisted(() => ({
  useGoogleChatCatchup: vi.fn(),
  useGoogleChatSync: vi.fn(),
  useGoogleReady: vi.fn(),
}));
const setActiveView = vi.hoisted(() => vi.fn());
const openUrl = vi.hoisted(() => vi.fn());
const googleChatOpenLink = vi.hoisted(() => vi.fn());
vi.mock("@/lib/googleQueries", () => hooks);
vi.mock("@/lib/tabs", () => ({ useWorkspace: () => ({ setActiveView, openIssueTab: vi.fn() }) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl }));
vi.mock("@/lib/commands", () => ({ googleChatOpenLink, getGoogleChatMessages: vi.fn() }));

import { GoogleChatPage } from "./GoogleChatPage";

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

const board: ChatCatchup = {
  lastSyncedAt: null,
  threads: [],
  mentions: [],
  conversations: [
    { id: "AAA", kind: "channel", name: "Eng", partnerUserId: null, unreadCount: 3, hasMention: false, unreadThreads: 0, latestTs: "m1", latestSnippet: "deploy done" },
    { id: "BBB", kind: "dm", name: "Grace", partnerUserId: null, unreadCount: 1, hasMention: true, unreadThreads: 0, latestTs: "m2", latestSnippet: "ping" },
  ],
};

function setup(ready: boolean, needsReconnect = false) {
  hooks.useGoogleReady.mockReturnValue({
    ready,
    needsReconnect,
    loaded: true,
    accounts: [
      { id: "a1", state: "connected", email: "me@corp.example", scopes: [], services: ["google-chat"], reconnect: [] },
    ],
  });
  hooks.useGoogleChatCatchup.mockReturnValue({ data: board });
  hooks.useGoogleChatSync.mockReturnValue({ isFetching: false, isError: false, refetch: vi.fn() });
}

describe("GoogleChatPage", () => {
  it("shows all four sections with spaces and chats", () => {
    setup(true);
    render(<GoogleChatPage />);
    for (const title of ["Mentions", "Chats", "Threads", "Spaces"]) expect(screen.getByText(title)).toBeTruthy();
    expect(screen.getByText("Eng")).toBeTruthy();
    expect(screen.getByText("Grace")).toBeTruthy();
  });

  it("opens a space through the Rust-built link", async () => {
    setup(true);
    googleChatOpenLink.mockResolvedValue("https://chat.google.com/room/AAA");
    render(<GoogleChatPage />);
    fireEvent.click(screen.getAllByRole("button", { name: "Open in Google Chat" })[1]);
    await waitFor(() => expect(openUrl).toHaveBeenCalledWith("https://chat.google.com/room/AAA"));
  });

  it("asks to reconnect when the grant lacks Chat scopes", () => {
    setup(false, true);
    render(<GoogleChatPage />);
    expect(screen.getByText(/Reconnect Google/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Connect Google Chat" }));
    expect(setActiveView).toHaveBeenCalledWith("settings");
  });
});
