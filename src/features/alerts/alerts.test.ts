import { describe, expect, it } from "vitest";
import type { ChatCatchup, GoogleEvent, WhatsappAccount } from "@/lib/commands";
import { diffAlerts, summarize, type Alert } from "./alerts";
import { chatAlerts, meetingAlerts, whatsappAlerts } from "./sources";

const alert = (key: string, group?: string): Alert => ({ key, group, title: key, body: "b" });

describe("diffAlerts", () => {
  it("treats the first read of a source as backlog, then reports only new keys", () => {
    const first = diffAlerts({}, { github: [alert("a")] });
    expect(first.fresh).toEqual([]);
    const second = diffAlerts(first.seen, { github: [alert("a"), alert("b")] });
    expect(second.fresh.map((a) => a.key)).toEqual(["b"]);
  });

  it("keeps what was seen while a source is not loaded", () => {
    const { fresh, seen } = diffAlerts({ github: ["a"] }, { github: undefined });
    expect(fresh).toEqual([]);
    expect(seen.github).toEqual(["a"]);
  });

  it("reports a thing again once it has gone away and come back", () => {
    const gone = diffAlerts({ github: ["a"] }, { github: [] });
    expect(diffAlerts(gone.seen, { github: [alert("a")] }).fresh).toHaveLength(1);
  });

  it("summarizes a burst", () => {
    expect(summarize([alert("a"), alert("b")])).toHaveLength(2);
    expect(summarize(["a", "b", "c", "d"].map((k) => alert(k)))).toEqual([
      { title: "4 new things need you", body: "a, b, c" },
    ]);
  });
});

describe("sources", () => {
  const account = (unread: number): WhatsappAccount => ({ id: "x", name: "Personal", unread });

  it("notifies when a WhatsApp count rises, not when it falls", () => {
    const three = diffAlerts({}, { whatsapp: whatsappAlerts([account(3)]) });
    expect(three.fresh).toHaveLength(1);
    expect(diffAlerts(three.seen, { whatsapp: whatsappAlerts([account(2)]) }).fresh).toEqual([]);
    expect(diffAlerts(three.seen, { whatsapp: whatsappAlerts([account(4)]) }).fresh).toHaveLength(1);
  });

  it("announces a meeting only within ten minutes of its start", () => {
    const event = { id: "e", title: "Standup", allDay: false, startAt: "2026-12-26T10:00:00Z" } as GoogleEvent;
    expect(meetingAlerts([event], new Date("2026-12-26T09:45:00Z"))).toEqual([]);
    expect(meetingAlerts([event], new Date("2026-12-26T09:52:00Z"))).toHaveLength(1);
    expect(meetingAlerts([event], new Date("2026-12-26T10:01:00Z"))).toEqual([]);
  });

  it("shows one alert per chat when it is both a direct message and a mention", () => {
    const chat = {
      lastSyncedAt: null,
      threads: [],
      conversations: [{ id: "c", kind: "dm", name: "Sam", unreadCount: 1, latestTs: "1", latestSnippet: "hi" }],
      mentions: [{ conversationId: "c", ts: "1", userName: "Sam", text: "hi" }],
    } as unknown as ChatCatchup;
    const { fresh } = diffAlerts({ chat: [] }, { chat: chatAlerts(chat) });
    expect(fresh.map((a) => a.title)).toEqual(["Sam mentioned you"]);
  });
});
