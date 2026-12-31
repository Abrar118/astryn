import { useSyncExternalStore } from "react";
import { PRIORITY_LABELS, PRIORITY_ORDER } from "@/features/issues/IssueRow";
import type { CalendarIssue } from "@/lib/commands";
import { trackerOf, type TrackerId } from "@/lib/tracker";

/** Persisted list of hidden task filter keys on the calendar. */
export const HIDDEN_TASKS_KEY = "astryn.calendarHiddenTasks";

export const TASK_STATUSES: readonly { key: string; label: string; types: readonly string[] }[] = [
  { key: "status:backlog", label: "Backlog", types: ["triage", "backlog"] },
  { key: "status:unstarted", label: "To do", types: ["unstarted"] },
  { key: "status:started", label: "In progress", types: ["started"] },
  { key: "status:completed", label: "Done", types: ["completed"] },
  { key: "status:canceled", label: "Canceled", types: ["canceled"] },
];

export const TASK_PRIORITIES: readonly { key: string; label: string; priority: number }[] = PRIORITY_ORDER.map(
  (priority) => ({
    key: `priority:${priority}`,
    label: PRIORITY_LABELS[priority] ?? "No priority",
    priority,
  }),
);

export const trackerKey = (id: TrackerId): string => `tracker:${id}`;

/** Pure: validate persisted hidden-filter keys JSON. Anything invalid falls back to an empty array, duplicates removed. */
export function parseHidden(raw: string | null): string[] {
  let value: unknown;
  try {
    value = JSON.parse(raw ?? "null");
  } catch {
    return [];
  }
  if (!Array.isArray(value)) return [];
  return [...new Set(value.filter((k): k is string => typeof k === "string"))];
}

/** Pure: true unless the task's tracker, status group or priority key is hidden. */
export function isTaskShown(
  task: Pick<CalendarIssue, "id" | "stateType" | "priority">,
  hidden: readonly string[],
): boolean {
  if (hidden.length === 0) return true;
  if (hidden.includes(trackerKey(trackerOf(task.id)))) return false;
  const status = TASK_STATUSES.find((s) => s.types.includes(task.stateType));
  if (status && hidden.includes(status.key)) return false;
  if (hidden.includes(`priority:${task.priority}`)) return false;
  return true;
}

// Snapshot cache + listeners so `useSyncExternalStore` gets a stable reference
// and every subscribed view updates when a filter changes.
let cached: string[] | null = null;
const listeners = new Set<() => void>();

function readHidden(): string[] {
  if (!cached) {
    try {
      cached = parseHidden(localStorage.getItem(HIDDEN_TASKS_KEY));
    } catch {
      cached = [];
    }
  }
  return cached;
}

function writeHidden(keys: string[]): void {
  cached = [...new Set(keys)];
  try {
    localStorage.setItem(HIDDEN_TASKS_KEY, JSON.stringify(cached));
  } catch {
    /* storage unavailable — keep in-memory only */
  }
  for (const l of listeners) l();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** Reactive hidden calendar task filter keys. */
export function useHiddenTaskFilters(): string[] {
  return useSyncExternalStore(subscribe, readHidden);
}

export function setTaskFilterHidden(key: string, hidden: boolean): void {
  const current = readHidden();
  if (hidden) {
    if (current.includes(key)) return;
    writeHidden([...current, key]);
  } else {
    if (!current.includes(key)) return;
    writeHidden(current.filter((k) => k !== key));
  }
}

export function showAllTasks(): void {
  if (readHidden().length === 0) return;
  writeHidden([]);
}
