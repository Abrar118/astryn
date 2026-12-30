import type {
  ChatCatchup,
  GithubPr,
  GoogleEvent,
  WhatsappAccount,
  IssueListItem,
  Notification,
  SlackCatchup,
} from "@/lib/commands";
import { addDays } from "@/lib/dates";
import { trackerOf } from "@/lib/tracker";
import { fmtDate } from "@/features/issues/IssueRow";

export type DashboardInput = {
  issues: IssueListItem[];
  prs: GithubPr[];
  notifications: Notification[];
  slack: SlackCatchup | undefined;
  /** The viewer's id in each active tracker; tasks assigned to any of them are "mine". */
  viewerIds: readonly string[];
  today: string;
  /** GitLab merge requests, Google Chat catch-up, today's events and WhatsApp counts. */
  mrs?: GithubPr[];
  chat?: ChatCatchup;
  events?: GoogleEvent[];
  whatsapp?: WhatsappAccount[];
  /** The current instant, for meetings about to start. */
  now?: Date;
  /** Which sources are on (`tracker`: any task tracker, `inbox`: Linear notifications); absent counts as on. */
  active?: {
    tracker?: boolean;
    inbox?: boolean;
    github?: boolean;
    slack?: boolean;
    gitlab?: boolean;
    chat?: boolean;
    calendar?: boolean;
    whatsapp?: boolean;
  };
};

export function noModulesActive(active: NonNullable<DashboardInput["active"]>): boolean {
  return !Object.values(active).some(Boolean);
}

/** Drop the data of every source that is off. */
function gated(input: DashboardInput): DashboardInput {
  const {
    tracker = true,
    inbox = true,
    github = true,
    slack = true,
    gitlab = true,
    chat = true,
    calendar = true,
    whatsapp = true,
  } = input.active ?? {};
  return {
    ...input,
    issues: tracker ? input.issues : [],
    notifications: inbox ? input.notifications : [],
    prs: github ? input.prs : [],
    slack: slack ? input.slack : undefined,
    mrs: gitlab ? input.mrs : undefined,
    chat: chat ? input.chat : undefined,
    events: calendar ? input.events : undefined,
    whatsapp: whatsapp ? input.whatsapp : undefined,
  };
}

export type DashboardMetrics = {
  overdue: number;
  reviews: number;
  inbox: number;
  mentions: number;
};

export type AttentionItem = {
  key: string;
  source: "task" | "github" | "gitlab" | "bitbucket" | "slack" | "inbox" | "chat" | "meeting" | "mail" | "whatsapp";
  target: "issue" | "prs" | "gitlab-mrs" | "bitbucket-prs" | "inbox" | "chat" | "calendar" | "whatsapp";
  entityId: string | null;
  context: string;
  title: string;
  detail: string;
  /** The Jira ticket a pull request belongs to. */
  ticket?: string;
  tone: "danger" | "warning" | "info" | "neutral";
  rank: number;
  sortAt: string;
  reason?: string;
  action?: string;
  assistantKey?: string;
  labelled?: boolean | null;
};

export type WorkloadBucket = {
  key: "started" | "unstarted" | "backlog";
  label: string;
  count: number;
  color: string;
};

export type DueLoadDay = {
  date: string;
  label: string;
  count: number;
};

const WORKLOAD_BUCKETS: Omit<WorkloadBucket, "count">[] = [
  { key: "started", label: "In progress", color: "var(--primary)" },
  { key: "unstarted", label: "Todo", color: "color-mix(in oklab, var(--primary) 45%, transparent)" },
  { key: "backlog", label: "Backlog", color: "var(--muted-foreground)" },
];

const PRIORITY_ORDER = [1, 2, 3, 4, 0];

function isActive(stateType: string): boolean {
  return stateType !== "completed" && stateType !== "canceled";
}

function viewerIssue(issue: IssueListItem, viewerIds: readonly string[]): boolean {
  return issue.assigneeId !== null && viewerIds.includes(issue.assigneeId);
}

function isOverdue(issue: IssueListItem, viewerIds: readonly string[], today: string): boolean {
  return viewerIssue(issue, viewerIds)
    && isActive(issue.stateType)
    && issue.dueDate !== null
    && issue.dueDate < today;
}

function distinctPrCount(prs: GithubPr[], predicate: (pr: GithubPr) => boolean): number {
  return new Set(prs.filter(predicate).map((pr) => pr.id)).size;
}

export function dashboardMetrics(raw: DashboardInput): DashboardMetrics {
  const input = gated(raw);
  return {
    overdue: input.issues.filter((issue) => isOverdue(issue, input.viewerIds, input.today)).length,
    reviews:
      distinctPrCount(input.prs, (pr) => pr.bucket === "needs_review")
      + distinctPrCount(input.mrs ?? [], (pr) => pr.bucket === "needs_review"),
    inbox: input.notifications.filter((notification) => !notification.read).length,
    mentions: (input.slack?.mentions.length ?? 0) + (input.chat?.mentions.length ?? 0),
  };
}

function prAttention(pr: GithubPr, source: "github" | "gitlab"): AttentionItem | null {
  if (pr.bucket === "merged") return null;
  const changesRequested = pr.bucket === "mine" && pr.reviewDecision === "changes_requested";
  // Someone else's conflict is theirs to fix.
  const conflicting = pr.mergeable === "conflicting" && (pr.bucket === "mine" || pr.bucket === "assigned");
  const needsReview = pr.bucket === "needs_review";
  const failed = pr.bucket === "mine" && pr.ciStatus === "failure";
  if (!changesRequested && !conflicting && !needsReview && !failed) return null;

  const critical = changesRequested || conflicting || failed;
  const state = changesRequested
    ? "Changes requested"
    : conflicting
      ? "Merge conflict"
      : failed
        ? "Pipeline failed"
        : "Review requested";
  return {
    key: `${source}:${pr.id}`,
    source,
    target: source === "github" ? "prs" : "gitlab-mrs",
    entityId: pr.id,
    context: `${pr.repo} ${source === "github" ? "#" : "!"}${pr.number}`,
    title: pr.title ?? "Untitled pull request",
    detail: state,
    ticket: pr.jiraIssues[0]?.identifier,
    tone: critical ? "danger" : "info",
    rank: critical ? 1 : 2,
    sortAt: pr.updatedAt ?? "",
  };
}

/** A meeting shows from an hour before it starts until it ends. */
const MEETING_SHOWN_MS = 60 * 60_000;

function meetingItems(events: GoogleEvent[], now: Date): AttentionItem[] {
  const at = now.getTime();
  return events
    .filter((e) => !e.allDay && new Date(e.startAt).getTime() - at <= MEETING_SHOWN_MS && new Date(e.endAt).getTime() > at)
    .map((e) => ({
      key: `meeting:${e.accountId}:${e.calendarId}:${e.id}:${e.startAt}`,
      source: "meeting" as const,
      target: "calendar" as const,
      entityId: e.id,
      context: new Intl.DateTimeFormat("en-US", { timeZone: "Asia/Dhaka", hour: "numeric", minute: "2-digit" }).format(
        new Date(e.startAt),
      ),
      title: e.title,
      detail: new Date(e.startAt).getTime() > at ? "Starting soon" : "Happening now",
      tone: "warning" as const,
      rank: 0.5,
      // Equal ranks sort newest first, so the soonest meeting needs the largest key.
      sortAt: String(Number.MAX_SAFE_INTEGER - new Date(e.startAt).getTime()),
    }));
}

/** One row per Google Chat conversation: a mention outranks a plain direct message. */
function chatItems(chat: ChatCatchup | undefined): AttentionItem[] {
  if (!chat) return [];
  const rows = new Map<string, AttentionItem>();
  const row = (conversationId: string, rest: Pick<AttentionItem, "context" | "title" | "detail" | "sortAt">) =>
    rows.set(conversationId, {
      key: `chat:${conversationId}`,
      source: "chat",
      target: "chat",
      entityId: conversationId,
      tone: "warning",
      rank: 3,
      ...rest,
    });
  for (const c of chat.conversations) {
    if (c.kind === "channel" || c.unreadCount === 0) continue;
    row(c.id, {
      context: c.name ?? "Direct message",
      title: c.latestSnippet ?? "New message",
      detail: "Direct message",
      sortAt: c.latestTs ?? "",
    });
  }
  // Oldest first, so each conversation ends on its newest mention.
  for (const m of [...chat.mentions].sort((a, b) => a.createdAt.localeCompare(b.createdAt))) {
    row(m.conversationId, {
      context: m.userName ?? "Google Chat",
      title: m.text?.trim() || "You were mentioned",
      detail: "Mention",
      sortAt: m.createdAt,
    });
  }
  return [...rows.values()];
}

function compareAttention(a: AttentionItem, b: AttentionItem): number {
  if (a.rank !== b.rank) return a.rank - b.rank;
  const timeOrder = a.rank === 0
    ? a.sortAt.localeCompare(b.sortAt)
    : b.sortAt.localeCompare(a.sortAt);
  return timeOrder || a.key.localeCompare(b.key);
}

export function attentionItems(raw: DashboardInput, limit = Infinity): AttentionItem[] {
  const input = gated(raw);
  const items: AttentionItem[] = input.issues
    .filter((issue) => isOverdue(issue, input.viewerIds, input.today))
    .map((issue) => ({
      key: `task:${issue.id}`,
      source: "task",
      target: "issue",
      entityId: issue.id,
      context: issue.identifier,
      title: issue.title,
      detail: `Overdue since ${fmtDate(issue.dueDate ?? "")}`,
      tone: "danger",
      rank: 0,
      sortAt: issue.dueDate ?? "",
    }));

  const prsByKey = new Map<string, AttentionItem>();
  const tagged = [
    ...input.prs.map((pr) => [pr, "github"] as const),
    ...(input.mrs ?? []).map((pr) => [pr, "gitlab"] as const),
  ];
  for (const [pr, source] of tagged) {
    const candidate = prAttention(pr, source);
    if (!candidate) continue;
    const existing = prsByKey.get(candidate.key);
    if (!existing || compareAttention(candidate, existing) < 0) {
      prsByKey.set(candidate.key, candidate);
    }
  }
  items.push(...prsByKey.values());

  items.push(...meetingItems(input.events ?? [], input.now ?? new Date()));
  items.push(...chatItems(input.chat));
  for (const account of input.whatsapp ?? []) {
    if (account.unread === 0) continue;
    items.push({
      key: `whatsapp:${account.id}`,
      source: "whatsapp",
      target: "whatsapp",
      entityId: account.id,
      context: account.name,
      title: `${account.unread} unread`,
      detail: "WhatsApp",
      tone: "info",
      rank: 3,
      sortAt: "",
    });
  }

  for (const mention of input.slack?.mentions ?? []) {
    items.push({
      key: `slack:${mention.conversationId}:${mention.ts}`,
      source: "slack",
      target: "inbox",
      entityId: mention.conversationId,
      context: mention.userName ?? "Slack",
      title: mention.text?.trim() || "You were mentioned",
      detail: "Mention",
      tone: "warning",
      rank: 3,
      sortAt: mention.createdAt,
    });
  }

  for (const notification of input.notifications) {
    if (notification.read) continue;
    items.push({
      key: `inbox:${notification.id}`,
      source: "inbox",
      target: "inbox",
      entityId: notification.issueId,
      context: notification.issueIdentifier,
      title: notification.issueTitle,
      detail: notification.actorName
        ? `${notification.actorName} · Inbox`
        : "Unread notification",
      tone: "neutral",
      rank: 4,
      sortAt: notification.createdAt,
    });
  }

  return items.sort(compareAttention).slice(0, Math.max(0, limit));
}

export function workloadBuckets(
  issues: IssueListItem[],
  viewerIds: readonly string[],
): WorkloadBucket[] {
  const counts = new Map<WorkloadBucket["key"], number>();
  for (const issue of issues) {
    if (!viewerIssue(issue, viewerIds) || !isActive(issue.stateType)) continue;
    if (issue.stateType === "started" || issue.stateType === "unstarted" || issue.stateType === "backlog") {
      counts.set(issue.stateType, (counts.get(issue.stateType) ?? 0) + 1);
    }
  }
  return WORKLOAD_BUCKETS.map((bucket) => ({
    ...bucket,
    count: counts.get(bucket.key) ?? 0,
  }));
}

function dayLabel(date: string, today: string): string {
  if (date === today) return "Today";
  return new Intl.DateTimeFormat("en-US", {
    timeZone: "UTC",
    weekday: "short",
  }).format(new Date(`${date}T00:00:00Z`));
}

export function dueLoad(
  issues: IssueListItem[],
  viewerIds: readonly string[],
  today: string,
  days = 7,
): DueLoadDay[] {
  const countByDate = new Map<string, number>();
  for (const issue of issues) {
    if (!viewerIssue(issue, viewerIds) || !isActive(issue.stateType) || !issue.dueDate) continue;
    countByDate.set(issue.dueDate, (countByDate.get(issue.dueDate) ?? 0) + 1);
  }
  return Array.from({ length: Math.max(0, days) }, (_, index) => {
    const date = addDays(today, index);
    return {
      date,
      label: dayLabel(date, today),
      count: countByDate.get(date) ?? 0,
    };
  });
}

/**
 * Open tickets assigned to me in the shared trackers (Jira and Linear), backlog
 * left out: in-progress ones first (latest change on top), then the ones to
 * start by due date and priority.
 */
export function myTickets(issues: IssueListItem[], viewerIds: readonly string[]): IssueListItem[] {
  const started = (issue: IssueListItem) => Number(issue.stateType === "started");
  return issues
    .filter((issue) => {
      const tracker = trackerOf(issue.id);
      return (tracker === "jira" || tracker === "linear")
        && viewerIssue(issue, viewerIds)
        && (issue.stateType === "started" || issue.stateType === "unstarted");
    })
    .sort((a, b) => {
      if (started(a) !== started(b)) return started(b) - started(a);
      if (started(a)) return b.updatedAt.localeCompare(a.updatedAt);
      return (a.dueDate ?? "9999").localeCompare(b.dueDate ?? "9999")
        || priorityRank(a.priority) - priorityRank(b.priority)
        || b.updatedAt.localeCompare(a.updatedAt);
    });
}

function priorityRank(priority: number): number {
  const rank = PRIORITY_ORDER.indexOf(priority);
  return rank === -1 ? PRIORITY_ORDER.length : rank;
}

export function weekPreview(
  issues: IssueListItem[],
  viewerIds: readonly string[],
  today: string,
  limit = 5,
): IssueListItem[] {
  const dayOfWeek = new Date(`${today}T00:00:00Z`).getUTCDay();
  const weekStart = addDays(today, -dayOfWeek);
  const weekEnd = addDays(weekStart, 7);
  return issues
    .filter((issue) =>
      viewerIssue(issue, viewerIds)
      && isActive(issue.stateType)
      && issue.dueDate !== null
      && issue.dueDate < weekEnd)
    .sort((a, b) => {
      const dateOrder = (a.dueDate ?? "").localeCompare(b.dueDate ?? "");
      if (dateOrder) return dateOrder;
      const priorityOrder = priorityRank(a.priority) - priorityRank(b.priority);
      return priorityOrder || a.identifier.localeCompare(b.identifier);
    })
    .slice(0, Math.max(0, limit));
}
