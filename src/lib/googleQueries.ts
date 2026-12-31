import { useEffect } from "react";
import { useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import {
  errorText,
  getGoogleChatCatchup,
  getGoogleStatus,
  getGoogleTaskDetail,
  listGmailInbox,
  listGoogleCalendars,
  listGoogleEvents,
  listGoogleTasks,
  syncGmail,
  syncGoogleCalendar,
  syncGoogleChat,
  syncGoogleTasks,
  type IssueFilters,
  type ModuleId,
} from "./commands";
import { CHAT_EVERY_MS, liveSync, PLANNER_EVERY_MS, syncFailed, syncOk } from "./liveSync";
import { GOOGLE_MODULES, useModules } from "./modules";

/** Google hooks, keyed `google-*` and gated on active Google modules. */

export const GOOGLE_STATUS_KEY = ["google-status"] as const;

/** True while any Google module is on, so Google Settings and status checks apply. */
export function useGoogleModulesOn(): boolean {
  const { isActive } = useModules();
  return GOOGLE_MODULES.some((m) => isActive(m));
}

export function useGoogleStatus(enabled = true) {
  const on = useGoogleModulesOn();
  return useQuery({ queryKey: GOOGLE_STATUS_KEY, queryFn: getGoogleStatus, enabled: enabled && on });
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
  const { data: status } = useGoogleStatus(on);
  const qc = useQueryClient();
  const signedIn = status?.state === "connected" || status?.state === "unverified";
  const sync = useQuery({
    queryKey: ["google-calendar-sync"],
    queryFn: async () => {
      const r = await syncGoogleCalendar();
      syncOk("google-calendar");
      void qc.invalidateQueries({ queryKey: ["google-events"] });
      void qc.invalidateQueries({ queryKey: ["google-calendars"] });
      return r;
    },
    enabled: on && signedIn,
    ...liveSync(PLANNER_EVERY_MS),
  });
  useEffect(() => {
    if (sync.error) syncFailed("google-calendar", "Google Calendar sync failed", errorText(sync.error));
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
      const status = await getGoogleStatus();
      // Not signed in, or the grant predates the tasks scope: Settings, Google asks to reconnect.
      if (status.state === "not_configured" || status.reconnect.includes("google-tasks")) return null;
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

/** Signed in, and the grant covers `module`'s scopes: the module may read Google. */
export function useGoogleReady(module: ModuleId): { ready: boolean; needsReconnect: boolean; loaded: boolean } {
  const on = useModules().isActive(module);
  const { data: status } = useGoogleStatus(on);
  const signedIn = status?.state === "connected" || status?.state === "unverified";
  const needsReconnect = !!status?.reconnect.includes(module);
  return { ready: signedIn && !needsReconnect, needsReconnect, loaded: !!status };
}

export function useGoogleChatCatchup() {
  const on = useModules().isActive("google-chat");
  return useQuery({ queryKey: ["google-chat-catchup"], queryFn: getGoogleChatCatchup, enabled: on });
}

/** Background Google Chat sync: on mount and every 5 min while ready, then re-read the cached board. */
export function useGoogleChatSync(enabled: boolean) {
  const qc = useQueryClient();
  const on = useModules().isActive("google-chat");
  const sync = useQuery({
    queryKey: ["google-chat-sync"],
    enabled: enabled && on,
    ...liveSync(CHAT_EVERY_MS),
    queryFn: async () => {
      const r = await syncGoogleChat();
      syncOk("google-chat");
      await qc.invalidateQueries({ queryKey: ["google-chat-catchup"] });
      return r;
    },
  });
  useEffect(() => {
    if (sync.error) syncFailed("google-chat", "Couldn't refresh Google Chat", errorText(sync.error));
  }, [sync.error]);
  return sync;
}

export function useGmailInbox() {
  const on = useModules().isActive("gmail");
  return useQuery({ queryKey: ["gmail-inbox"], queryFn: listGmailInbox, enabled: on });
}

/** Background Gmail sync (incremental after the first): on mount and every 5 min while ready. */
export function useGmailSync(enabled: boolean) {
  const qc = useQueryClient();
  const on = useModules().isActive("gmail");
  const sync = useQuery({
    queryKey: ["gmail-sync"],
    enabled: enabled && on,
    refetchInterval: 5 * 60_000,
    refetchOnWindowFocus: false,
    retry: false,
    queryFn: async () => {
      const r = await syncGmail();
      await qc.invalidateQueries({ queryKey: ["gmail-inbox"] });
      return r;
    },
  });
  useEffect(() => {
    if (sync.error) gooeyToast.error("Couldn't refresh Gmail", { description: errorText(sync.error) });
  }, [sync.error]);
  return sync;
}
