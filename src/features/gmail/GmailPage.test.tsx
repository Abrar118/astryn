// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { GmailInbox, GoogleAccountStatus } from "@/lib/commands";

const hooks = vi.hoisted(() => ({
  useGmailInbox: vi.fn(),
  useGmailSync: vi.fn(),
  useGoogleReady: vi.fn(),
  formatAccountFailures: (accounts: { email: string | null; accountId: string; message: string | null; ok: boolean }[]) =>
    accounts
      .filter((a) => !a.ok)
      .map((a) => `${a.email ?? a.accountId} — ${a.message ?? "sync failed"}`)
      .join("; "),
}));
const setActiveView = vi.hoisted(() => vi.fn());
const openUrl = vi.hoisted(() => vi.fn());
const gmailOpenLink = vi.hoisted(() => vi.fn());
vi.mock("@/lib/googleQueries", () => hooks);
vi.mock("@/lib/tabs", () => ({ useWorkspace: () => ({ setActiveView }) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl }));
const getGmailThread = vi.hoisted(() => vi.fn());
vi.mock("@/lib/commands", () => ({ gmailOpenLink, getGmailThread }));

import { GmailPage, mailTime } from "./GmailPage";

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

const acct1: GoogleAccountStatus = {
  id: "a1",
  state: "connected",
  email: "work@corp.example",
  scopes: [],
  services: ["gmail"],
  reconnect: [],
};
const acct2: GoogleAccountStatus = {
  id: "a2",
  state: "connected",
  email: "home@gmail.example",
  scopes: [],
  services: ["gmail"],
  reconnect: [],
};

const inbox: GmailInbox = {
  lastSyncedAt: null,
  threads: [
    {
      accountId: "a1",
      accountEmail: "work@corp.example",
      threadId: "t1",
      fromName: "Ada Lovelace",
      fromAddr: "ada@x.example",
      subject: "Engine review",
      snippet: "See the attached notes",
      dateMs: Date.now() - 5 * 60_000,
      category: "primary",
      important: true,
      starred: false,
      messageCount: 2,
    },
    {
      accountId: "a2",
      accountEmail: "home@gmail.example",
      threadId: "t2",
      fromName: null,
      fromAddr: "news@x.example",
      subject: "Weekly digest",
      snippet: "",
      dateMs: Date.now() - 3 * 86_400_000,
      category: "updates",
      important: false,
      starred: true,
      messageCount: 1,
    },
  ],
};

function setup(
  ready = true,
  data: GmailInbox | undefined = inbox,
  accounts: GoogleAccountStatus[] = [acct1],
  syncData?: {
    accounts: { accountId: string; email: string | null; ok: boolean; error: string | null; message: string | null }[];
    catchingUp?: { accountId: string; email: string | null; remaining: number }[];
    rateLimited?: boolean;
  },
) {
  hooks.useGoogleReady.mockReturnValue({ ready, needsReconnect: false, loaded: true, accounts });
  hooks.useGmailInbox.mockReturnValue({ data });
  hooks.useGmailSync.mockReturnValue({ isFetching: false, isError: false, data: syncData, refetch: vi.fn() });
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
    // Single account: hides per-row account email.
    expect(screen.queryByText("work@corp.example")).toBeNull();
  });

  it("shows each thread's account email when more than one account serves Gmail", () => {
    setup(true, inbox, [acct1, acct2]);
    render(<GmailPage />);
    expect(screen.getByText("work@corp.example")).toBeTruthy();
    expect(screen.getByText("home@gmail.example")).toBeTruthy();
  });

  it("shows which account failed when one account fails sync", () => {
    setup(true, inbox, [acct1, acct2], {
      accounts: [
        { accountId: "a1", email: "work@corp.example", ok: false, error: "auth", message: "Google sign-in expired. Sign in again." },
        { accountId: "a2", email: "home@gmail.example", ok: true, error: null, message: null },
      ],
    });
    render(<GmailPage />);
    expect(screen.getByRole("alert").textContent).toContain("work@corp.example");
  });

  it("shows a quiet status line summing remaining catch-up messages across accounts", () => {
    setup(true, inbox, [acct1, acct2], {
      accounts: [
        { accountId: "a1", email: "work@corp.example", ok: true, error: null, message: null },
        { accountId: "a2", email: "home@gmail.example", ok: true, error: null, message: null },
      ],
      catchingUp: [
        { accountId: "a1", email: "work@corp.example", remaining: 220 },
        { accountId: "a2", email: "home@gmail.example", remaining: 120 },
      ],
      rateLimited: true,
    });
    render(<GmailPage />);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByText("Reading older mail: 340 messages left.").getAttribute("role")).toBe("status");
  });

  it("filters by category", () => {
    setup();
    render(<GmailPage />);
    fireEvent.click(screen.getByRole("button", { name: /^Updates/ }));
    expect(screen.getByText("Weekly digest")).toBeTruthy();
    expect(screen.queryByText("Engine review")).toBeNull();
  });

  it("opens a thread in Gmail through the Rust-built link for its account", async () => {
    setup();
    gmailOpenLink.mockResolvedValue("https://mail.google.com/mail/?authuser=work%40corp.example#inbox/t1");
    render(<GmailPage />);
    fireEvent.click(screen.getByRole("button", { name: /Open in Gmail: Engine review/ }));
    await waitFor(() =>
      expect(openUrl).toHaveBeenCalledWith("https://mail.google.com/mail/?authuser=work%40corp.example#inbox/t1"),
    );
    expect(gmailOpenLink).toHaveBeenCalledWith("a1", "t1");
  });

  it("expands a row to its thread text, showing markup as literal text", async () => {
    setup();
    const markup = '<img src="x" onerror="alert(1)">\n<a href="https://evil.example">click</a>';
    const message = { fromName: "Ada Lovelace", fromAddr: "ada@x.example", toAddrs: [], ccAddrs: [], subject: "Engine review", snippet: "", dateMs: Date.now(), unread: false };
    getGmailThread.mockResolvedValue([
      { ...message, id: "m1", bodyText: markup, sent: false },
      { ...message, id: "m2", bodyText: "Done", sent: true },
    ]);
    const { container } = render(<GmailPage />);
    expect(getGmailThread).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: /^Expand Engine review/ }));
    const body = await screen.findByText((_, el) => el?.tagName === "P" && el.textContent === markup);
    expect(body.children).toHaveLength(0);
    expect(container.querySelector("img, a")).toBeNull();
    expect(screen.getByText("You")).toBeTruthy();
    expect(getGmailThread).toHaveBeenCalledWith("a1", "t1");
    expect(openUrl).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: /^Collapse Engine review/ }));
    expect(screen.queryByText("Done")).toBeNull();
  });

  it("reads an open thread again after a sync, even when the row did not change", async () => {
    setup();
    const message = { id: "m1", fromName: "Ada", fromAddr: null, toAddrs: [], ccAddrs: [], subject: "Engine review", snippet: "", dateMs: 1, unread: true, sent: false };
    getGmailThread.mockResolvedValue([{ ...message, bodyText: "before" }]);
    const { rerender } = render(<GmailPage />);
    fireEvent.click(screen.getByRole("button", { name: /^Expand Engine review/ }));
    await screen.findByText("before");
    getGmailThread.mockResolvedValue([{ ...message, bodyText: "after" }]);
    hooks.useGmailInbox.mockReturnValue({ data: inbox, dataUpdatedAt: 2 });
    rerender(<GmailPage />);
    await screen.findByText("after");
  });

  it("says so when a thread cannot be read", async () => {
    setup();
    getGmailThread.mockRejectedValue("internal");
    render(<GmailPage />);
    fireEvent.click(screen.getByRole("button", { name: /^Expand Engine review/ }));
    expect(await screen.findByText("Couldn't read this thread.")).toBeTruthy();
  });

  it("asks to sign in and deep-links to Settings when Google is not ready", () => {
    setup(false, inbox, []);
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
