import { useEffect } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import {
  errorText,
  getGoogleChatCatchup,
  getGoogleStatus,
  listGmailInbox,
  listGoogleCalendars,
  listGoogleEvents,
  syncGmail,
  syncGoogleCalendar,
  syncGoogleChat,
  type ModuleId,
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

/** Signed in, and the grant covers `module`'s scopes: the module may read Google. */
export function useGoogleReady(module: ModuleId): { ready: boolean; needsReconnect: boolean; loaded: boolean } {
  const { data: status } = useGoogleStatus();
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
    refetchInterval: 5 * 60_000,
    refetchOnWindowFocus: false,
    retry: false,
    queryFn: async () => {
      const r = await syncGoogleChat();
      await qc.invalidateQueries({ queryKey: ["google-chat-catchup"] });
      return r;
    },
  });
  useEffect(() => {
    if (sync.error) gooeyToast.error("Couldn't refresh Google Chat", { description: errorText(sync.error) });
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
