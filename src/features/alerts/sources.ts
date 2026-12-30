import type { ChatCatchup, GithubPr, GoogleEvent, IssueListItem, WhatsappAccount } from "@/lib/commands";
import { trackerOf } from "@/lib/tracker";
import type { Alert } from "./alerts";

/** A meeting is announced this long before it starts. */
export const MEETING_LEAD_MS = 10 * 60_000;

export function prAlerts(prs: GithubPr[], kind: "PR" | "MR"): Alert[] {
  const out: Alert[] = [];
  for (const pr of prs) {
    const body = `${pr.title ?? "Untitled"} (${pr.repo})`;
    if (pr.bucket === "needs_review") {
      out.push({ key: `review:${pr.id}`, title: `${kind} to review`, body });
    }
    if (pr.bucket === "mine" && pr.reviewDecision === "changes_requested") {
      out.push({ key: `changes:${pr.id}`, title: `Changes requested on your ${kind}`, body });
    }
    if (pr.bucket === "mine" && pr.ciStatus === "failure") {
      out.push({ key: `ci:${pr.id}`, title: `Pipeline failed on your ${kind}`, body });
    }
  }
  return out;
}

export function chatAlerts(chat: ChatCatchup): Alert[] {
  const mentions: Alert[] = chat.mentions.map((m) => ({
    key: `mention:${m.conversationId}:${m.ts}`,
    group: m.conversationId,
    title: `${m.userName ?? "Someone"} mentioned you`,
    body: m.text?.trim() || "Open Google Chat to read it",
  }));
  const direct: Alert[] = chat.conversations
    .filter((c) => c.kind !== "channel" && c.unreadCount > 0)
    .map((c) => ({
      key: `dm:${c.id}:${c.latestTs}`,
      group: c.id,
      title: c.name ?? "Direct message",
      body: c.latestSnippet ?? "New message",
    }));
  // A mention inside a direct chat is the more useful of the two, so it goes last.
  return [...direct, ...mentions];
}

/** Open tickets assigned to me in the shared trackers (not my own local or Google tasks). */
export function ticketAlerts(issues: IssueListItem[], viewerIds: readonly string[]): Alert[] {
  return issues
    .filter((i) => {
      const tracker = trackerOf(i.id);
      return (
        (tracker === "jira" || tracker === "linear")
        && i.assigneeId !== null
        && viewerIds.includes(i.assigneeId)
        && i.stateType !== "completed"
        && i.stateType !== "canceled"
      );
    })
    .map((i) => ({ key: `ticket:${i.id}`, title: `Assigned to you: ${i.identifier}`, body: i.title }));
}

/** Timed events starting within the lead time from `now`. */
export function upcomingMeetings(events: GoogleEvent[], now: Date): GoogleEvent[] {
  return events.filter((e) => {
    if (e.allDay) return false;
    const wait = new Date(e.startAt).getTime() - now.getTime();
    return wait >= 0 && wait <= MEETING_LEAD_MS;
  });
}

export function meetingAlerts(events: GoogleEvent[], now: Date): Alert[] {
  return upcomingMeetings(events, now).map((e) => ({
    key: `meeting:${e.accountId}:${e.calendarId}:${e.id}:${e.startAt}`,
    title: "Meeting soon",
    body: e.title,
  }));
}

/** One key per unread chat, so only a rising count is news. */
export function whatsappAlerts(accounts: WhatsappAccount[]): Alert[] {
  return accounts.flatMap((a) =>
    Array.from({ length: Math.min(a.unread, 99) }, (_, i) => ({
      key: `${a.id}:${i + 1}`,
      group: a.id,
      title: `WhatsApp: ${a.name}`,
      body: `${a.unread} unread`,
    })),
  );
}
