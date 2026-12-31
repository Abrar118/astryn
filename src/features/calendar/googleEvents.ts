import type { EventInput } from "@fullcalendar/core";
import type { GoogleEvent } from "@/lib/commands";

const DHAKA = "Asia/Dhaka";

const wallClock = new Intl.DateTimeFormat("en-CA", {
  timeZone: DHAKA,
  year: "numeric",
  month: "2-digit",
  day: "2-digit",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hourCycle: "h23",
});

const clock = new Intl.DateTimeFormat("en-GB", { timeZone: DHAKA, hour: "2-digit", minute: "2-digit", hourCycle: "h23" });

/** An instant's Asia/Dhaka wall-clock time as a floating `YYYY-MM-DDTHH:mm:ss`, which FullCalendar
 *  (in its default local mode) draws as-is whatever this machine's zone is. */
export function dhakaWallClock(iso: string): string {
  const p = Object.fromEntries(wallClock.formatToParts(new Date(iso)).map((x) => [x.type, x.value]));
  return `${p.year}-${p.month}-${p.day}T${p.hour}:${p.minute}:${p.second}`;
}

export const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const shortDay = (day: string) => `${MONTHS[Number(day.slice(5, 7)) - 1]} ${Number(day.slice(8, 10))}`;

/** "10:00–10:30", "All day", or "Dec 10 – Dec 11" for a multi-day all-day event (Dhaka time). */
export function eventTimeLabel(e: GoogleEvent): string {
  if (e.allDay) return e.startDay === e.endDay ? "All day" : `${shortDay(e.startDay)} – ${shortDay(e.endDay)}`;
  const start = clock.format(new Date(e.startAt));
  const end = clock.format(new Date(e.endAt));
  const multiDay = e.startDay !== e.endDay;
  return start === end && !multiDay ? start : `${start}–${end}${multiDay ? ` (to ${shortDay(e.endDay)})` : ""}`;
}

/** The start time alone, for compact chips ("10:00"); empty for all-day events. */
export function eventStartLabel(e: GoogleEvent): string {
  return e.allDay ? "" : clock.format(new Date(e.startAt));
}

const SHORT_EVENT_MS = 45 * 60_000;

/** True when a timed event lasts 45 minutes or less. */
export function isShortEvent(e: GoogleEvent): boolean {
  if (e.allDay) return false;
  return Date.parse(e.endAt) - Date.parse(e.startAt) <= SHORT_EVENT_MS;
}

/** FullCalendar input for an event: read-only, tagged so the page can tell it from a task. */
export function toCalendarEvent(e: GoogleEvent): EventInput {
  return {
    id: `google:${e.accountId}:${e.calendarId}:${e.id}`,
    title: e.title,
    allDay: e.allDay,
    start: e.allDay ? e.startAt : dhakaWallClock(e.startAt),
    end: e.allDay ? e.endAt : dhakaWallClock(e.endAt),
    editable: false,
    extendedProps: { kind: "google", google: e },
  };
}

/** The events that touch `day` (Dhaka YYYY-MM-DD), all-day first, then by start time. */
export function eventsOnDay(events: readonly GoogleEvent[], day: string): GoogleEvent[] {
  return events
    .filter((e) => e.startDay <= day && day <= e.endDay)
    .sort((a, b) => Number(b.allDay) - Number(a.allDay) || a.startAt.localeCompare(b.startAt) || a.title.localeCompare(b.title));
}
