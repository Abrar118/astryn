import type { QueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";

/**
 * Shared settings and failure feedback for the background syncs behind the
 * Dashboard and notifications. There is no server to push changes, so "live"
 * means asking each provider again on a short interval while the app runs.
 */

export const MINUTE = 60_000;

/** The syncs behind the Dashboard and notifications. */
const LIVE_KEYS = new Set<unknown>([
  "github-sync",
  "gitlab-sync",
  "jira-sync",
  "google-chat-sync",
  "google-calendar-sync",
  "gmail-sync",
  "slack-sync",
  "teams-sync",
]);

/**
 * Sync what is older than a minute when the window gets focus. TanStack's own
 * focus refetch only sees the window being hidden and shown again, not switching
 * back from another app that was beside it.
 */
export function syncOnFocus(qc: QueryClient): () => void {
  const onFocus = () =>
    void qc.refetchQueries(
      { type: "active", predicate: (q) => LIVE_KEYS.has(q.queryKey[0]) && q.isStale() },
      { cancelRefetch: false },
    );
  window.addEventListener("focus", onFocus);
  return () => window.removeEventListener("focus", onFocus);
}

/** Options for a sync query that runs every `everyMs`, also while the window is in the background. */
export function liveSync(everyMs: number) {
  return {
    refetchInterval: everyMs,
    refetchIntervalInBackground: true,
    // Opening a page right after a sync reads the cache instead of syncing again.
    staleTime: MINUTE,
    refetchOnWindowFocus: true,
    retry: false,
  } as const;
}

export const CHAT_EVERY_MS = MINUTE;
export const CODE_EVERY_MS = 2 * MINUTE;
export const PLANNER_EVERY_MS = 5 * MINUTE;

/** The same failure is shown again only after this long. */
const REPEAT_AFTER_MS = 30 * MINUTE;
const shown = new Map<string, { text: string; at: number }>();

/** Syncs repeat every minute or two: toast a failure once, not on every run. */
export function syncFailed(source: string, title: string, description: string) {
  const last = shown.get(source);
  if (last && last.text === description && Date.now() - last.at < REPEAT_AFTER_MS) return;
  shown.set(source, { text: description, at: Date.now() });
  gooeyToast.error(title, { description });
}

export function syncOk(source: string) {
  shown.delete(source);
}
