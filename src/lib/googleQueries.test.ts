import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));
vi.mock("goey-toast", () => ({ gooeyToast: { error: vi.fn(), success: vi.fn() } }));

import { GMAIL_CATCH_UP_MS, GMAIL_SYNC_MS, gmailRefetchInterval } from "./googleQueries";

describe("gmailRefetchInterval", () => {
  it("polls every 65s while any account is catching up and every 5m otherwise", () => {
    expect(GMAIL_CATCH_UP_MS).toBe(65_000);
    expect(GMAIL_SYNC_MS).toBe(5 * 60_000);
    expect(gmailRefetchInterval(undefined)).toBe(5 * 60_000);
    expect(
      gmailRefetchInterval({
        unreadThreads: 10,
        incremental: true,
        accounts: [],
        catchingUp: [],
        rateLimited: false,
      }),
    ).toBe(5 * 60_000);
    expect(
      gmailRefetchInterval({
        unreadThreads: 10,
        incremental: false,
        accounts: [],
        catchingUp: [{ accountId: "a1", email: "me@corp.example", remaining: 120 }],
        rateLimited: false,
      }),
    ).toBe(65_000);
  });
});
