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
  type AccountSyncResult,
  type GmailSyncSummary,
  type GoogleAccountStatus,
  type GoogleStatus,
  type IssueFilters,
  type ModuleId,
} from "./commands";
import { CHAT_EVERY_MS, liveSync, MINUTE, PLANNER_EVERY_MS, syncFailed, syncOk } from "./liveSync";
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

/** Accounts assigned to serve `module`. */
export function accountsForService(status: GoogleStatus | undefined, module: ModuleId): GoogleAccountStatus[] {
  return (status?.accounts ?? []).filter((a) => a.services.includes(module));
}

/** True when `account` is signed in, assigned to `module`, and covers its scopes. */
export function accountCanServe(account: GoogleAccountStatus, module: ModuleId): boolean {
  const signedIn = account.state === "connected" || account.state === "unverified";
  return signedIn && account.services.includes(module) && !account.reconnect.includes(module);
}

/** Human-readable summary naming every account that failed a multi-account sync. */
export function formatAccountFailures(accounts: readonly AccountSyncResult[]): string {
  return accounts
    .filter((a) => !a.ok)
    .map((a) => {
      const who = a.email ?? a.accountId;
      const reason = a.message ?? a.error ?? "sync failed";
      return `${who} — ${reason}`;
    })
    .join("; ");
}

/** Ready when at least one assigned account is signed in and covers `module`'s scopes. */
export function useGoogleReady(module: ModuleId): {
  ready: boolean;
  needsReconnect: boolean;
  loaded: boolean;
  accounts: GoogleAccountStatus[];
} {
  const on = useModules().isActive(module);
  const { data: status } = useGoogleStatus(on);
  const accounts = accountsForService(status, module);
  const ready = accounts.some((a) => accountCanServe(a, module));
  const needsReconnect = accounts.some((a) => a.reconnect.includes(module));
  return { ready, needsReconnect, loaded: !!status, accounts };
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
 * minutes once at least one calendar account is ready, then re-read cached
 * events. Per-account failures name the failing account(s); cached events stay.
 */
export function useGoogleCalendarSync() {
  const on = useModules().isActive("google-calendar");
  const { ready } = useGoogleReady("google-calendar");
  const qc = useQueryClient();
  const sync = useQuery({
    queryKey: ["google-calendar-sync"],
    queryFn: async () => {
      const r = await syncGoogleCalendar();
      const failed = r.accounts.filter((a) => !a.ok);
      if (failed.length > 0) {
        syncFailed("google-calendar", "Google Calendar sync failed", formatAccountFailures(failed));
      } else {
        syncOk("google-calendar");
      }
      void qc.invalidateQueries({ queryKey: ["google-events"] });
      void qc.invalidateQueries({ queryKey: ["google-calendars"] });
      return r;
    },
    enabled: on && ready,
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
 * one sync per five minutes once an account serves Google Tasks.
 */
export function useGoogleTasksSync() {
  const on = useModules().isActive("google-tasks");
  const qc = useQueryClient();
  return useQuery({
    queryKey: ["google-tasks-sync"],
    queryFn: async () => {
      const status = await getGoogleStatus();
      const acct = accountsForService(status, "google-tasks").find((a) => accountCanServe(a, "google-tasks"));
      if (!acct) return null;
      try {
        const r = await syncGoogleTasks();
        invalidateGoogleTaskReads(qc);
        return r;
      } catch (err) {
        const who = acct.email ? `${acct.email} — ` : "";
        gooeyToast.error("Google Tasks sync failed", { description: `${who}${errorText(err)}` });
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

export function useGoogleChatCatchup() {
  const on = useModules().isActive("google-chat");
  return useQuery({ queryKey: ["google-chat-catchup"], queryFn: getGoogleChatCatchup, enabled: on });
}

/** Background Google Chat sync: on mount and every 5 min while ready, then re-read the cached board. */
export function useGoogleChatSync(enabled: boolean) {
  const qc = useQueryClient();
  const on = useModules().isActive("google-chat");
  const { accounts } = useGoogleReady("google-chat");
  const email = accounts[0]?.email;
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
    if (sync.error) {
      const prefix = email ? `${email} — ` : "";
      syncFailed("google-chat", "Couldn't refresh Google Chat", `${prefix}${errorText(sync.error)}`);
    }
  }, [sync.error, email]);
  return sync;
}

export function useGmailInbox() {
  const on = useModules().isActive("gmail");
  return useQuery({ queryKey: ["gmail-inbox"], queryFn: listGmailInbox, enabled: on });
}

export const GMAIL_CATCH_UP_MS = 65_000;
export const GMAIL_SYNC_MS = 5 * 60_000;

/** Poll every 65s while any Gmail account is catching up, else every 5 min. */
export function gmailRefetchInterval(data: GmailSyncSummary | undefined): number {
  return (data?.catchingUp.length ?? 0) > 0 ? GMAIL_CATCH_UP_MS : GMAIL_SYNC_MS;
}

/** Background Gmail sync (incremental after the first): on mount, every 65s while catching up, else every 5 min. */
export function useGmailSync(enabled: boolean) {
  const qc = useQueryClient();
  const on = useModules().isActive("gmail");
  const sync = useQuery({
    queryKey: ["gmail-sync"],
    enabled: enabled && on,
    refetchInterval: (query) => gmailRefetchInterval(query.state.data),
    refetchIntervalInBackground: true,
    staleTime: MINUTE,
    refetchOnWindowFocus: true,
    retry: false,
    queryFn: async () => {
      const r = await syncGmail();
      await qc.invalidateQueries({ queryKey: ["gmail-inbox"] });
      const failed = r.accounts.filter((a) => !a.ok && a.error !== "rate_limited");
      if (failed.length > 0) {
        syncFailed("gmail", "Couldn't refresh Gmail", formatAccountFailures(failed));
      } else {
        syncOk("gmail");
      }
      return r;
    },
  });
  useEffect(() => {
    if (!sync.error) return;
    const msg = errorText(sync.error);
    if (/rate.?limit/i.test(msg)) return;
    syncFailed("gmail", "Couldn't refresh Gmail", msg);
  }, [sync.error]);
  return sync;
}
