import { describe, expect, it } from "vitest";
import type { GoogleEvent } from "@/lib/commands";
import { dhakaWallClock, eventTimeLabel, eventsOnDay, isShortEvent, toCalendarEvent } from "./googleEvents";

const ev = (over: Partial<GoogleEvent>): GoogleEvent => ({
  accountId: "a1", accountEmail: "work@corp.example", id: "a", calendarId: "me", calendarName: "Work",
  calendarColor: null, title: "Standup", description: null, location: null, htmlLink: null, meetLink: null,
  allDay: false, startAt: "2026-12-06T20:30:00Z", endAt: "2026-12-06T21:00:00Z", startDay: "2026-12-07",
  endDay: "2026-12-07", attendeeCount: 0, ...over,
});

describe("Google event helpers", () => {
  it("draws timed events at their Asia/Dhaka wall-clock time whatever the machine zone", () => {
    expect(dhakaWallClock("2026-12-06T20:30:00Z")).toBe("2026-12-07T02:30:00");
    const input = toCalendarEvent(ev({}));
    expect(input.id).toBe("google:a1:me:a");
    expect(input.start).toBe("2026-12-07T02:30:00");
    expect(input.allDay).toBe(false);
    expect(input.editable).toBe(false);
    expect(input.extendedProps).toMatchObject({ google: { id: "a" } });
  });

  it("keeps all-day events as dates with an exclusive end", () => {
    const input = toCalendarEvent(ev({ allDay: true, startAt: "2026-12-10", endAt: "2026-12-12", startDay: "2026-12-10", endDay: "2026-12-11" }));
    expect([input.start, input.end, input.allDay]).toEqual(["2026-12-10", "2026-12-12", true]);
  });

  it("labels times in Dhaka and spans of days", () => {
    expect(eventTimeLabel(ev({}))).toBe("02:30–03:00");
    expect(eventTimeLabel(ev({ allDay: true, startDay: "2026-12-10", endDay: "2026-12-10" }))).toBe("All day");
    expect(eventTimeLabel(ev({ allDay: true, startDay: "2026-12-10", endDay: "2026-12-11" }))).toBe("Dec 10 – Dec 11");
  });

  it("treats timed events of 45 minutes or less as short", () => {
    expect(isShortEvent(ev({}))).toBe(true);
    expect(isShortEvent(ev({ startAt: "2026-12-06T20:00:00Z", endAt: "2026-12-06T20:45:00Z" }))).toBe(true);
    expect(isShortEvent(ev({ startAt: "2026-12-06T20:00:00Z", endAt: "2026-12-06T20:46:00Z" }))).toBe(false);
    expect(isShortEvent(ev({ allDay: true, startAt: "2026-12-10", endAt: "2026-12-11" }))).toBe(false);
  });

  it("puts all-day events first and includes multi-day events on each day they touch", () => {
    const list = [
      ev({ id: "t", title: "Timed" }),
      ev({ id: "d", title: "Trip", allDay: true, startDay: "2026-12-06", endDay: "2026-12-08" }),
    ];
    expect(eventsOnDay(list, "2026-12-07").map((e) => e.id)).toEqual(["d", "t"]);
    expect(eventsOnDay(list, "2026-12-09")).toEqual([]);
  });
});
