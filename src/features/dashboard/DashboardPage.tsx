import { statusHue } from "@/lib/statusHue";
import { useEffect, useId, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useSearchParams } from "react-router-dom";
import { ChevronRight, X } from "lucide-react";
import { dueLabel } from "@/features/issues/IssueRow";
import { relativeTime } from "@/features/inbox/notifications";
import {
  useDocsSources,
  useDocsStatus,
  useConnectionStatus,
  useGithubPrs,
  useGithubStatus,
  useNotifications,
  useSlackCatchup,
  useSlackStatus,
} from "@/lib/queries";
import { labelAttention, openWhatsappAccount, errorText, type IssueListItem } from "@/lib/commands";
import { ASSISTANT_KEYS, useAssistantStatus, useAttention, useBrief } from "@/lib/assistantQueries";
import { useAssistantPanel } from "@/lib/assistantPanel";
import { Button } from "@/components/ui/button";
import { useGitlabMrs, useGitlabStatus } from "@/lib/gitlabQueries";
import { useGoogleChatCatchup, useGoogleEvents, useGoogleReady } from "@/lib/googleQueries";
import { useWhatsappAccounts } from "@/lib/whatsappQueries";
import { gooeyToast } from "goey-toast";
import { useTasks, useViewer } from "@/lib/taskQueries";
import { StatusIcon } from "@/features/drawer/issueGlyphs";
import { linkedPrs, type LinkedPr } from "@/features/prs/linkedPrs";
import { PIPELINE, prHealth } from "@/features/prs/prBadges";
import { requestPr } from "@/features/prs/requestedPr";
import { useWorkspace, type ViewKind } from "@/lib/tabs";
import { requestSettingsSection } from "@/features/settings/settingsSection";
import { screenOnFor, trackerModulesActive, viewActive, useModules } from "@/lib/modules";
import { cn } from "@/lib/utils";
import { setInboxSource } from "@/features/inbox/inboxSource";
import { IndicatorLamp, type Lamp } from "@/components/IndicatorLamp";
import { addDays, dhakaToday } from "@/lib/dates";
import { formatDhakaTime, fromAssistant } from "./assistantItems";
import { BriefPanel } from "./BriefPanel";
import {
  attentionItems,
  dashboardMetrics,
  dueLoad,
  myTickets,
  noModulesActive,
  weekPreview,
  workloadBuckets,
  type AttentionItem,
  type DueLoadDay,
  type WorkloadBucket,
} from "./dashboard";
import { isDismissed, isNew, itemVersion, useNeedsMemory } from "./needsMemory";

function SectionTitle({
  id,
  children,
  aside,
  size = "md",
}: {
  id: string;
  children: ReactNode;
  aside?: ReactNode;
  size?: "md" | "lg";
}) {
  return (
    <header className="flex min-w-0 items-baseline justify-between gap-3">
      <h2
        id={id}
        className={cn("font-semibold tracking-tight text-foreground", size === "lg" ? "text-[15px]" : "text-[13px]")}
      >
        {children}
      </h2>
      {aside}
    </header>
  );
}

// ── Source lamps: the panel's status row, one lamp per active source ─────────

type SourceLamp = {
  key: string;
  name: string;
  status: string;
  detail: string;
  tone: Lamp;
  onOpen: () => void;
};

function SourceLamps({ sources }: { sources: SourceLamp[] }) {
  if (sources.length === 0) return null;
  return (
    <ul aria-label="Sources" className="flex flex-wrap items-center gap-x-1 gap-y-1">
      {sources.map((s) => (
        <li key={s.key}>
          <button
            type="button"
            onClick={s.onOpen}
            aria-label={`${s.name}: ${s.status}`}
            title={`${s.status} · ${s.detail}`}
            className="dash-control flex items-center gap-1.5 rounded-md px-2 py-1 text-[12px] text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
          >
            <IndicatorLamp tone={s.tone} />
            <span className="lowercase">{s.name}</span>
            {s.tone !== "success" && <span className="text-foreground lowercase">· {s.status}</span>}
          </button>
        </li>
      ))}
    </ul>
  );
}

// ── Dial scale: the week read like a tuning dial, one needle at now ──────────

function DayTicks() {
  // One major tick at the day boundary and three minor ticks inside the day.
  return (
    <svg aria-hidden viewBox="0 0 100 12" preserveAspectRatio="none" className="dash-ticks h-3 w-full">
      <line x1="0.5" y1="0" x2="0.5" y2="12" vectorEffect="non-scaling-stroke" className="dash-tick-major" />
      {[25, 50, 75].map((x) => (
        <line key={x} x1={x} y1="6" x2={x} y2="12" vectorEffect="non-scaling-stroke" className="dash-tick-minor" />
      ))}
    </svg>
  );
}

function DialScale({
  days,
  overdue,
  available,
  onOpen,
}: {
  days: DueLoadDay[];
  overdue: number | null;
  available: boolean;
  onOpen: () => void;
}) {
  const total = days.reduce((sum, day) => sum + day.count, 0);
  const longDay = (date: string) => new Intl.DateTimeFormat("en-US", {
    timeZone: "UTC", weekday: "long", month: "long", day: "numeric",
  }).format(new Date(`${date}T00:00:00Z`));
  const shortDay = (date: string) => new Intl.DateTimeFormat("en-US", {
    timeZone: "UTC", weekday: "short",
  }).format(new Date(`${date}T00:00:00Z`)).toLowerCase();

  return (
    <div className="dash-zone px-4 pt-4 pb-3">
      <div className="dash-dial">
        <button
          type="button"
          onClick={onOpen}
          aria-label={overdue === null ? "Overdue: not cached. Open the agenda" : `Overdue: ${overdue}. Open the agenda`}
          className="dash-control dash-dial-past"
        >
          <span className={cn("dash-numeral text-[32px]", overdue ? "text-foreground" : "text-muted-foreground")}>
            {overdue ?? "—"}
          </span>
          <span className="flex h-2 items-center gap-0.5">
            {Array.from({ length: Math.min(overdue ?? 0, 4) }, (_, i) => (
              <IndicatorLamp key={i} tone="danger" className="size-1.5" />
            ))}
          </span>
          <span className="text-[12px] text-muted-foreground">overdue</span>
        </button>
        <div role="group" aria-label="Due in the next 7 days" className="grid min-w-0 grid-cols-7 gap-1">
          {days.map((day, index) => (
            <button
              key={day.date}
              type="button"
              onClick={onOpen}
              aria-label={`${index === 0 ? "Today, " : ""}${longDay(day.date)}: ${available ? day.count : "not cached"} due`}
              className={cn(
                "dash-control flex min-w-0 flex-col items-start gap-1 rounded-lg px-2 py-1.5 text-left transition-colors",
                index === 0 ? "bg-muted hover:bg-accent" : "hover:bg-foreground/5",
              )}
            >
              <span className="dash-numeral h-6 text-[22px] text-foreground">
                {available && day.count > 0 ? day.count : ""}
              </span>
              <span className="flex h-2 items-center gap-0.5">
                {available && Array.from({ length: Math.min(day.count, 4) }, (_, i) => (
                  <IndicatorLamp key={i} tone="neutral" className="size-1.5" />
                ))}
              </span>
              <DayTicks />
              <span className={cn(
                "text-[12px] tabular-nums",
                index === 0 ? "font-semibold text-primary-text" : "text-muted-foreground",
              )}>
                <span className="dash-day-name">{index === 0 ? "today" : shortDay(day.date)}</span>{" "}
                <span className="dash-day-date">{Number(day.date.slice(8))}</span>
              </span>
            </button>
          ))}
        </div>
      </div>
      <p className="mt-2 text-right text-[12px] tabular-nums text-muted-foreground">
        {available ? `${total} due in the next 7 days` : "Task cache unavailable"}
      </p>
    </div>
  );
}

// ── Readouts: live counts for the sources that are on ────────────────────────

type Readout = {
  key: string;
  label: string;
  value: number | null;
  /** The source is on but not connected: offer setup instead of a number. */
  setup?: boolean;
  alarm?: boolean;
  actionLabel: string;
  onOpen: () => void;
};

function Readouts({ readouts }: { readouts: Readout[] }) {
  if (readouts.length === 0) return null;
  return (
    <ul aria-label="Counts" className="dash-zone dash-readouts">
      {readouts.map((r) => (
        <li key={r.key} className="min-w-0">
          <button
            type="button"
            onClick={r.onOpen}
            aria-label={r.setup
              ? `${r.label}: not connected. ${r.actionLabel}`
              : `${r.label}: ${r.value ?? "not cached"}. ${r.actionLabel}`}
            className="dash-control dash-readout"
          >
            {r.setup ? (
              <span className="text-[14px] font-medium text-foreground underline decoration-muted-foreground underline-offset-4">set up</span>
            ) : (
              <span className={cn(
                "dash-numeral text-[28px]",
                r.value ? "text-foreground" : "text-muted-foreground",
              )}>
                {r.value ?? "—"}
              </span>
            )}
            <span className="flex items-center gap-1.5 text-[12px] lowercase text-muted-foreground">
              <IndicatorLamp tone={r.setup ? "off" : r.alarm && r.value ? "danger" : r.value ? "neutral" : "off"} />
              {r.label}
            </span>
          </button>
        </li>
      ))}
    </ul>
  );
}

// ── Attention queue: the ranked list the whole face is built around ──────────

const SOURCE_LABEL: Record<AttentionItem["source"], string> = {
  task: "task",
  github: "github",
  gitlab: "gitlab",
  bitbucket: "bitbucket",
  slack: "slack",
  inbox: "inbox",
  chat: "chat",
  meeting: "meeting",
  mail: "mail",
  whatsapp: "whatsapp",
};

const TONE_LAMP: Record<AttentionItem["tone"], Lamp> = {
  danger: "danger",
  warning: "warning",
  info: "info",
  neutral: "neutral",
};

function QueueMessage({ tone, title, body }: { tone: Lamp; title: string; body: string }) {
  return (
    <div className="flex items-start gap-3 px-4 py-6">
      <IndicatorLamp tone={tone} className="mt-1.5" />
      <div>
        <p className="text-[13px] font-medium text-foreground">{title}</p>
        <p className="mt-0.5 text-[12px] text-muted-foreground">{body}</p>
      </div>
    </div>
  );
}

/** Rows shown before "Show all". */
const QUEUE_ROWS = 8;

function AttentionRow({
  item,
  active,
  rowRef,
  onFocus,
  onOpen,
  onDismiss,
  onLabel,
}: {
  item: AttentionItem;
  active: boolean;
  rowRef: (el: HTMLButtonElement | null) => void;
  onFocus: () => void;
  onOpen: () => void;
  onDismiss?: () => void;
  onLabel?: (itemKey: string, urgent: boolean) => void;
}) {
  return (
    <li className="group relative" data-labels={item.assistantKey && onLabel ? "" : undefined}>
      <button
        ref={rowRef}
        type="button"
        tabIndex={active ? 0 : -1}
        onFocus={onFocus}
        onClick={onOpen}
        aria-label={item.source === "task" ? `Open ${item.context}` : `Open ${item.source} ${item.context}`}
        aria-keyshortcuts={[onDismiss && "x", item.assistantKey && "u n"].filter(Boolean).join(" ") || undefined}
        className="dash-control dash-queue-row"
      >
        <IndicatorLamp tone={TONE_LAMP[item.tone]} />
        <span className="dash-queue-source text-[12px] text-muted-foreground">{SOURCE_LABEL[item.source]}</span>
        <span className="truncate font-mono text-[12px] text-muted-foreground">{item.context}</span>
        {item.reason ? (
          <span className="min-w-0">
            <span className="block truncate text-[14px] font-medium text-foreground">{item.title}</span>
            <span className="block truncate text-[12px] text-muted-foreground">
              {item.reason}{item.action ? ` · ${item.action}` : ""}
            </span>
          </span>
        ) : (
          <span className="truncate text-[14px] font-medium text-foreground">{item.title}</span>
        )}
        <span className={cn(
          "dash-queue-detail inline-flex items-center justify-end gap-1.5 text-right text-[12px]",
          item.tone === "danger" ? "text-foreground" : "text-muted-foreground",
        )}>
          {item.ticket && <span className="mr-0.5 font-mono text-muted-foreground">{item.ticket}</span>}
          {item.tone === "danger" && (
            <span aria-hidden className="size-1.5 shrink-0 rounded-full bg-destructive" />
          )}
          {item.detail}
        </span>
      </button>
      {(onDismiss || (item.assistantKey && onLabel)) && (
        <div className="glass pointer-events-none absolute top-1/2 right-2.5 flex -translate-y-1/2 items-center gap-0.5 rounded-full p-[3px] opacity-0 transition-opacity group-focus-within:pointer-events-auto group-focus-within:opacity-100 group-hover:pointer-events-auto group-hover:opacity-100">
          {item.assistantKey && onLabel && (
            <>
              <button
                type="button"
                tabIndex={-1}
                aria-pressed={item.labelled === true}
                onClick={(event) => {
                  event.stopPropagation();
                  onLabel(item.assistantKey!, true);
                }}
                className={cn(
                  "dash-control rounded-full px-2.5 py-1 text-[12px] leading-none font-medium transition-colors",
                  item.labelled === true
                    ? "bg-primary text-primary-foreground"
                    : "text-foreground hover:bg-foreground/10",
                )}
              >
                Urgent
              </button>
              <button
                type="button"
                tabIndex={-1}
                aria-pressed={item.labelled === false}
                onClick={(event) => {
                  event.stopPropagation();
                  onLabel(item.assistantKey!, false);
                }}
                className={cn(
                  "dash-control rounded-full px-2.5 py-1 text-[12px] leading-none font-medium transition-colors",
                  item.labelled === false
                    ? "bg-primary text-primary-foreground"
                    : "text-foreground hover:bg-foreground/10",
                )}
              >
                Not urgent
              </button>
            </>
          )}
          {/* Pointer only: the keyboard dismisses the focused row with x. */}
          {onDismiss && (
            <button
              type="button"
              tabIndex={-1}
              aria-label={`Dismiss ${item.context}`}
              title="Dismiss until it changes (x)"
              onClick={onDismiss}
              className="dash-control flex size-7 items-center justify-center rounded-full text-foreground transition-colors hover:bg-foreground/10"
            >
              <X className="size-3.5" />
            </button>
          )}
        </div>
      )}
    </li>
  );
}

function AttentionQueue({
  items: all,
  ignored = [],
  onOpen,
  onLabel,
  orderLabel,
  assistantError,
  loading,
  partial,
}: {
  items: AttentionItem[];
  ignored?: AttentionItem[];
  onOpen: (item: AttentionItem) => void;
  onLabel?: (itemKey: string, urgent: boolean) => void;
  orderLabel?: string | null;
  assistantError?: boolean;
  loading: boolean;
  partial: boolean;
}) {
  const headingId = useId();
  const hintId = useId();
  const [cursor, setCursor] = useState(0);
  const [ignoredCursor, setIgnoredCursor] = useState(0);
  const [showAll, setShowAll] = useState(false);
  const [showDismissed, setShowDismissed] = useState(false);
  const [showIgnored, setShowIgnored] = useState(false);
  const rowRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const ignoredRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const versioned = all.map((item) => ({ item, key: item.key, version: itemVersion(item) }));
  const needs = useNeedsMemory(versioned);

  const dismissed = versioned.filter((v) => isDismissed(needs.memory, v));
  const waiting = versioned.filter((v) => !isDismissed(needs.memory, v));
  const fresh = waiting.filter((v) => isNew(needs.memory, v));
  const ordered = [...fresh, ...waiting.filter((v) => !isNew(needs.memory, v))];
  const rows = showAll ? ordered : ordered.slice(0, QUEUE_ROWS);
  const active = Math.min(cursor, Math.max(0, rows.length - 1));
  const activeIgnored = Math.min(ignoredCursor, Math.max(0, ignored.length - 1));
  const hasAssistantRows = rows.some((row) => Boolean(row.item.assistantKey));

  const move = (next: number) => {
    const target = Math.max(0, Math.min(rows.length - 1, next));
    setCursor(target);
    rowRefs.current[target]?.focus();
  };

  // Dismissing the focused row would drop focus to the page; the next row takes its place.
  const [refocus, setRefocus] = useState(false);
  useEffect(() => {
    if (!refocus) return;
    setRefocus(false);
    rowRefs.current[active]?.focus();
  }, [refocus, active]);

  const onKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    const focused = rows[rowRefs.current.indexOf(event.target as HTMLButtonElement)];
    if (event.key === "x" && focused) {
      event.preventDefault();
      needs.dismiss(focused);
      setRefocus(true);
      return;
    }
    if ((event.key === "u" || event.key === "n") && focused?.item.assistantKey && onLabel) {
      event.preventDefault();
      onLabel(focused.item.assistantKey, event.key === "u");
      return;
    }
    const keys: Record<string, number> = {
      j: active + 1, ArrowDown: active + 1, k: active - 1, ArrowUp: active - 1, Home: 0, End: rows.length - 1,
    };
    if (!(event.key in keys)) return;
    event.preventDefault();
    move(keys[event.key]);
  };

  const onIgnoredKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    const focused = ignored[ignoredRefs.current.indexOf(event.target as HTMLButtonElement)];
    if ((event.key === "u" || event.key === "n") && focused?.assistantKey && onLabel) {
      event.preventDefault();
      onLabel(focused.assistantKey, event.key === "u");
      return;
    }
    const keys: Record<string, number> = {
      j: activeIgnored + 1,
      ArrowDown: activeIgnored + 1,
      k: activeIgnored - 1,
      ArrowUp: activeIgnored - 1,
      Home: 0,
      End: ignored.length - 1,
    };
    if (!(event.key in keys)) return;
    event.preventDefault();
    const target = Math.max(0, Math.min(ignored.length - 1, keys[event.key]));
    setIgnoredCursor(target);
    ignoredRefs.current[target]?.focus();
  };

  const list = (label: string, from: number, to: number) => (
    <ul aria-label={label} aria-describedby={hintId} className="dash-queue">
      {rows.slice(from, to).map((row, offset) => {
        const index = from + offset;
        return (
          <AttentionRow
            key={row.key}
            item={row.item}
            active={index === active}
            rowRef={(el) => { rowRefs.current[index] = el; }}
            onFocus={() => setCursor(index)}
            onOpen={() => onOpen(row.item)}
            onDismiss={() => needs.dismiss(row)}
            onLabel={onLabel}
          />
        );
      })}
    </ul>
  );
  const freshRows = Math.min(fresh.length, rows.length);

  return (
    <section aria-labelledby={headingId} className="dash-panel p-1">
      <div className="px-4 pt-3 pb-2">
        <SectionTitle
          size="lg"
          id={headingId}
          aside={rows.length > 0 ? (
            <span id={hintId} className="text-[12px] text-muted-foreground">
              {hasAssistantRows
                ? "j / k to move · enter to open · x to dismiss · u / n to label"
                : "j / k to move · enter to open · x to dismiss"}
            </span>
          ) : undefined}
        >
          Needs you{waiting.length > 0 && (
            <span className="ml-2 font-normal tabular-nums text-muted-foreground">{waiting.length}</span>
          )}
          {orderLabel && (
            <span className="ml-2 text-[12px] font-normal text-muted-foreground">{orderLabel}</span>
          )}
        </SectionTitle>
        {assistantError && (
          <p className="mt-1 text-[12px] text-muted-foreground">
            The assistant&apos;s order isn&apos;t available. Showing the usual order.
          </p>
        )}
      </div>
      {rows.length === 0 ? (
        loading ? (
          <QueueMessage tone="off" title="Reading cached attention…" body="Available provider data will appear as it loads." />
        ) : partial ? (
          <QueueMessage
            tone="warning"
            title="Some caches are unavailable"
            body="The sources that loaded have nothing urgent. The lamps above show which source failed."
          />
        ) : (
          <QueueMessage
            tone="success"
            title="Nothing urgent right now"
            body={dismissed.length > 0
              ? "Everything here is dismissed. An item comes back when it changes."
              : "No overdue work, review requests, mentions or unread notifications."}
          />
        )
      ) : (
        <div onKeyDown={onKeyDown} className="pb-1">
          {freshRows > 0 && (
            <>
              <h3 className="dash-queue-group">New since you last looked</h3>
              {list("New since you last looked", 0, freshRows)}
              {freshRows < rows.length && <h3 className="dash-queue-group mt-2">Earlier</h3>}
            </>
          )}
          {freshRows < rows.length && list("Needs you", freshRows, rows.length)}
        </div>
      )}
      {(ordered.length > QUEUE_ROWS || dismissed.length > 0 || ignored.length > 0) && (
        <div className="mt-1 flex items-center gap-4 px-4 py-2 text-[12px]">
          {ordered.length > QUEUE_ROWS && (
            <button type="button" aria-expanded={showAll} onClick={() => setShowAll((v) => !v)} className={QUEUE_LINK}>
              {showAll ? "Show fewer" : `Show all ${ordered.length}`}
            </button>
          )}
          {ignored.length > 0 && (
            <button type="button" aria-expanded={showIgnored} onClick={() => setShowIgnored((v) => !v)} className={QUEUE_LINK}>
              {ignored.length} the assistant would skip
            </button>
          )}
          {dismissed.length > 0 && (
            <button type="button" aria-expanded={showDismissed} onClick={() => setShowDismissed((v) => !v)} className={cn(QUEUE_LINK, "ml-auto")}>
              {dismissed.length} dismissed
            </button>
          )}
        </div>
      )}
      {showIgnored && ignored.length > 0 && (
        <div onKeyDown={onIgnoredKeyDown} className="mt-1 pb-1">
          <ul aria-label="Skipped by the assistant" className="dash-queue">
            {ignored.map((item, index) => (
              <AttentionRow
                key={item.key}
                item={item}
                active={index === activeIgnored}
                rowRef={(el) => { ignoredRefs.current[index] = el; }}
                onFocus={() => setIgnoredCursor(index)}
                onOpen={() => onOpen(item)}
                onLabel={onLabel}
              />
            ))}
          </ul>
        </div>
      )}
      {showDismissed && dismissed.length > 0 && (
        <ul aria-label="Dismissed" className="dash-queue mt-1 pb-2">
          {dismissed.map(({ key, item }) => (
            <li key={key} className="flex items-center gap-3 rounded-lg px-4 py-2 text-[13px] text-muted-foreground hover:bg-foreground/5">
              <span className="min-w-0 flex-1 truncate">{item.title}</span>
              <span className="shrink-0 text-[12px]">{item.detail}</span>
              <button type="button" aria-label={`Restore ${item.context}`} onClick={() => needs.restore(key)} className={QUEUE_LINK}>
                Restore
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

const QUEUE_LINK = "dash-control rounded-md px-1.5 py-0.5 text-[12px] font-medium text-foreground underline-offset-4 hover:underline";

// ── This week: the agenda below the fold ─────────────────────────────────────

const PLAN_WEEK_PROMPT =
  "Show my week and suggest a plan: what is overdue, which days are too full, and what I should move.";

function WeekAgenda({
  issues,
  workload,
  today,
  onOpenIssue,
  onOpenWeek,
  onPlanWeek,
  available,
}: {
  issues: ReturnType<typeof weekPreview>;
  workload: WorkloadBucket[];
  today: string;
  onOpenIssue: (id: string) => void;
  onOpenWeek: () => void;
  onPlanWeek?: () => void;
  available: boolean;
}) {
  const headingId = useId();
  const plate = workload.map((b) => `${b.count} ${b.label.toLowerCase()}`).join(" · ");
  return (
    <section aria-labelledby={headingId} className="dash-panel p-1">
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1 px-4 pt-3 pb-2">
        <SectionTitle id={headingId}>This week</SectionTitle>
        <div className="flex flex-wrap items-center gap-3">
          {available && <span className="text-[12px] tabular-nums text-muted-foreground">{plate}</span>}
          {onPlanWeek && (
            <Button type="button" variant="outline" size="xs" onClick={onPlanWeek}>
              Plan my week
            </Button>
          )}
          <button
            type="button"
            onClick={onOpenWeek}
            className="dash-control flex items-center gap-0.5 rounded-md px-1.5 py-0.5 text-[12px] font-medium text-foreground underline-offset-4 hover:underline"
          >
            Open calendar
            <ChevronRight className="size-3.5 text-muted-foreground" />
          </button>
        </div>
      </div>
      {!available ? (
        <QueueMessage tone="warning" title="Task cache unavailable" body="Your assigned tasks could not be read from the local cache." />
      ) : issues.length === 0 ? (
        <QueueMessage tone="success" title="Nothing else due this week" body="No assigned task is due between today and Saturday." />
      ) : (
        <ul className="dash-week-row-list pb-1">
          {issues.map((issue) => (
            <li key={issue.id}>
              <button
                type="button"
                aria-label={`Open ${issue.identifier} from this week`}
                onClick={() => onOpenIssue(issue.id)}
                className="dash-control dash-week-row"
              >
                <span aria-hidden className="size-2 rounded-full" style={{ backgroundColor: statusHue(issue.stateColor) }} />
                <span className="font-mono text-[12px] text-muted-foreground">{issue.identifier}</span>
                <span className="truncate text-[13px] text-foreground">{issue.title}</span>
                {issue.dueDate && (
                  <span className={cn(
                    "text-right text-[12px] tabular-nums",
                    issue.dueDate < today ? "text-destructive" : "text-muted-foreground",
                  )}>
                    {dueLabel(issue.dueDate, today)}
                  </span>
                )}
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

// ── My tickets: what I am on, with its merge request ─────────────────────────

const TICKET_ROWS = 8;

function MyTickets({
  tickets,
  prs,
  today,
  onOpen,
  onOpenAll,
}: {
  tickets: IssueListItem[];
  prs: Parameters<typeof linkedPrs>[1];
  today: string;
  onOpen: (id: string) => void;
  onOpenAll: () => void;
}) {
  const headingId = useId();
  // A ticket is new once, when it is first assigned; later changes are not news.
  const versioned = tickets.map((ticket) => ({ ticket, key: `ticket:${ticket.id}`, version: "assigned" }));
  const { memory } = useNeedsMemory(versioned);
  const fresh = versioned.filter((v) => isNew(memory, v));
  const rows = [...fresh, ...versioned.filter((v) => !isNew(memory, v))].slice(0, TICKET_ROWS);
  return (
    <section aria-labelledby={headingId} className="dash-panel p-1">
      <div className="flex items-baseline justify-between gap-3 px-4 pt-3 pb-2">
        <SectionTitle id={headingId}>
          My tickets
          {tickets.length > 0 && <span className="ml-2 font-normal tabular-nums text-muted-foreground">{tickets.length}</span>}
        </SectionTitle>
        <button type="button" onClick={onOpenAll} className="dash-control flex items-center gap-0.5 rounded-md px-1.5 py-0.5 text-[12px] font-medium text-foreground underline-offset-4 hover:underline">
          All tickets
          <ChevronRight className="size-3.5 text-muted-foreground" />
        </button>
      </div>
      {rows.length === 0 ? (
        <QueueMessage tone="success" title="No open tickets" body="Nothing assigned to you is in progress or waiting to start." />
      ) : (
        <ul aria-label="My tickets" className="dash-week-row-list pb-1">
          {rows.map(({ ticket, key }) => {
            const [link] = linkedPrs(ticket.id, prs);
            return (
              <li key={key}>
                <button type="button" onClick={() => onOpen(ticket.id)} className="dash-control dash-ticket-row">
                  <StatusIcon type={ticket.stateType} color={ticket.stateColor} />
                  <span className="truncate font-mono text-[12px] text-muted-foreground">{ticket.identifier}</span>
                  <span className="flex min-w-0 items-center gap-2">
                    <span className="truncate text-[13px] text-foreground">{ticket.title}</span>
                    {fresh.some((v) => v.key === key) && (
                      <span className="shrink-0 rounded-md bg-muted px-1.5 py-px text-[11px] font-medium text-foreground">new</span>
                    )}
                  </span>
                  <span className="flex items-center gap-3 text-[12px] text-muted-foreground">
                    {link && <TicketCode {...link} />}
                    {ticket.dueDate && (
                      <span className={cn("tabular-nums", ticket.dueDate < today && "text-destructive")}>{dueLabel(ticket.dueDate, today)}</span>
                    )}
                    <span className="dash-ticket-state truncate">{ticket.stateName}</span>
                  </span>
                </button>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}

/** A ticket's merge request in a few words: its number and pipeline, or how it stands. */
function TicketCode({ host, pr }: LinkedPr) {
  const health = prHealth(pr);
  const pipeline = pr.bucket !== "merged" && pr.ciStatus && pr.ciStatus !== "none" ? PIPELINE[pr.ciStatus] : null;
  return (
    <span className="dash-ticket-code flex items-center gap-1.5">
      <IndicatorLamp tone={pipeline?.tone ?? health.tone} className={pipeline ? undefined : health.className} />
      <span className="font-mono">{host === "gitlab" ? "!" : "#"}{pr.number}</span>
      <span>{pipeline?.label ?? health.label}</span>
    </span>
  );
}

// ── Sources: provider health below the fold ──────────────────────────────────

function SourcesPanel({ sources }: { sources: SourceLamp[] }) {
  const headingId = useId();
  if (sources.length === 0) return null;
  return (
    <section aria-labelledby={headingId} className="dash-panel p-1">
      <div className="px-4 pt-3 pb-2">
        <SectionTitle id={headingId}>Sources</SectionTitle>
      </div>
      <ul className="dash-week-row-list pb-1">
        {sources.map((s) => (
          <li key={s.key}>
            <button
              type="button"
              onClick={s.onOpen}
              aria-label={`${s.name} ${s.status}: ${s.detail}`}
              className="dash-control dash-source-row"
            >
              <IndicatorLamp tone={s.tone} />
              <span className="text-[13px] font-medium text-foreground">{s.name}</span>
              <span className="truncate text-[12px] text-muted-foreground">
                {s.status}{s.detail ? ` · ${s.detail}` : ""}
              </span>
              <ChevronRight aria-hidden className="size-3.5 text-muted-foreground" />
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** "Now", re-read on each minute boundary so Dhaka dates roll over on time. */
function useDashboardNow(): Date {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    let interval: number | undefined;
    const timeout = window.setTimeout(() => {
      setNow(new Date());
      interval = window.setInterval(() => setNow(new Date()), 60_000);
    }, 60_000 - (Date.now() % 60_000));
    return () => {
      window.clearTimeout(timeout);
      if (interval !== undefined) window.clearInterval(interval);
    };
  }, []);
  return now;
}

export function DashboardPage() {
  const qc = useQueryClient();
  const { setActiveView } = useWorkspace();
  const { ask } = useAssistantPanel();
  const [, setParams] = useSearchParams();
  const now = useDashboardNow();
  const today = dhakaToday(now);
  const { isActive, disabledScreens } = useModules();
  const linearOn = isActive("linear");
  const active = {
    tracker: trackerModulesActive(isActive),
    inbox: linearOn,
    github: isActive("github"),
    slack: isActive("slack"),
    gitlab: isActive("gitlab"),
    chat: isActive("google-chat"),
    calendar: isActive("google-calendar"),
    whatsapp: isActive("whatsapp"),
  };
  const docsOn = isActive("docs");
  const shown = (view: ViewKind) => viewActive(view, isActive, disabledScreens);
  const inboxOn = linearOn && screenOnFor("inbox", "linear", disabledScreens);
  // Links to switchable screens open the first one still shown; Calendar stays on with Linear.
  const weekView = shown("list") ? "list" : "calendar";
  const issuesView = shown("list") ? "list" : "calendar";

  const issuesQuery = useTasks({});
  const viewer = useViewer();
  const connectionStatusQuery = useConnectionStatus();
  const notificationsQuery = useNotifications({ enabled: false });
  const githubStatusQuery = useGithubStatus();
  const githubQuery = useGithubPrs();
  const slackStatusQuery = useSlackStatus();
  const slackQuery = useSlackCatchup();
  const gitlabStatusQuery = useGitlabStatus();
  const gitlabQuery = useGitlabMrs();
  const chatReady = useGoogleReady("google-chat");
  const chatQuery = useGoogleChatCatchup();
  const eventsQuery = useGoogleEvents({ start: today, end: addDays(today, 1) });
  const whatsappAccounts = useWhatsappAccounts().data;
  const docsStatusQuery = useDocsStatus();
  const docsSourcesQuery = useDocsSources();
  const assistantStatusQuery = useAssistantStatus();
  const assistantOn = isActive("llm") && Boolean(assistantStatusQuery.data?.enabled);
  const attentionQuery = useAttention();
  const briefQuery = useBrief();

  const issues = issuesQuery.data ?? [];
  const { viewerIds } = viewer;
  const notifications = inboxOn ? notificationsQuery.data?.notifications ?? [] : [];
  const prs = githubQuery.data?.prs ?? [];
  const slack = slackQuery.data;
  const input = {
    issues,
    prs,
    notifications,
    slack,
    viewerIds,
    today,
    active,
    mrs: gitlabQuery.data?.prs,
    chat: chatQuery.data,
    events: eventsQuery.data,
    whatsapp: whatsappAccounts,
    now,
  };
  const metrics = dashboardMetrics(input);
  const attention = attentionItems(input);
  // The usual list changed (a sync, a finished task): the assistant's order is stale too.
  const usual = attention.map((item) => `${item.key}|${itemVersion(item)}`).join("\n");
  useEffect(() => {
    void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.attention });
  }, [qc, usual]);
  const assistantError = assistantOn && attentionQuery.isError;
  const assistantRows = assistantOn && !attentionQuery.isError ? attentionQuery.data : undefined;
  const assistantResult = assistantRows !== undefined
    ? fromAssistant(assistantRows, attention)
    : { items: attention, ignored: [] };
  const hasPriority = assistantRows !== undefined && assistantRows.some((row) => row.priority !== null);
  const orderTime = briefQuery.data ? formatDhakaTime(briefQuery.data.createdAt) : "";
  const orderLabel = hasPriority
    ? (orderTime ? `Ordered by Qwen, ${orderTime}` : "Ordered by Qwen")
    : null;
  const workload = workloadBuckets(issues, viewerIds);
  const dueDays = dueLoad(issues, viewerIds, today);
  // Overdue work already leads "Needs you"; the agenda lists what is still ahead.
  const preview = weekPreview(issues, viewerIds, today, 50).filter((i) => !i.dueDate || i.dueDate >= today).slice(0, 5);
  const taskDataAvailable = issuesQuery.data !== undefined && viewerIds.length > 0;
  const attentionPartial = (
    (issuesQuery.isError && issuesQuery.data === undefined)
    || (viewer.isError && viewerIds.length === 0)
    || (inboxOn && notificationsQuery.isError && notificationsQuery.data === undefined)
    || (githubQuery.isError && githubQuery.data === undefined)
    || (slackQuery.isError && slackQuery.data === undefined)
    || (gitlabQuery.isError && gitlabQuery.data === undefined)
    || (chatQuery.isError && chatQuery.data === undefined)
    || (eventsQuery.isError && eventsQuery.data === undefined)
  );

  const openWhatsapp = (id: string) => {
    openWhatsappAccount(id).catch((err) => gooeyToast.error("Couldn't open WhatsApp", { description: errorText(err) }));
  };

  const onLabel = (itemKey: string, urgent: boolean) => {
    labelAttention(itemKey, urgent)
      .then(() => {
        void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.attention });
        void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.labelStats });
      })
      .catch((err) => gooeyToast.error("Couldn't save label", { description: errorText(err) }));
  };

  const openAttention = (item: AttentionItem) => {
    if (item.target === "issue" && item.entityId) {
      setParams({ issue: item.entityId });
      return;
    }
    if (item.target === "whatsapp" && item.entityId) {
      openWhatsapp(item.entityId);
      return;
    }
    if (item.target === "chat") {
      setInboxSource("google-chat");
      setActiveView("inbox");
      return;
    }
    if (item.source === "mail") {
      setInboxSource("gmail");
      setActiveView("inbox");
      return;
    }
    if ((item.source === "github" || item.source === "gitlab") && item.entityId) {
      requestPr(item.source, item.entityId);
    }
    if (item.source === "slack") setInboxSource("slack");
    if (item.target !== "whatsapp") setActiveView(item.target);
  };
  const openSlack = () => {
    setInboxSource("slack");
    setActiveView("inbox");
  };
  const openProviderSettings = (section: "linear" | "github" | "slack") => {
    requestSettingsSection(section);
    setActiveView("settings");
  };

  const dateLabel = new Intl.DateTimeFormat("en-US", {
    timeZone: "Asia/Dhaka",
    weekday: "long",
    month: "long",
    day: "numeric",
  }).format(now);

  if (noModulesActive(active)) {
    return (
      <main className="dashboard-surface h-full overflow-y-auto">
        <div className="mx-auto flex w-full max-w-[1200px] flex-col items-start gap-2 px-6 pt-8">
          <h1 className="text-[20px] font-semibold tracking-tight text-foreground">{dateLabel}</h1>
          <p className="text-[13px] text-muted-foreground">No modules are on. Turn some on in Settings → Modules.</p>
          <button
            type="button"
            onClick={() => setActiveView("settings")}
            className="dash-control mt-1 rounded-lg bg-primary px-3 py-1.5 text-[13px] font-medium text-primary-foreground transition-colors hover:bg-primary/90"
          >
            Open Settings
          </button>
        </div>
      </main>
    );
  }

  const newest = (values: (string | null | undefined)[]) =>
    values.filter((v): v is string => !!v).sort().pop();
  const latestGithubSync = newest(githubQuery.data?.meta.map((m) => m.lastSyncedAt) ?? []);
  const latestDocsSync = newest((docsSourcesQuery.data ?? []).map((s) => s.lastSyncedAt));
  const githubConfigured = githubStatusQuery.data !== undefined && githubStatusQuery.data.state !== "not_configured";
  const slackConfigured = slackStatusQuery.data !== undefined && slackStatusQuery.data.state !== "not_configured";
  const docsConnected = (docsStatusQuery.data?.sourceCount ?? 0) > 0;

  type Status = Pick<SourceLamp, "status" | "detail" | "tone">;
  const providerStatus = (
    q: { isError: boolean; isLoading: boolean },
    readError: boolean,
    state: string | undefined,
    connected: Status,
    setupDetail: string,
  ): Status => {
    if (readError) return { status: "Unavailable", detail: "Cached data could not be read", tone: "warning" };
    if (q.isLoading) return { status: "Reading cache", detail: "Checking local connection", tone: "off" };
    if (state === "connected") return connected;
    if (state === "unverified") return { status: "Cached", detail: "Connection not verified", tone: "warning" };
    return { status: "Set up", detail: setupDetail, tone: "off" };
  };

  const sources: SourceLamp[] = [];
  if (linearOn) {
    sources.push({
      key: "linear",
      name: "Linear",
      ...providerStatus(
        connectionStatusQuery,
        connectionStatusQuery.isError || issuesQuery.isError || viewer.isError,
        connectionStatusQuery.data?.state,
        { status: "Connected", detail: connectionStatusQuery.data?.state === "connected" ? connectionStatusQuery.data.name : "", tone: "success" },
        "Open Settings to connect",
      ),
      onOpen: () => setActiveView(connectionStatusQuery.data?.state === "not_configured" ? "settings" : issuesView),
    });
  }
  if (active.github) {
    sources.push({
      key: "github",
      name: "GitHub",
      ...providerStatus(
        githubStatusQuery,
        githubStatusQuery.isError || githubQuery.isError,
        githubStatusQuery.data?.state,
        {
          status: "Connected",
          detail: latestGithubSync
            ? `Last sync ${relativeTime(latestGithubSync)}`
            : githubStatusQuery.data?.state === "connected" ? `@${githubStatusQuery.data.login}` : "",
          tone: "success",
        },
        "Connect GitHub in Settings",
      ),
      onOpen: () => (githubConfigured ? setActiveView("prs") : openProviderSettings("github")),
    });
  }
  if (active.gitlab) {
    const reported = gitlabStatusQuery.data?.state;
    const rejected = reported === "rejected";
    const state = rejected ? "not_configured" : reported;
    sources.push({
      key: "gitlab",
      name: "GitLab",
      ...providerStatus(
        gitlabStatusQuery,
        gitlabStatusQuery.isError || gitlabQuery.isError,
        state,
        { status: "Connected", detail: gitlabStatusQuery.data?.state === "connected" ? `@${gitlabStatusQuery.data.login}` : "", tone: "success" },
        rejected ? "GitLab rejected the token" : "Connect GitLab in Settings",
      ),
      onOpen: () => setActiveView(state === "not_configured" ? "settings" : "gitlab-mrs"),
    });
  }
  if (active.chat) {
    sources.push({
      key: "google-chat",
      name: "Google Chat",
      ...(chatReady.loaded && !chatReady.ready
        ? { status: "Set up", detail: "Sign in to Google in Settings", tone: "off" as const }
        : {
            status: "Connected",
            detail: chatQuery.data?.lastSyncedAt ? `Last sync ${relativeTime(chatQuery.data.lastSyncedAt)}` : "",
            tone: "success" as const,
          }),
      onOpen: () => {
        setInboxSource("google-chat");
        setActiveView("inbox");
      },
    });
  }
  for (const account of whatsappAccounts ?? []) {
    sources.push({
      key: `whatsapp-${account.id}`,
      name: account.name,
      status: "Open",
      detail: "WhatsApp",
      tone: "success",
      onOpen: () => openWhatsapp(account.id),
    });
  }
  if (active.slack) {
    sources.push({
      key: "slack",
      name: "Slack",
      ...providerStatus(
        slackStatusQuery,
        slackStatusQuery.isError || slackQuery.isError,
        slackStatusQuery.data?.state,
        {
          status: "Connected",
          detail: slack?.lastSyncedAt
            ? `Last sync ${relativeTime(slack.lastSyncedAt)}`
            : slackStatusQuery.data?.state === "connected" ? slackStatusQuery.data.workspaceName ?? "Workspace connected" : "",
          tone: "success",
        },
        "Connect Slack in Settings",
      ),
      onOpen: () => (slackConfigured ? openSlack() : openProviderSettings("slack")),
    });
  }
  if (docsOn) {
    const docsError = docsStatusQuery.isError || docsSourcesQuery.isError;
    sources.push({
      key: "docs",
      name: "Docs",
      ...(docsError
        ? { status: "Unavailable", detail: "Cached data could not be read", tone: "warning" as const }
        : docsStatusQuery.isLoading
          ? { status: "Reading cache", detail: "Checking local sources", tone: "off" as const }
          : docsConnected
            ? {
                status: "Connected",
                detail: latestDocsSync
                  ? `Last sync ${relativeTime(latestDocsSync)}`
                  : `${docsStatusQuery.data?.sourceCount ?? 0} source${docsStatusQuery.data?.sourceCount === 1 ? "" : "s"}`,
                tone: "success" as const,
              }
            : { status: "Set up", detail: "Add a docs source in Settings", tone: "off" as const }),
      onOpen: () => setActiveView(docsConnected ? "docs" : "settings"),
    });
  }

  const readouts: Readout[] = [];
  if (active.github || active.gitlab) {
    readouts.push({
      key: "reviews",
      label: "Reviews",
      value: githubQuery.data || gitlabQuery.data ? metrics.reviews : null,
      setup: active.github && githubStatusQuery.data?.state === "not_configured",
      actionLabel: "Open pull requests",
      onOpen: () => {
        if (!active.github) setActiveView("gitlab-mrs");
        else if (githubConfigured) setActiveView("prs");
        else openProviderSettings("github");
      },
    });
  }
  if (inboxOn) {
    readouts.push({
      key: "inbox",
      label: "Inbox",
      value: notificationsQuery.data ? metrics.inbox : null,
      setup: connectionStatusQuery.data?.state === "not_configured",
      actionLabel: "Open inbox",
      onOpen: () => (connectionStatusQuery.data?.state === "not_configured"
        ? openProviderSettings("linear")
        : setActiveView("inbox")),
    });
  }
  if (active.slack) {
    readouts.push({
      key: "mentions",
      label: "Mentions",
      value: slackQuery.data ? metrics.mentions : null,
      setup: slackStatusQuery.data?.state === "not_configured",
      actionLabel: "Open Slack",
      onOpen: () => (slackConfigured ? openSlack() : openProviderSettings("slack")),
    });
  }

  const anyLoading = issuesQuery.isLoading || viewer.isLoading || notificationsQuery.isLoading
    || githubQuery.isLoading || slackQuery.isLoading;

  return (
    <main className="dashboard-surface drawer-scrollbar h-full overflow-y-auto">
      <div className="mx-auto flex w-full max-w-[1200px] flex-col gap-3.5 px-6 pt-7 pb-10">
        <header className="dash-head">
          <h1 className="text-[26px] font-semibold leading-[1.2] tracking-[-0.03em] text-foreground">{dateLabel}</h1>
          <SourceLamps sources={sources} />
        </header>

        {(active.tracker || readouts.length > 0) && (
          <section aria-label="Overview" className="dash-panel dash-face p-1">
            {active.tracker && (
              <DialScale
                days={dueDays}
                overdue={taskDataAvailable ? metrics.overdue : null}
                available={taskDataAvailable}
                onOpen={() => setActiveView(weekView)}
              />
            )}
            <Readouts readouts={readouts} />
          </section>
        )}

        {assistantOn && <BriefPanel />}

        <AttentionQueue
          items={assistantResult.items}
          ignored={assistantResult.ignored}
          onOpen={openAttention}
          onLabel={assistantOn ? onLabel : undefined}
          orderLabel={orderLabel}
          assistantError={assistantError}
          loading={anyLoading}
          partial={attentionPartial}
        />

        {(linearOn || isActive("jira")) && taskDataAvailable && (
          <MyTickets
            tickets={myTickets(issues, viewerIds)}
            prs={[
              { host: "gitlab", prs: gitlabQuery.data?.prs },
              { host: "github", prs },
            ]}
            today={today}
            onOpen={(id) => setParams({ issue: id })}
            onOpenAll={() => setActiveView(issuesView)}
          />
        )}

        <div className="dash-lower">
          {active.tracker && (
            <WeekAgenda
              issues={preview}
              workload={workload}
              today={today}
              onOpenIssue={(id) => setParams({ issue: id })}
              onOpenWeek={() => setActiveView("calendar")}
              onPlanWeek={assistantOn ? () => ask(PLAN_WEEK_PROMPT) : undefined}
              available={taskDataAvailable}
            />
          )}
          <SourcesPanel sources={sources} />
        </div>
      </div>
    </main>
  );
}
