/** Pure helpers behind the Issues table and timeline (sorting, timeline geometry) and the local sidebar. */
import type { LocalStatus, LocalTask, LocalTree } from "@/lib/commands";
import { addDays } from "@/lib/dates";
import { startDateOf, type Task } from "@/lib/tracker";

/** A list's workflow: its own statuses when it overrides the space's, else the space's. */
export function statusesForList(tree: LocalTree | undefined, listId: string): LocalStatus[] {
  if (!tree) return [];
  const list = tree.lists.find((l) => l.id === listId);
  if (!list) return [];
  const own = tree.statuses.filter((s) => s.scopeId === list.id);
  const statuses = own.length > 0 ? own : tree.statuses.filter((s) => s.scopeId === list.spaceId);
  return [...statuses].sort((a, b) => a.position - b.position);
}

export function isClosed(t: Pick<LocalTask, "stateType">): boolean {
  return t.stateType === "completed" || t.stateType === "canceled";
}

export type SortKey = "identifier" | "title" | "status" | "priority" | "due" | "start" | "estimate" | "sprint";
export type SortDir = "asc" | "desc";

const PRIORITY_RANK = (p: number) => (p === 0 ? 5 : p);
const CATEGORY_RANK: Record<string, number> = { backlog: 0, unstarted: 1, started: 2, completed: 3, canceled: 4 };

/** Sort for the table view; empty values always sort last. */
export function sortTasks(tasks: Task[], key: SortKey, dir: SortDir): Task[] {
  const value = (t: Task): string | number | null => {
    switch (key) {
      case "identifier": return t.identifier;
      case "title": return t.title.toLowerCase();
      case "status": return (CATEGORY_RANK[t.stateType] ?? 9) * 1000 + (t.stateName ? t.stateName.charCodeAt(0) : 0);
      case "priority": return PRIORITY_RANK(t.priority);
      case "due": return t.dueDate;
      case "start": return startDateOf(t);
      case "estimate": return t.estimate;
      case "sprint": return t.cycleNumber;
    }
  };
  const sign = dir === "asc" ? 1 : -1;
  return [...tasks].sort((a, b) => {
    const va = value(a);
    const vb = value(b);
    if (va === null && vb === null) return a.identifier.localeCompare(b.identifier);
    if (va === null) return 1;
    if (vb === null) return -1;
    const cmp = typeof va === "number" && typeof vb === "number" ? va - vb : String(va).localeCompare(String(vb));
    return sign * cmp || a.identifier.localeCompare(b.identifier);
  });
}

/** A short list key from a name: initials of several words, else the first letters. */
export function suggestKey(name: string, taken: string[]): string {
  const words = name.toUpperCase().match(/[A-Z][A-Z0-9]*/g) ?? [];
  let base = words.length > 1 ? words.map((w) => w[0]).join("").slice(0, 4) : (words[0] ?? "").slice(0, 4);
  if (!base) base = "L";
  if (!taken.includes(base)) return base;
  for (let n = 2; n < 100; n++) {
    const candidate = `${base.slice(0, 5)}${n}`;
    if (!taken.includes(candidate)) return candidate;
  }
  return base;
}

const DAY_MS = 86_400_000;
const utc = (d: string) => Date.parse(`${d}T00:00:00Z`);

export function daysBetween(from: string, to: string): number {
  return Math.round((utc(to) - utc(from)) / DAY_MS);
}

function sundayOnOrBefore(d: string): string {
  return addDays(d, -new Date(utc(d)).getUTCDay());
}

/** The timeline never spans more than this (one year either side of today, in whole weeks). */
export const MAX_TIMELINE_DAYS = 106 * 7;
const TIMELINE_REACH = 365;

/**
 * Whole weeks covering every dated task and today, with a week before and two
 * after — but no further than a year from today, so a far-off date stays cheap.
 */
export function timelineRange(tasks: Task[], today: string): { start: string; days: number } {
  const earliest = addDays(today, -TIMELINE_REACH);
  const latest = addDays(today, TIMELINE_REACH);
  const dates = [today, ...tasks.flatMap((t) => [startDateOf(t), t.dueDate].filter((d): d is string => !!d))]
    .map((d) => (d < earliest ? earliest : d > latest ? latest : d))
    .sort();
  const start = sundayOnOrBefore(addDays(dates[0], -7));
  const end = addDays(dates[dates.length - 1], 14);
  const days = Math.min(MAX_TIMELINE_DAYS, Math.max(42, Math.ceil((daysBetween(start, end) + 1) / 7) * 7));
  return { start, days };
}

/** A bar limited to `[0, days)`; null when it lies entirely outside. */
export function clipBar(bar: { offset: number; span: number }, days: number): { offset: number; span: number } | null {
  const from = Math.max(0, bar.offset);
  const to = Math.min(days, bar.offset + bar.span);
  return to > from ? { offset: from, span: to - from } : null;
}

/** Bar geometry in days from `rangeStart`; a single date (or a start after the due date) is a one-day bar. */
export function barFor(t: Task, rangeStart: string): { offset: number; span: number } | null {
  const from = startDateOf(t);
  const end = t.dueDate ?? from;
  if (!end) return null;
  const start = from && t.dueDate && from <= t.dueDate ? from : end;
  return { offset: daysBetween(rangeStart, start), span: daysBetween(start, end) + 1 };
}
