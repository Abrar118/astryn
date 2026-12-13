// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { GmailInbox } from "@/lib/commands";

const hooks = vi.hoisted(() => ({
  useGmailInbox: vi.fn(),
  useGmailSync: vi.fn(),
  useGoogleReady: vi.fn(),
  useGoogleStatus: vi.fn(),
}));
const setActiveView = vi.hoisted(() => vi.fn());
const openUrl = vi.hoisted(() => vi.fn());
const gmailOpenLink = vi.hoisted(() => vi.fn());
vi.mock("@/lib/googleQueries", () => hooks);
vi.mock("@/lib/tabs", () => ({ useWorkspace: () => ({ setActiveView }) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl }));
vi.mock("@/lib/commands", () => ({ gmailOpenLink }));

import { GmailPage, mailTime } from "./GmailPage";

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

const inbox: GmailInbox = {
  lastSyncedAt: null,
  threads: [
    { threadId: "t1", fromName: "Ada Lovelace", fromAddr: "ada@x.example", subject: "Engine review", snippet: "See the attached notes", dateMs: Date.now() - 5 * 60_000, category: "primary", important: true, starred: false, messageCount: 2 },
    { threadId: "t2", fromName: null, fromAddr: "news@x.example", subject: "Weekly digest", snippet: "", dateMs: Date.now() - 3 * 86_400_000, category: "updates", important: false, starred: true, messageCount: 1 },
  ],
};

function setup(ready = true, data: GmailInbox | undefined = inbox) {
  hooks.useGoogleStatus.mockReturnValue({ data: { state: "connected", email: "me@corp.example", reconnect: [] } });
  hooks.useGoogleReady.mockReturnValue({ ready, needsReconnect: false, loaded: true });
  hooks.useGmailInbox.mockReturnValue({ data });
  hooks.useGmailSync.mockReturnValue({ isFetching: false, isError: false, refetch: vi.fn() });
}

describe("GmailPage", () => {
  it("lists unread threads with sender, subject, snippet and category counts", () => {
    setup();
    render(<GmailPage />);
    expect(screen.getByText("Ada Lovelace")).toBeTruthy();
    expect(screen.getByText("Engine review")).toBeTruthy();
    expect(screen.getByText("See the attached notes")).toBeTruthy();
    expect(screen.getByText("news@x.example")).toBeTruthy();
    expect(screen.getByRole("button", { name: /^All/ }).textContent).toContain("2");
    expect(screen.getByRole("button", { name: /^Updates/ }).textContent).toContain("1");
    expect(screen.queryByRole("button", { name: /^Social/ })).toBeNull();
  });

  it("filters by category", () => {
    setup();
    render(<GmailPage />);
    fireEvent.click(screen.getByRole("button", { name: /^Updates/ }));
    expect(screen.getByText("Weekly digest")).toBeTruthy();
    expect(screen.queryByText("Engine review")).toBeNull();
  });

  it("opens a thread in Gmail through the Rust-built link", async () => {
    setup();
    gmailOpenLink.mockResolvedValue("https://mail.google.com/mail/u/0/#inbox/t1");
    render(<GmailPage />);
    fireEvent.click(screen.getByRole("button", { name: /Open in Gmail: Engine review/ }));
    await waitFor(() => expect(openUrl).toHaveBeenCalledWith("https://mail.google.com/mail/u/0/#inbox/t1"));
    expect(gmailOpenLink).toHaveBeenCalledWith("t1");
  });

  it("asks to sign in and deep-links to Settings when Google is not ready", () => {
    setup(false);
    render(<GmailPage />);
    fireEvent.click(screen.getByRole("button", { name: "Open Google settings" }));
    expect(setActiveView).toHaveBeenCalledWith("settings");
  });

  it("shows an empty state", () => {
    setup(true, { threads: [], lastSyncedAt: null });
    render(<GmailPage />);
    expect(screen.getByText("No unread mail.")).toBeTruthy();
  });
});

describe("mailTime", () => {
  it("is relative inside a day and an Asia/Dhaka date after", () => {
    const now = Date.parse("2026-12-12T12:00:00Z");
    expect(mailTime(now - 5 * 60_000, now)).toBe("5m");
    // 2026-12-10 19:00Z is already Dec 11 in Dhaka (UTC+6).
    expect(mailTime(Date.parse("2026-12-10T19:00:00Z"), now)).toBe("Dec 11");
  });
});
