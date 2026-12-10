import type { MouseEvent as ReactMouseEvent, ReactNode } from "react";
import {
  Box,
  CalendarDays,
  ChevronRight,
  Gauge,
  GitPullRequest,
  IterationCcw,
  Link2,
  Milestone,
  PlayCircle,
} from "lucide-react";
import { dhakaDateFromTimestamp, isOverdue } from "@/lib/dates";
import type { IssueListItem, Label } from "@/lib/commands";
import { Avatar } from "@/components/Avatar";
import { IndicatorLamp } from "@/components/IndicatorLamp";
import { cn } from "@/lib/utils";
import { StatusIcon } from "../drawer/issueGlyphs";
import type { DisplayProps, Ordering } from "./viewConfig";

export const PRIORITY_LABELS = ["No priority", "Urgent", "High", "Medium", "Low"];
export const PRIORITY_COLORS = ["var(--muted-foreground)", "var(--destructive)", "var(--warning)", "var(--info)", "var(--muted-foreground)"];
export const PRIORITY_ORDER = [1, 2, 3, 4, 0]; // Urgent → High → Medium → Low → None

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

export const STATE_RANK: Record<string, number> = {
  backlog: 0,
  unstarted: 1,
  started: 2,
  completed: 3,
  canceled: 4,
};

export function fmtDate(d: string): string {
  const [, m, day] = d.split("-").map(Number);
  return `${MONTHS[(m ?? 1) - 1]} ${day}`;
}

function dayDiff(from: string, to: string): number {
  const a = Date.parse(`${from}T00:00:00Z`);
  const b = Date.parse(`${to}T00:00:00Z`);
  return Math.round((b - a) / 86400000);
}

/** Relative-friendly due label in Dhaka calendar terms. */
export function dueLabel(d: string, today: string): string {
  const diff = dayDiff(today, d);
  if (diff === 0) return "Today";
  if (diff === -1) return "Yesterday";
  if (diff === 1) return "Tomorrow";
  return fmtDate(d);
}

export function cycleText(i: IssueListItem): string | null {
  if (i.cycleName) return i.cycleName;
  if (i.cycleNumber != null) return `Cycle ${i.cycleNumber}`;
  return null;
}

/** Three-bar priority glyph (Linear-style). Urgent renders in red. */
export function PriorityIcon({ p }: { p: number }) {
  const filled = p === 0 ? 0 : p === 4 ? 1 : p === 3 ? 2 : 3; // low=1, medium=2, high/urgent=3
  const urgent = p === 1;
  const label = `Priority: ${PRIORITY_LABELS[p] ?? "No priority"}`;
  return (
    <span className="inline-flex items-end gap-[2px]" title={label} aria-label={label}>
      {[4, 7, 10].map((h, i) => (
        <span
          key={i}
          style={{ height: h }}
          className={`w-[3px] rounded-[1px] ${i < filled ? (urgent ? "bg-destructive" : "bg-muted-foreground") : "bg-border"}`}
        />
      ))}
    </span>
  );
}

/** One meta reading on a row: a small glyph and a 12px tabular legend, no chip. */
export function Pill({ children, className = "", title }: { children: ReactNode; className?: string; title?: string }) {
  return (
    <span
      title={title}
      className={cn("inline-flex shrink-0 items-center gap-1 text-[12px] tabular-nums text-muted-foreground", className)}
    >
      {children}
    </span>
  );
}

/** A Linear label chip: a hairline outline with the label's own color as its dot. */
function LabelChip({ children, title }: { children: ReactNode; title?: string }) {
  return (
    <span
      title={title}
      className="inline-flex shrink-0 items-center gap-1.5 rounded-full border border-border px-2 py-px text-[12px] text-muted-foreground"
    >
      {children}
    </span>
  );
}

/** Up to `max` label chips (colored dot + name), then a "+N" overflow chip. */
export function LabelPills({ labels, max = 2 }: { labels: Label[]; max?: number }) {
  if (labels.length === 0) return null;
  const shown = labels.slice(0, max);
  const extra = labels.slice(max);
  return (
    <span className="flex shrink-0 items-center gap-1">
      {shown.map((l) => (
        <LabelChip key={l.id} title={`Label: ${l.name ?? "label"}`}>
          <span className="size-2 rounded-full" style={{ backgroundColor: l.color ?? "var(--muted-foreground)" }} />
          <span className="max-w-24 truncate">{l.name ?? "label"}</span>
        </LabelChip>
      ))}
      {extra.length > 0 && (
        <LabelChip title={`Labels: ${extra.map((l) => l.name ?? "label").join(", ")}`}>+{extra.length}</LabelChip>
      )}
    </span>
  );
}

type AvatarInfo = { name: string; avatarUrl?: string | null } | null;

export function MetaCluster({
  issue,
  display,
  avatar,
  today,
}: {
  issue: IssueListItem;
  display: DisplayProps;
  avatar: AvatarInfo;
  today: string;
}) {
  const overdue = isOverdue(issue.dueDate, issue.stateType, today);
  const cycle = cycleText(issue);
  return (
    <div className="flex shrink-0 items-center gap-3">
      {/* The status glyph already leads the row; the meta adds its name on wide panes. */}
      {display.status && issue.stateName && (
        <Pill className="hidden lg:inline-flex" title={`Status: ${issue.stateName}`}>
          {issue.stateName}
        </Pill>
      )}
      {display.labels && <span className="hidden lg:flex"><LabelPills labels={issue.labels} /></span>}
      {display.project && issue.projectName && (
        <Pill className="hidden md:inline-flex" title={`Project: ${issue.projectName}`}>
          <Box className="size-3" />
          <span className="max-w-32 truncate">{issue.projectName}</span>
        </Pill>
      )}
      {display.milestone && issue.milestoneName && (
        <Pill className="hidden lg:inline-flex" title={`Milestone: ${issue.milestoneName}`}>
          <Milestone className="size-3" />
          <span className="max-w-28 truncate">{issue.milestoneName}</span>
        </Pill>
      )}
      {display.cycle && cycle && (
        <Pill className="hidden lg:inline-flex" title={`Cycle: ${cycle}`}>
          <IterationCcw className="size-3" />
          {cycle}
        </Pill>
      )}
      {display.estimate && issue.estimate != null && (
        <Pill title={`Estimate: ${issue.estimate} points`}>
          <Gauge className="size-3" />
          {issue.estimate}
        </Pill>
      )}
      {display.pullRequests && issue.prCount > 0 && (
        <Pill title={`${issue.attachmentsTruncated ? "At least " : ""}${issue.prCount} pull request${issue.prCount === 1 ? "" : "s"}`}>
          <GitPullRequest className="size-3" />
          {issue.prCount}{issue.attachmentsTruncated ? "+" : ""}
        </Pill>
      )}
      {display.links && issue.linkCount > 0 && (
        <Pill title={`${issue.attachmentsTruncated ? "At least " : ""}${issue.linkCount} link${issue.linkCount === 1 ? "" : "s"}`}>
          <Link2 className="size-3" />
          {issue.linkCount}{issue.attachmentsTruncated ? "+" : ""}
        </Pill>
      )}
      {display.priority && (
        <span className="hidden sm:flex">
          <PriorityIcon p={issue.priority} />
        </span>
      )}
      {display.dueDate && issue.dueDate && (
        <Pill
          className={overdue ? "text-destructive" : ""}
          title={`Due date: ${fmtDate(issue.dueDate)}${overdue ? " (overdue)" : ""}`}
        >
          {/* Overdue is an alarm: a lit lamp stands in for the calendar glyph. */}
          {overdue ? <IndicatorLamp tone="danger" className="mx-0.5 size-1.5" /> : <CalendarDays className="size-3" />}
          {dueLabel(issue.dueDate, today)}
        </Pill>
      )}
      {display.created && (
        <span
          className="hidden w-14 shrink-0 text-right text-[12px] tabular-nums text-muted-foreground xl:inline"
          title={`Created ${fmtDate(dhakaDateFromTimestamp(issue.createdAt))}`}
        >
          {fmtDate(dhakaDateFromTimestamp(issue.createdAt))}
        </span>
      )}
      {display.updated && (
        <span
          className="hidden w-14 shrink-0 text-right text-[12px] tabular-nums text-muted-foreground xl:inline"
          title={`Updated ${fmtDate(dhakaDateFromTimestamp(issue.updatedAt))}`}
        >
          {fmtDate(dhakaDateFromTimestamp(issue.updatedAt))}
        </span>
      )}
      {display.assignee &&
        (avatar ? (
          <span title={`Assignee: ${avatar.name}`} className="flex">
            <Avatar name={avatar.name} src={avatar.avatarUrl} size={20} />
          </span>
        ) : (
          <span title="Unassigned" className="size-5 shrink-0 rounded-full border border-dashed border-muted-foreground/60" />
        ))}
    </div>
  );
}

export function IssueRow({
  issue,
  display,
  avatar,
  onOpen,
  onContextMenu,
  today,
  size = "sm",
  startedAt,
  nest,
}: {
  issue: IssueListItem;
  display: DisplayProps;
  avatar: AvatarInfo;
  onOpen: (id: string) => void;
  onContextMenu: (e: ReactMouseEvent) => void;
  today: string;
  /** Row text size. "base" gives a slightly larger title (used by the agenda). */
  size?: "sm" | "base";
  /** When set (a Linear timestamp), show an inline "Started {date}" reading on the row. */
  startedAt?: string | null;
  /** Set on a list that nests sub-tasks: how deep this row sits, and its fold control when it has sub-tasks. */
  nest?: { depth: number; childCount: number; expanded: boolean; onToggle: () => void };
}) {
  const startedOn = startedAt ? fmtDate(dhakaDateFromTimestamp(startedAt)) : null;
  return (
    <div
      onClick={() => onOpen(issue.id)}
      onContextMenu={onContextMenu}
      className="issue-row group cursor-pointer transition-colors hover:bg-accent"
    >
      {/* Per-row horizontal scroll: in a narrow (split) pane the dense meta
          cluster overflows this row alone, instead of shifting the whole list. */}
      <div
        className={`no-scrollbar flex items-center gap-3 overflow-x-auto px-4 ${size === "base" ? "py-3 text-base" : "py-2.5 text-sm"}`}
      >
        {nest && (
          <span className="flex size-4 shrink-0 items-center justify-center" style={{ marginLeft: nest.depth * 20 }}>
            {nest.childCount > 0 && (
              <button
                type="button"
                aria-label={nest.expanded ? "Hide sub-issues" : "Show sub-issues"}
                aria-expanded={nest.expanded}
                onClick={(e) => {
                  e.stopPropagation();
                  nest.onToggle();
                }}
                className="dash-control flex size-4 items-center justify-center rounded text-muted-foreground hover:text-foreground"
              >
                <ChevronRight className={cn("size-3.5 transition-transform", nest.expanded && "rotate-90")} />
              </button>
            )}
          </span>
        )}
        <span title={`Status: ${issue.stateName || issue.stateType || "No status"}`} className="flex shrink-0">
          <StatusIcon type={issue.stateType} color={issue.stateColor} />
        </span>
        {display.id && (
          <span className="w-[4.5rem] shrink-0 font-mono text-xs text-muted-foreground" title={issue.identifier}>
            {issue.identifier}
          </span>
        )}
        <span className="min-w-[10rem] flex-1 truncate font-medium text-foreground">{issue.title}</span>
        {startedOn && (
          <Pill title={`Started working on ${startedOn}`}>
            <PlayCircle className="size-3" />
            Started {startedOn}
          </Pill>
        )}
        <MetaCluster issue={issue} display={display} avatar={avatar} today={today} />
      </div>
    </div>
  );
}

export function compareIssues(a: IssueListItem, b: IssueListItem, by: Ordering): number {
  switch (by) {
    case "priority":
      return PRIORITY_ORDER.indexOf(a.priority) - PRIORITY_ORDER.indexOf(b.priority);
    case "dueDate":
      return (a.dueDate ?? "9999-99-99").localeCompare(b.dueDate ?? "9999-99-99");
    case "title":
      return a.title.localeCompare(b.title);
    case "created":
      return b.createdAt.localeCompare(a.createdAt); // newest first
    case "updated":
      return b.updatedAt.localeCompare(a.updatedAt); // newest first
    case "status":
    default:
      return (STATE_RANK[a.stateType] ?? 9) - (STATE_RANK[b.stateType] ?? 9);
  }
}
