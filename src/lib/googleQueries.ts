import { useEffect } from "react";
import { useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import {
  errorText,
  getGoogleStatus,
  getGoogleTaskDetail,
  listGoogleCalendars,
  listGoogleEvents,
  listGoogleTasks,
  syncGoogleCalendar,
  syncGoogleTasks,
  type IssueFilters,
} from "./commands";
import { GOOGLE_MODULES, useModules } from "./modules";

/** Google hooks, keyed `google-*`. Status is offline (keychain + settings) so it is not module-gated. */

export const GOOGLE_STATUS_KEY = ["google-status"] as const;

/** True while any Google module is on, so Google Settings and status checks apply. */
export function useGoogleModulesOn(): boolean {
  const { isActive } = useModules();
  return GOOGLE_MODULES.some((m) => isActive(m));
}

export function useGoogleStatus() {
  return useQuery({ queryKey: GOOGLE_STATUS_KEY, queryFn: getGoogleStatus });
}

export function useGoogleCalendars() {
  const on = useModules().isActive("google-calendar");
  return useQuery({ queryKey: ["google-calendars"], queryFn: listGoogleCalendars, enabled: on });
}

/** Cached events touching [start, end) in Dhaka days. Empty when the module is off. */
export function useGoogleEvents(range: { start: string; end: string }) {
  const on = useModules().isActive("google-calendar");
  return useQuery({
    queryKey: ["google-events", range.start, range.end],
    queryFn: () => listGoogleEvents(range.start, range.end),
    enabled: on,
  });
}

/**
 * Keep the cache fresh while a planner screen is open: one sync per five
 * minutes once signed in, then re-read the cached events. A failure shows one
 * toast; the cached events stay on screen.
 */
export function useGoogleCalendarSync() {
  const on = useModules().isActive("google-calendar");
  const { data: status } = useGoogleStatus();
  const qc = useQueryClient();
  const signedIn = status?.state === "connected" || status?.state === "unverified";
  const sync = useQuery({
    queryKey: ["google-calendar-sync"],
    queryFn: async () => {
      const r = await syncGoogleCalendar();
      void qc.invalidateQueries({ queryKey: ["google-events"] });
      void qc.invalidateQueries({ queryKey: ["google-calendars"] });
      return r;
    },
    enabled: on && signedIn,
    staleTime: 5 * 60_000,
    retry: false,
    refetchOnWindowFocus: false,
  });
  useEffect(() => {
    if (sync.error) gooeyToast.error("Google Calendar sync failed", { description: errorText(sync.error) });
  }, [sync.error]);
  return sync;
}

// ── Google Tasks (a tracker; its rows share the merged tracker caches) ────────

const TASK_READ_ROOTS = ["issues", "calendar", "unscheduled", "relations", "filter-options", "workflow-states"];

/** Refetch every cached Google Tasks read (task rows in the merged caches, details). */
export function invalidateGoogleTaskReads(qc: QueryClient) {
  for (const root of TASK_READ_ROOTS) void qc.invalidateQueries({ queryKey: [root, "google-tasks"] });
  void qc.invalidateQueries({ queryKey: ["google-task"] });
}

/**
 * Keep the Google Tasks cache fresh while any screen that reads tasks is open:
 * one sync per five minutes once signed in, then re-read the cached tasks. A
 * failure shows one toast (the query is shared, so this runs once per fetch);
 * the cached tasks stay on screen.
 */
export function useGoogleTasksSync() {
  const on = useModules().isActive("google-tasks");
  const qc = useQueryClient();
  return useQuery({
    queryKey: ["google-tasks-sync"],
    queryFn: async () => {
      if ((await getGoogleStatus()).state === "not_configured") return null;
      try {
        const r = await syncGoogleTasks();
        invalidateGoogleTaskReads(qc);
        return r;
      } catch (err) {
        gooeyToast.error("Google Tasks sync failed", { description: errorText(err) });
        throw err;
      }
    },
    enabled: on,
    staleTime: 5 * 60_000,
    retry: false,
    refetchOnWindowFocus: false,
  });
}

/** Google task rows, cached under the tracker key so merged screens share them. */
export function useGoogleTasks(filters: IssueFilters) {
  const on = useModules().isActive("google-tasks");
  return useQuery({
    queryKey: ["issues", "google-tasks", filters],
    queryFn: () => listGoogleTasks(filters),
    enabled: on,
  });
}

export function useGoogleTaskDetail(id: string | null) {
  const on = useModules().isActive("google-tasks");
  return useQuery({
    queryKey: ["google-task", id ?? ""],
    queryFn: () => getGoogleTaskDetail(id as string),
    enabled: on && !!id,
  });
}
