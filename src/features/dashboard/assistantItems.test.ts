import { describe, expect, it } from "vitest";
import type { RankedItem } from "@/lib/commands";
import type { AttentionItem } from "./dashboard";
import { itemVersion } from "./needsMemory";
import { formatDhakaTime, fromAssistant } from "./assistantItems";

function ranked(overrides: Partial<RankedItem> & Pick<RankedItem, "key" | "source">): RankedItem {
  return {
    version: "v1",
    context: "ctx",
    title: "Title",
    detail: "Detail",
    rank: 3,
    sortAt: "2026-12-30T04:00:00Z",
    priority: null,
    reason: null,
    action: null,
    labelled: null,
    ...overrides,
  };
}

function fixedItem(overrides: Partial<AttentionItem> & Pick<AttentionItem, "key" | "source" | "target">): AttentionItem {
  return {
    entityId: "e1",
    context: "ctx",
    title: "Fixed",
    detail: "Fixed detail",
    tone: "neutral",
    rank: 3,
    sortAt: "",
    ...overrides,
  };
}

describe("fromAssistant", () => {
  it("parses keys including ids that contain colons and skips unknown prefixes", () => {
    const rows: RankedItem[] = [
      ranked({ key: "ticket:linear:iss:12:34", source: "ticket", rank: 0 }),
      ranked({ key: "pr:github:org/repo:42", source: "pr", rank: 1 }),
      ranked({ key: "pr:gitlab:grp/proj:99", source: "pr", rank: 2 }),
      ranked({ key: "pr:bitbucket:ws/repo:7", source: "pr", rank: 2 }),
      ranked({
        key: "meeting:evt:sub:1:2026-12-30T10:00:00Z",
        source: "meeting",
        rank: 1,
        sortAt: "2026-12-30T10:00:00Z",
      }),
      ranked({ key: "chat:google-chat:spaces/A:threads/B", source: "chat", rank: 3 }),
      ranked({ key: "chat:slack:C123:1700.001", source: "chat", rank: 3 }),
      ranked({ key: "mail:acct1:thread:99", source: "mail", rank: 3 }),
      ranked({ key: "unknown:a:b", source: "mail", rank: 3 }),
      ranked({ key: "pr:gitea:123", source: "pr", rank: 2 }),
      ranked({ key: "chat:teams:123", source: "chat", rank: 3 }),
    ];

    const { items, ignored } = fromAssistant(rows, []);
    expect(ignored).toEqual([]);
    expect(items.map((i) => [i.source, i.target, i.entityId])).toEqual([
      ["task", "issue", "iss:12:34"],
      ["github", "prs", "org/repo:42"],
      ["gitlab", "gitlab-mrs", "grp/proj:99"],
      ["bitbucket", "bitbucket-prs", "ws/repo:7"],
      ["meeting", "calendar", "evt:sub:1"],
      ["chat", "chat", "spaces/A:threads/B"],
      ["slack", "inbox", "C123:1700.001"],
      ["mail", "inbox", "thread:99"],
    ]);
    expect(items.every((i) => i.assistantKey === i.key)).toBe(true);
  });

  it("assigns tones by fixed rank, model priority, and source", () => {
    const rows: RankedItem[] = [
      ranked({ key: "ticket:linear:t1", source: "ticket", rank: 0, priority: "later" }),
      ranked({ key: "pr:github:p1", source: "pr", rank: 1, priority: "later" }),
      ranked({ key: "meeting:m1:2026-12-30T10:00:00Z", source: "meeting", rank: 1, sortAt: "2026-12-30T10:00:00Z" }),
      ranked({ key: "mail:a:m2", source: "mail", rank: 4, priority: "urgent" }),
      ranked({ key: "pr:gitlab:p2", source: "pr", rank: 2, priority: "today" }),
      ranked({ key: "mail:a:m3", source: "mail", rank: 4, priority: "later" }),
      ranked({ key: "chat:google-chat:c1", source: "chat", rank: 3, priority: null }),
      ranked({ key: "chat:slack:c2", source: "chat", rank: 3, priority: "later" }),
      ranked({ key: "pr:bitbucket:p3", source: "pr", rank: 2, priority: null }),
    ];

    const { items } = fromAssistant(rows, []);
    expect(items.map((i) => i.tone)).toEqual([
      "danger",
      "danger",
      "warning",
      "danger",
      "warning",
      "neutral",
      "neutral",
      "neutral",
      "info",
    ]);
  });

  it("splits ignored rows unless rank is 0 or 1 or labelled urgent", () => {
    const rows: RankedItem[] = [
      ranked({ key: "ticket:linear:t0", source: "ticket", rank: 0, priority: "ignore" }),
      ranked({ key: "pr:github:p1", source: "pr", rank: 1, priority: "ignore" }),
      ranked({ key: "mail:a:urgent-label", source: "mail", rank: 4, priority: "ignore", labelled: true }),
      ranked({ key: "mail:a:skip-1", source: "mail", rank: 2, priority: "ignore", labelled: null }),
      ranked({ key: "mail:a:skip-2", source: "mail", rank: 4, priority: "ignore", labelled: false }),
      ranked({ key: "mail:a:keep-later", source: "mail", rank: 4, priority: "later" }),
    ];

    const { items, ignored } = fromAssistant(rows, []);
    expect(items.map((i) => i.key)).toEqual([
      "ticket:linear:t0",
      "pr:github:p1",
      "mail:a:urgent-label",
      "mail:a:keep-later",
    ]);
    expect(ignored.map((i) => i.key)).toEqual([
      "mail:a:skip-1",
      "mail:a:skip-2",
    ]);
  });

  it("keeps only whatsapp and inbox from fixed and appends them after assistant items", () => {
    const rows: RankedItem[] = [
      ranked({ key: "mail:a:t1", source: "mail", rank: 3 }),
    ];
    const fixed: AttentionItem[] = [
      fixedItem({ key: "task:1", source: "task", target: "issue" }),
      fixedItem({ key: "github:1", source: "github", target: "prs" }),
      fixedItem({ key: "whatsapp:w1", source: "whatsapp", target: "whatsapp" }),
      fixedItem({ key: "inbox:n1", source: "inbox", target: "inbox" }),
    ];

    const { items } = fromAssistant(rows, fixed);
    expect(items.map((i) => i.key)).toEqual(["mail:a:t1", "whatsapp:w1", "inbox:n1"]);
    expect(items[1].assistantKey).toBeUndefined();
    expect(items[2].assistantKey).toBeUndefined();
  });

  it("keeps itemVersion stable when only reason or action changes", () => {
    const first = fromAssistant([
      ranked({
        key: "mail:a:t1",
        source: "mail",
        detail: "Unread",
        sortAt: "2026-12-30T04:00:00Z",
        reason: "First reason",
        action: "Reply",
      }),
    ], []).items[0];
    const second = fromAssistant([
      ranked({
        key: "mail:a:t1",
        source: "mail",
        detail: "Unread",
        sortAt: "2026-12-30T04:00:00Z",
        reason: "Completely different reason",
        action: "Call them",
      }),
    ], []).items[0];

    expect(itemVersion(first)).toBe(itemVersion(second));
  });
});

describe("formatDhakaTime", () => {
  it("formats UTC timestamps in Asia/Dhaka 24-hour time", () => {
    expect(formatDhakaTime("2026-12-30T03:02:00Z")).toBe("09:02");
    expect(formatDhakaTime("2026-12-30T18:05:00Z")).toBe("00:05");
    expect(formatDhakaTime("invalid")).toBe("");
  });
});
