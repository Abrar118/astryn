import { openUrl } from "@tauri-apps/plugin-opener";
import { gmailOpenLink, googleChatOpenLink, slackDeepLink, teamsOpenLink } from "@/lib/commands";

/** Compact relative timestamp ("now", "5m", "15h", "2d", "3w", "4mo"). */
export function relativeTime(iso: string, nowMs: number = Date.now()): string {
  const t = Date.parse(iso);
  if (Number.isNaN(t)) return "";
  const sec = Math.max(0, Math.floor((nowMs - t) / 1000));
  if (sec < 60) return "now";
  const min = Math.floor(sec / 60);
  if (min < 60) return `${min}m`;
  const hr = Math.floor(min / 60);
  if (hr < 24) return `${hr}h`;
  const day = Math.floor(hr / 24);
  if (day < 7) return `${day}d`;
  const wk = Math.floor(day / 7);
  if (wk < 5) return `${wk}w`;
  return `${Math.floor(day / 30)}mo`;
}

export async function openGmailThread(accountId: string, threadId: string): Promise<void> {
  try {
    await openUrl(await gmailOpenLink(accountId, threadId));
  } catch {
    /* sanitized: nothing to open just no-ops */
  }
}

export async function openGoogleChatMessage(conversationId: string): Promise<void> {
  try {
    await openUrl(await googleChatOpenLink(conversationId));
  } catch {
    /* sanitized: nothing to open just no-ops */
  }
}

export async function openSlackMessage(conversationId: string, ts?: string | null): Promise<void> {
  try {
    const link = await slackDeepLink(conversationId, ts ?? null);
    await openUrl(link.app);
  } catch {
    /* sanitized: a missing identity just no-ops the open */
  }
}

export async function openTeamsMessage(conversationId: string, messageId?: string | null): Promise<void> {
  try {
    await openUrl(await teamsOpenLink(conversationId, messageId ?? null));
  } catch {
    /* sanitized: nothing to open just no-ops */
  }
}
