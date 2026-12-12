import { useEffect } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import {
  errorText,
  getGoogleStatus,
  listGoogleCalendars,
  listGoogleEvents,
  syncGoogleCalendar,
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
