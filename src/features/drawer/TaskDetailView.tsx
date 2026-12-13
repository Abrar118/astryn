import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useSearchParams } from "react-router-dom";
import ReactMarkdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { openUrl } from "@tauri-apps/plugin-opener";
import { safeExternalUrl } from "@/lib/links";
import { gooeyToast } from "goey-toast";
import {
  Box,
  CalendarDays,
  Check,
  ChevronDown,
  ChevronRight,
  CircleDot,
  Copy,
  ExternalLink,
  FileText,
  Gauge,
  GitBranch,
  GitPullRequest,
  IterationCcw,
  Link2,
  Maximize2,
  MoreHorizontal,
  Paperclip,
  Pencil,
  Plus,
  SlidersHorizontal,
  Trash2,
  User,
  X,
} from "lucide-react";
import { StatusIcon, PRIORITIES } from "./issueGlyphs";
import type { SaveStatus } from "./descriptionAutosave";
import { useIssueMenu } from "@/features/issues/IssueContextMenu";
import { IssueRow, PriorityIcon, compareIssues } from "@/features/issues/IssueRow";
import { Button } from "@/components/ui/button";
import { IndicatorLamp } from "@/components/IndicatorLamp";
import { DisplayOptions } from "@/features/issues/DisplayOptions";
import { type Ordering, type Completed, type DisplayKey, type DisplayProps } from "@/features/issues/viewConfig";
import { loadSubIssueDisplay, saveSubIssueDisplay, type SubIssueDisplay } from "./subIssueDisplay";
import { dhakaToday } from "@/lib/dates";
import { useWorkspace } from "@/lib/tabs";
import type { TaskPatch } from "@/lib/tracker";
import type {
  DetailAttachment,
  DetailChild,
  DetailRelation,
  DetailState,
  IssueListItem,
  Label,
  User as TaskUser,
} from "@/lib/commands";
import { Avatar } from "@/components/Avatar";
import { AssigneeSelect } from "@/components/AssigneeSelect";
import { DatePicker } from "@/components/DatePicker";
import { Popover, PopoverItem } from "@/components/Popover";
import type { ActivityItem } from "./drawerActivity";
import { CommentComposer } from "./comments/CommentComposer";
import { DescriptionEditor, makeUserResolver } from "./DescriptionEditor";
import { createMarkdownComponents, mentionAwareUrlTransform, type MentionResolver } from "./markdownComponents";
import { timeAgo } from "./timeAgo";
import { createUserMentionRemarkPlugin } from "./remarkUserMentions";

/** A property value in the rail: a borderless row that hovers to the accent fill. */
export const FIELD_ROW =
  "dash-control flex w-full min-w-0 items-center gap-2 rounded-md px-2 py-1.5 text-left text-[13px] text-foreground transition-colors hover:bg-accent disabled:cursor-default disabled:hover:bg-transparent";
/** A transient menu panel: the only surfaces in the panel that lift. */
const MENU_PANEL = "issues-overlay rounded-lg border border-border bg-popover p-1";
const INPUT =
  "w-full rounded-md border border-input bg-transparent px-2 py-1.5 text-[13px] text-foreground outline-none placeholder:text-muted-foreground focus:border-ring dark:bg-input/30";
/** Square icon button for headers and row actions. */
export const ICON_BUTTON =
  "dash-control flex size-7 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground";

// ── The neutral model ────────────────────────────────────────────────────────

export type DetailChoice = { id: string; label: string };

/** Handlers for editing a task. A tracker that can't edit passes none: every field then renders read-only. */
export type DetailActions = {
  patch: (patch: TaskPatch) => void;
  saveDescription: (markdown: string) => Promise<void>;
  remove?: () => void;
  /** When set, deleting asks once more, with this as the confirming label. */
  removeConfirm?: string;
  /** Create a label and resolve to its id. */
  createLabel?: (name: string) => Promise<string>;
  renameAttachment?: (id: string, title: string) => void;
  removeAttachment?: (id: string) => void;
  removeRelation?: (relation: DetailRelation) => void;
  /** Post a comment; call `done` once it is accepted (clears the composer). */
  comment?: { submitting: boolean; submit: (body: string, done: () => void) => void };
};

/**
 * Everything a task's detail shows, in one tracker-neutral shape. Each tracker
 * builds one from its own data (see `useLinearDetailModel`, `useLocalDetailModel`);
 * `TaskDetailView` renders it. Leave `actions` out for a read-only tracker.
 */
export type DetailModel = {
  id: string;
  identifier: string;
  title: string;
  description: string;
  /** Breadcrumb lead: a project or team, a space and list. */
  trail: string;
  url: string | null;
  branchName: string | null;
  /** Names the tracker in "Open in …". */
  providerName: string;
  notice?: { tone: "off" | "warning"; text: string };
  parent: { id: string; identifier: string; title: string } | null;
  state: { id: string | null; type: string; name: string; color: string };
  statuses: DetailState[];
  priority: number;
  assigneeId: string | null;
  assignees: TaskUser[];
  dueDate: string | null;
  estimate: number | null;
  estimateOptions: number[];
  /** Cycle / sprint; null when the tracker has none. */
  cycle: { title: string; currentId: string | null; currentLabel: string | null; options: DetailChoice[] } | null;
  labels: Label[];
  labelOptions: Label[];
  /** Project, when the tracker lets a task move between them. */
  project: { id: string | null; name: string | null; options: DetailChoice[] } | null;
  children: { child: DetailChild; item: IssueListItem | null }[];
  hasMoreChildren: boolean;
  relations: DetailRelation[];
  hasMoreRelations: boolean;
  attachments: DetailAttachment[];
  attachmentsTruncated: boolean;
  /** Activity events and comment cards, oldest first. */
  timeline: { key: string; event?: ActivityItem; node?: ReactNode }[];
  hasMoreActivity: boolean;
  /** Who a description or comment can @mention. */
  mentionUsers: TaskUser[];
  resolveMention?: MentionResolver;
  onOpenLink: (href: string) => void;
  /** Whether the description editor offers file attachments. */
  allowAttach: boolean;
  actions?: DetailActions;
  /** The tracker has no priority, assignee, estimate or labels (Google Tasks): leave those controls out. */
  plain?: boolean;
  /** Tracker-specific pieces that live in the shared layout. */
  slots?: {
    /** More property rows, after Due. */
    properties?: ReactNode;
    /** More main-column sections, before Resources. */
    sections?: ReactNode;
    /** A control that adds a sub-issue. */
    addChild?: ReactNode;
    /** Beside the Resources title. */
    resourcesAside?: ReactNode;
    /** Under the Resources list. */
    resourcesAdd?: ReactNode;
    /** Beside the relations legend. */
    relationsAction?: ReactNode;
  };
};

// ── Helpers ──────────────────────────────────────────────────────────────────

async function copyText(text: string, label: string) {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    const ta = document.createElement("textarea");
    ta.value = text;
    document.body.appendChild(ta);
    ta.select();
    try {
      document.execCommand("copy");
    } finally {
      ta.remove();
    }
  }
  gooeyToast.success(`${label} copied`);
}

/** Group relations by type, preserving first-seen order (Blocking before Related, etc.). */
function groupRelations(relations: DetailRelation[]): [string, DetailRelation[]][] {
  const groups = new Map<string, DetailRelation[]>();
  for (const relation of relations) {
    const existing = groups.get(relation.type);
    if (existing) existing.push(relation);
    else groups.set(relation.type, [relation]);
  }
  return [...groups.entries()];
}

/** Humanize a relation type ("blocks" → "Blocking") for a subgroup heading. */
function relationGroupLabel(type: string): string {
  switch (type) {
    case "blocks":
      return "Blocking";
    case "blocked_by":
    case "blockedBy":
      return "Blocked by";
    case "duplicate":
      return "Duplicate";
    case "related":
      return "Related";
    default:
      return type.charAt(0).toUpperCase() + type.slice(1);
  }
}

function LabelDropdown({
  all,
  appliedIds,
  onToggle,
  onCreate,
}: {
  all: Label[];
  appliedIds: Set<string>;
  onToggle: (id: string) => void;
  onCreate?: (name: string) => Promise<void>;
}) {
  const [query, setQuery] = useState("");
  const [creating, setCreating] = useState(false);
  const q = query.trim().toLowerCase();
  const filtered = q ? all.filter((l) => (l.name ?? "").toLowerCase().includes(q)) : all;
  const exact = all.some((l) => (l.name ?? "").toLowerCase() === q);

  const create = async () => {
    const name = query.trim();
    if (!name || !onCreate || creating) return;
    setCreating(true);
    try {
      await onCreate(name);
      setQuery("");
    } catch {
      // The tracker's mutation already toasted the failure.
    } finally {
      setCreating(false);
    }
  };

  return (
    <div className="w-64">
      <input
        autoFocus
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && q && !exact) void create();
        }}
        placeholder={onCreate ? "Change or add labels…" : "Change labels…"}
        aria-label="Find or create a label"
        className={`mb-1 ${INPUT}`}
      />
      <div className="drawer-scrollbar max-h-64 overflow-y-auto">
        {filtered.map((l) => (
          <button key={l.id} type="button" aria-pressed={appliedIds.has(l.id)} onClick={() => onToggle(l.id)}
            className="dash-control flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-[13px] text-foreground hover:bg-accent">
            <span className={`flex size-3.5 items-center justify-center rounded-[4px] border ${appliedIds.has(l.id) ? "border-primary bg-primary text-primary-foreground" : "border-input"}`}>
              {appliedIds.has(l.id) && <Check className="size-2.5" />}
            </span>
            <span className="size-2 rounded-full" style={{ backgroundColor: l.color ?? "var(--muted-foreground)" }} />
            <span className="flex-1 truncate">{l.name ?? "label"}</span>
          </button>
        ))}
        {q && !exact && onCreate && (
          <button type="button" onClick={() => void create()} disabled={creating}
            className="dash-control flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-[13px] text-foreground hover:bg-accent disabled:opacity-60">
            <Plus className="size-3.5 text-muted-foreground" />
            <span>Create label "{query.trim()}"</span>
          </button>
        )}
        {filtered.length === 0 && !q && <div className="px-2 py-1.5 text-[12px] text-muted-foreground">No labels</div>}
      </div>
    </div>
  );
}

/**
 * A resource's icon: the site's favicon (allowlisted host loaded directly per
 * the CSP), falling back to a brand/link glyph on error or an unparseable URL.
 */
function ResourceIcon({ url, sourceType }: { url: string; sourceType: string | null }) {
  const [failed, setFailed] = useState(false);
  let host = "";
  try {
    host = new URL(url).hostname;
  } catch {
    /* leave host empty → fall through to the glyph */
  }
  const Glyph = sourceType === "github" ? GitPullRequest : Link2;
  if (!host || failed) {
    return <Glyph className="size-4 shrink-0 text-muted-foreground" />;
  }
  return (
    <img
      src={`https://icons.duckduckgo.com/ip3/${host}.ico`}
      alt=""
      aria-hidden
      width={16}
      height={16}
      loading="lazy"
      onError={() => setFailed(true)}
      className="size-4 shrink-0 rounded-sm"
    />
  );
}

/**
 * The "…" menu for a resource: Expand / Open, plus (when the tracker allows it)
 * inline Edit (rename) and a two-click Remove. Lives in the Popover render-prop,
 * holding its own mode/confirm state so the menu can swap to a rename field in place.
 */
function ResourceActionsMenu({
  attachment,
  actions,
  close,
  onExpand,
  onOpenOriginal,
}: {
  attachment: DetailAttachment;
  actions?: Pick<DetailActions, "renameAttachment" | "removeAttachment">;
  close: () => void;
  onExpand: () => void;
  onOpenOriginal: () => void;
}) {
  const [mode, setMode] = useState<"menu" | "edit">("menu");
  const [title, setTitle] = useState(attachment.title);
  const [confirmRemove, setConfirmRemove] = useState(false);

  if (mode === "edit") {
    const save = () => {
      const t = title.trim();
      if (!t) return;
      actions?.renameAttachment?.(attachment.id, t);
      close();
    };
    return (
      <div className="p-1">
        <input
          autoFocus
          value={title}
          onChange={(e) => setTitle(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") save();
            if (e.key === "Escape") setMode("menu");
          }}
          placeholder="Title"
          aria-label="Resource title"
          className={`mb-2 ${INPUT}`}
        />
        <div className="flex justify-end gap-1.5">
          <Button type="button" variant="ghost" size="sm" onClick={() => setMode("menu")}>
            Cancel
          </Button>
          <Button type="button" size="sm" onClick={save} disabled={!title.trim()}>
            Save
          </Button>
        </div>
      </div>
    );
  }

  const canRename = !!actions?.renameAttachment;
  const canRemove = !!actions?.removeAttachment;
  return (
    <>
      <PopoverItem icon={<Maximize2 className="size-4" />} label="Expand" onClick={onExpand} />
      <PopoverItem icon={<ExternalLink className="size-4" />} label="Open original" onClick={onOpenOriginal} />
      {(canRename || canRemove) && <div className="h-1" />}
      {canRename && <PopoverItem icon={<Pencil className="size-4" />} label="Edit" onClick={() => { setTitle(attachment.title); setMode("edit"); }} />}
      {canRemove && (
        <PopoverItem
          icon={<Trash2 className="size-4" />}
          label={confirmRemove ? "Confirm remove" : "Remove"}
          danger
          onClick={() => {
            if (!confirmRemove) {
              setConfirmRemove(true);
              return;
            }
            actions?.removeAttachment?.(attachment.id);
            close();
          }}
        />
      )}
    </>
  );
}

function FallbackChildRow({
  child,
  onOpen,
  onContextMenu,
}: {
  child: DetailChild;
  onOpen: (id: string) => void;
  onContextMenu: (e: React.MouseEvent) => void;
}) {
  return (
    <div
      onClick={() => onOpen(child.id)}
      onContextMenu={onContextMenu}
      className="issue-row group flex cursor-pointer items-center gap-3 px-4 py-2.5 text-sm transition-colors hover:bg-accent"
    >
      <StatusIcon type={child.stateType} color={child.stateColor} />
      <span className="w-[4.5rem] shrink-0 font-mono text-xs text-muted-foreground">{child.identifier}</span>
      <span className="min-w-0 flex-1 truncate font-medium text-foreground">{child.title}</span>
      <div className="flex shrink-0 items-center gap-3 text-[12px] tabular-nums text-muted-foreground">
        {child.priority > 0 && <PriorityIcon p={child.priority} />}
        {child.dueDate && (
          <span className="flex items-center gap-1">
            <CalendarDays className="size-3" />
            {new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", timeZone: "Asia/Dhaka" }).format(new Date(`${child.dueDate}T00:00:00Z`))}
          </span>
        )}
        {child.assigneeName && <Avatar name={child.assigneeName} size={20} />}
      </div>
    </div>
  );
}

function eventIcon(event: ActivityItem): ReactNode {
  if (event.kind === "created") return <CircleDot className="size-4 text-muted-foreground" />;
  switch (event.category) {
    case "status":
      return event.toStateType
        ? <StatusIcon type={event.toStateType} color={event.toStateColor ?? ""} />
        : <IterationCcw className="size-3.5 text-muted-foreground" />;
    case "assignee":
      return event.toAssigneeName
        ? <Avatar name={event.toAssigneeName} size={20} />
        : <User className="size-3.5 text-muted-foreground" />;
    case "priority":
      return <PriorityIcon p={event.toPriority ?? 0} />;
    case "title": return <Pencil className="size-3.5 text-muted-foreground" />;
    case "description": return <FileText className="size-3.5 text-muted-foreground" />;
    case "relation": return <Link2 className="size-3.5 text-muted-foreground" />;
    case "attachment": return <Paperclip className="size-3.5 text-muted-foreground" />;
    default: return <IterationCcw className="size-3.5 text-muted-foreground" />;
  }
}

// ── The view ─────────────────────────────────────────────────────────────────

export function TaskDetailView({
  model: m,
  mode,
  onClose,
  docLinks,
}: {
  model: DetailModel;
  mode: "drawer" | "page";
  onClose: () => void;
  /** App-owned F9 doc links (built by `TaskDetail`), placed after Resources. */
  docLinks?: ReactNode;
}) {
  const [, setParams] = useSearchParams();
  const { openMenu } = useIssueMenu();
  const { openIssueTab } = useWorkspace();
  const [composerKey, setComposerKey] = useState(0);
  const [confirmingDelete, setConfirmingDelete] = useState(false);

  const actions = m.actions;
  const editable = !!actions;
  const patch = (p: TaskPatch) => actions?.patch(p);

  const [title, setTitle] = useState(m.title);
  const [expandedResource, setExpandedResource] = useState<DetailAttachment | null>(null);
  const [saveState, setSaveState] = useState<SaveStatus>("idle");
  const titleRef = useRef<HTMLTextAreaElement>(null);

  // Fire a single error toast when the save state transitions into "error".
  const prevSaveStateRef = useRef<SaveStatus>("idle");
  useEffect(() => {
    if (saveState === "error" && prevSaveStateRef.current !== "error") {
      gooeyToast.error("Couldn't save description");
    }
    prevSaveStateRef.current = saveState;
  }, [saveState]);

  // Reset per-task state when switching to a different task (the view is
  // re-rendered, not re-mounted, on id change).
  useEffect(() => {
    setSaveState("idle");
    prevSaveStateRef.current = "idle";
    setExpandedResource(null);
    setConfirmingDelete(false);
  }, [m.id]);

  useEffect(() => {
    setTitle(m.title);
  }, [m.id, m.title]);

  // Grow the title field to its content, and again whenever the column width
  // changes (a narrower pane wraps the title onto more lines).
  useEffect(() => {
    const el = titleRef.current;
    if (!el) return;
    const fit = () => {
      el.style.height = "auto";
      el.style.height = `${el.scrollHeight}px`;
    };
    fit();
    // Watch the column, not the field, so resizing the field never re-triggers itself.
    const ro = new ResizeObserver(fit);
    if (el.parentElement) ro.observe(el.parentElement);
    return () => ro.disconnect();
  }, [title]);

  const openIssue = useCallback((next: string) => setParams({ issue: next }), [setParams]);

  // Sub-issue display state (ordering / completed filter / display columns),
  // loaded from + persisted to localStorage so funnel choices survive reopens.
  const subInit = useRef<SubIssueDisplay | null>(null);
  if (!subInit.current) subInit.current = loadSubIssueDisplay();
  const [subOrdering, setSubOrdering] = useState<Ordering>(subInit.current.ordering);
  const [subCompleted, setSubCompleted] = useState<Completed>(subInit.current.completed);
  const [subDisplay, setSubDisplay] = useState<DisplayProps>(subInit.current.display);
  const toggleSubDisplay = (k: DisplayKey) => setSubDisplay((d) => ({ ...d, [k]: !d[k] }));
  useEffect(() => {
    saveSubIssueDisplay({ ordering: subOrdering, completed: subCompleted, display: subDisplay });
  }, [subOrdering, subCompleted, subDisplay]);

  const md = useMemo<Components>(
    () =>
      createMarkdownComponents({
        onActivateLink: m.onOpenLink,
        resolveMention: m.resolveMention ?? (() => undefined),
        resolveUser: makeUserResolver(m.mentionUsers),
      }),
    [m.onOpenLink, m.resolveMention, m.mentionUsers],
  );

  const openProvider = m.url ? () => openUrl(m.url as string).catch(() => gooeyToast.error("Couldn't open the link")) : undefined;
  const estimateOptions = m.estimate != null && !m.estimateOptions.includes(m.estimate)
    ? [...m.estimateOptions, m.estimate].sort((a, b) => a - b)
    : m.estimateOptions;
  const showChildren = m.children.length > 0 || !!m.slots?.addChild;
  const showResources = m.attachments.length > 0 || !!m.slots?.resourcesAside || !!m.slots?.resourcesAdd;
  const showRelations = m.relations.length > 0 || !!m.slots?.relationsAction;

  return (
    <>
      {/* Breadcrumb / action header */}
      <header className="flex min-h-12 items-center gap-2 px-4 py-2 text-[13px]">
        <Box className="size-4 shrink-0 text-muted-foreground" />
        <span className="max-w-[12rem] shrink-0 truncate text-muted-foreground">{m.trail}</span>
        <ChevronRight aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
        <span className="shrink-0 text-muted-foreground">Issues</span>
        <ChevronRight aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
        <span className="shrink-0 font-mono text-xs font-medium text-foreground">{m.identifier}</span>
        <span className="min-w-0 truncate text-muted-foreground">{m.title}</span>
        <div className="ml-auto flex shrink-0 items-center gap-3">
          {/* Description autosave, reported on a lamp: unlit while saving, lit once saved. */}
          <span role="status" aria-live="polite" className="flex items-center gap-1.5 text-[12px]">
            {saveState === "saving" && (
              <>
                <IndicatorLamp tone="off" />
                <span className="text-muted-foreground">saving…</span>
              </>
            )}
            {saveState === "saved" && (
              <>
                <IndicatorLamp tone="success" />
                <span className="text-muted-foreground">saved</span>
              </>
            )}
            {saveState === "error" && (
              <>
                <IndicatorLamp tone="danger" />
                <span className="text-destructive">save failed</span>
              </>
            )}
          </span>
          <div className="flex items-center gap-0.5">
          {mode === "drawer" && (
            <IconBtn title="Open in full page" onClick={() => { openIssueTab(m.id); onClose(); }}>
              <Maximize2 className="size-4" />
            </IconBtn>
          )}
          {openProvider && (
            <IconBtn title={`Open in ${m.providerName}`} onClick={openProvider}>
              <ExternalLink className="size-4" />
            </IconBtn>
          )}
          <Popover
            align="end"
            buttonTitle="More"
            buttonClassName={ICON_BUTTON}
            button={<MoreHorizontal className="size-4" />}
            panelClassName={`w-52 ${MENU_PANEL}`}
          >
            {(close) => (
              <>
                <PopoverItem icon={<Copy className="size-4" />} label="Copy ID" onClick={() => (copyText(m.identifier, "ID"), close())} />
                <PopoverItem icon={<Link2 className="size-4" />} label="Copy link" onClick={() => (copyText(m.url ?? m.identifier, "Link"), close())} />
                {m.branchName && <PopoverItem icon={<GitBranch className="size-4" />} label="Copy git branch name" onClick={() => (copyText(m.branchName as string, "Branch name"), close())} />}
                {openProvider && <PopoverItem icon={<ExternalLink className="size-4" />} label={`Open in ${m.providerName}`} onClick={() => (openProvider(), close())} />}
                {actions?.remove && (
                  <>
                    <div className="h-1" />
                    <PopoverItem
                      icon={<Trash2 className="size-4" />}
                      label={confirmingDelete && actions.removeConfirm ? actions.removeConfirm : "Delete"}
                      danger
                      onClick={() => {
                        if (actions.removeConfirm && !confirmingDelete) {
                          setConfirmingDelete(true);
                          return;
                        }
                        close();
                        actions.remove?.();
                      }}
                    />
                  </>
                )}
              </>
            )}
          </Popover>
          {mode === "drawer" && (
            <IconBtn title="Close" onClick={onClose}>
              <X className="size-4" />
            </IconBtn>
          )}
          </div>
        </div>
      </header>

      {m.notice && (
        <p role="status" className="flex items-center gap-2 px-4 py-2 text-[12px] text-muted-foreground">
          <IndicatorLamp tone={m.notice.tone} />
          {m.notice.text}
        </p>
      )}

      <div className="@container flex min-h-0 flex-1">
        {/* Main column (pb clears the floating dock that overlaps the bottom) */}
        <div className="drawer-scrollbar min-w-0 flex-1 overflow-y-auto pb-24">
          {/* Page mode centers the reading column (Linear-style full-page);
              drawer mode keeps the original padded full-width layout. */}
          <div className={mode === "page" ? "mx-auto max-w-[760px] px-12 pt-8" : "px-7 pt-6"}>
          <textarea
            ref={titleRef}
            rows={1}
            value={title}
            disabled={!editable}
            onChange={(e) => setTitle(e.target.value)}
            onBlur={() => {
              const t = title.trim();
              if (!editable) return;
              if (t && t !== m.title) patch({ title: t });
              else setTitle(m.title);
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                e.currentTarget.blur();
              }
            }}
            aria-label="Issue title"
            className="w-full resize-none overflow-hidden bg-transparent text-2xl font-bold leading-snug tracking-tight text-foreground focus:outline-none disabled:opacity-100"
          />

          {m.parent && (
            <button
              type="button"
              onClick={() => openIssue(m.parent!.id)}
              className="dash-control -mx-1.5 mt-1 flex max-w-full items-center gap-1.5 rounded-md px-1.5 py-0.5 text-[13px] text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
            >
              <span className="shrink-0">Sub-issue of</span>
              <span className="shrink-0 font-mono text-xs font-medium text-foreground">{m.parent.identifier}</span>
              <span className="truncate">{m.parent.title}</span>
            </button>
          )}

          <section className="mt-6">
            <DescriptionEditor
              key={m.id}
              markdown={m.description}
              editable={editable}
              allowAttach={m.allowAttach}
              onSave={async (markdown) => {
                await actions?.saveDescription(markdown);
              }}
              onOpenLink={m.onOpenLink}
              resolveMention={m.resolveMention}
              users={m.mentionUsers}
              onSaveStateChange={setSaveState}
              onSaveError={() => gooeyToast.error("Couldn't save description")}
            />
          </section>

          {showChildren && (
            <DrawerSection
              title="Sub-issues"
              meta={m.children.length > 0 ? `${m.children.filter(({ child, item }) => (item?.stateType ?? child.stateType) === "completed").length}/${m.children.length}` : undefined}
              aside={
                m.children.length > 0 ? (
                <Popover
                  align="end"
                  buttonTitle="Display options"
                  buttonClassName={ICON_BUTTON}
                  button={<SlidersHorizontal className="size-3.5" />}
                  panelClassName="issues-overlay w-72 rounded-lg border border-border bg-popover p-3"
                >
                  {() => (
                    <div className="space-y-3">
                      <DisplayOptions
                        ordering={subOrdering}
                        onOrdering={setSubOrdering}
                        completed={subCompleted}
                        onCompleted={setSubCompleted}
                        display={subDisplay}
                        onToggleDisplay={toggleSubDisplay}
                      />
                    </div>
                  )}
                </Popover>
                ) : undefined
              }
            >
              {m.children.length > 0 && (() => {
                const today = dhakaToday();
                const entries = m.children.filter(({ child, item }) => {
                  const stateType = item?.stateType ?? child.stateType;
                  return subCompleted === "active" ? stateType !== "completed" && stateType !== "canceled" : true;
                });
                const cachedEntries = entries
                  .filter((e) => e.item !== null)
                  .sort((a, b) => compareIssues(a.item!, b.item!, subOrdering));
                const uncachedEntries = entries.filter((e) => e.item === null);
                const ordered = [...cachedEntries, ...uncachedEntries];
                return (
                  <div className="drawer-scrollbar -mx-4 overflow-x-auto">
                    {ordered.map(({ child, item }) =>
                      item ? (
                        <IssueRow
                          key={item.id}
                          issue={item}
                          display={subDisplay}
                          avatar={item.assigneeName ? { name: item.assigneeName } : null}
                          today={today}
                          onOpen={openIssue}
                          onContextMenu={(e) => openMenu(e, item.id)}
                        />
                      ) : (
                        <FallbackChildRow
                          key={child.id}
                          child={child}
                          onOpen={openIssue}
                          onContextMenu={(e) => openMenu(e, child.id)}
                        />
                      )
                    )}
                    {ordered.length === 0 && (
                      <p className="px-4 py-2.5 text-[12px] text-muted-foreground">No sub-issues match the current filter.</p>
                    )}
                    {m.hasMoreChildren && (
                      <p className="px-4 py-2 text-[12px] text-muted-foreground">Showing the first 50 sub-issues.</p>
                    )}
                  </div>
                );
              })()}
              {m.slots?.addChild}
            </DrawerSection>
          )}

          {m.slots?.sections}

          {showResources && (
            <DrawerSection
              title="Resources"
              meta={m.attachments.length > 0 ? `${m.attachments.length}${m.attachmentsTruncated ? "+" : ""}` : undefined}
              aside={m.slots?.resourcesAside}
            >
              {m.attachments.length === 0 && <p className="text-[13px] text-muted-foreground">Nothing attached yet.</p>}
              {m.attachments.length > 0 && (
              <ul className="-mx-4">
                {m.attachments.map((attachment) => (
                  <li key={attachment.id} className="issue-row flex min-w-0 items-center transition-colors hover:bg-accent">
                    <button
                      type="button"
                      onClick={() => setExpandedResource(attachment)}
                      className="dash-control flex min-w-0 flex-1 items-center gap-3 py-2.5 pl-4 pr-2 text-left"
                    >
                      <ResourceIcon url={attachment.url} sourceType={attachment.sourceType} />
                      <span className="min-w-0 flex-1 truncate text-sm font-medium text-foreground">{attachment.title}</span>
                      {attachment.subtitle && <span className="hidden max-w-52 truncate text-[12px] text-muted-foreground sm:inline">{attachment.subtitle}</span>}
                      <span className="shrink-0 text-[12px] tabular-nums text-muted-foreground">{timeAgo(attachment.createdAt)}</span>
                    </button>
                    <Popover
                      align="end"
                      buttonTitle="Resource actions"
                      buttonClassName={`${ICON_BUTTON} mr-2`}
                      button={<MoreHorizontal className="size-4" />}
                      panelClassName={`w-52 ${MENU_PANEL}`}
                    >
                      {(close) => (
                        <ResourceActionsMenu
                          attachment={attachment}
                          actions={actions}
                          close={close}
                          onExpand={() => (setExpandedResource(attachment), close())}
                          onOpenOriginal={() => {
                            close();
                            const external = safeExternalUrl(attachment.url);
                            if (external) openUrl(external).catch(() => gooeyToast.error("Couldn't open the resource"));
                            else gooeyToast.error("Blocked unsafe link");
                          }}
                        />
                      )}
                    </Popover>
                  </li>
                ))}
                {m.attachmentsTruncated && (
                  <li className="px-4 py-2 text-[12px] text-muted-foreground">Showing the first 50 resources.</li>
                )}
              </ul>
              )}
              {m.slots?.resourcesAdd}
            </DrawerSection>
          )}

          {docLinks && <div className="mt-8">{docLinks}</div>}

          {(m.timeline.length > 0 || !!actions?.comment) && (
          <DrawerSection title="Activity">
            <div className="space-y-4">
              <ol className="space-y-3">
                {m.timeline.map((entry) =>
                  entry.event ? (
                    <li key={entry.key} className="flex gap-3">
                      <span className="flex size-6 shrink-0 items-center justify-center text-muted-foreground">
                        {eventIcon(entry.event)}
                      </span>
                      <p className="min-w-0 flex-1 pt-0.5 text-[13px] leading-5 text-muted-foreground">
                        <span className="font-medium text-foreground">{entry.event.actorName ?? m.providerName}</span>{" "}
                        {entry.event.summary}
                        <span className="tabular-nums"> · {timeAgo(entry.event.createdAt)}</span>
                      </p>
                    </li>
                  ) : (
                    <li key={entry.key}>{entry.node}</li>
                  ),
                )}
              </ol>
              {m.hasMoreActivity && (
                <p className="text-[12px] text-muted-foreground">Showing the first 50 history events and comments.</p>
              )}
              {actions?.comment && (
                <div className="mt-4">
                  <CommentComposer
                    key={`composer-${m.id}-${composerKey}`}
                    variant="pinned"
                    submitting={actions.comment.submitting}
                    users={m.mentionUsers}
                    onOpenLink={m.onOpenLink}
                    resolveMention={m.resolveMention}
                    onSubmit={(body) => actions.comment?.submit(body, () => setComposerKey((k) => k + 1))}
                  />
                </div>
              )}
            </div>
          </DrawerSection>
          )}
          </div>
        </div>

        {/* Properties rail — right-click anywhere here for the full issue menu */}
        <aside
          aria-label="Properties"
          className="drawer-scrollbar flex w-[280px] shrink-0 flex-col overflow-y-auto pb-24 @max-[760px]:w-[232px]"
          onContextMenu={(e) => openMenu(e, m.id)}
        >
          <div className="flex items-center justify-end gap-0.5 px-3 pt-1">
            <IconBtn title="Copy link" onClick={() => copyText(m.url ?? m.identifier, "Link")}>
              <Link2 className="size-4" />
            </IconBtn>
            <IconBtn title="Copy ID" onClick={() => copyText(m.identifier, "ID")}>
              <Copy className="size-4" />
            </IconBtn>
            {m.branchName && (
              <IconBtn title="Copy git branch name" onClick={() => copyText(m.branchName as string, "Branch name")}>
                <GitBranch className="size-4" />
              </IconBtn>
            )}
          </div>

          <RailSection title="Properties">
            <RailField
              title="Status"
              icon={<StatusIcon type={m.state.type} color={m.state.color} />}
              label={m.state.name}
              disabled={!editable}
              menu={(close) =>
                m.statuses.map((s) => (
                  <PopoverItem key={s.id} icon={<StatusIcon type={s.type} color={s.color} />} label={s.name} active={s.id === m.state.id} onClick={() => (patch({ stateId: s.id }), close())} />
                ))
              }
            />
            {!m.plain && (
            <>
            <RailField
              title="Priority"
              icon={<PriorityIcon p={m.priority} />}
              label={m.priority > 0 ? PRIORITIES.find((p) => p.value === m.priority)?.label : <Placeholder>Set priority</Placeholder>}
              disabled={!editable}
              menu={(close) =>
                PRIORITIES.map((p) => (
                  <PopoverItem key={p.value} icon={<PriorityIcon p={p.value} />} label={p.label} active={p.value === m.priority} onClick={() => (patch({ priority: p.value }), close())} />
                ))
              }
            />
            <AssigneeSelect
              value={m.assigneeId}
              onChange={(uid) => patch({ assigneeId: uid })}
              users={m.assignees}
              emptyLabel="Unassigned"
              disabled={!editable}
              triggerClassName={FIELD_ROW}
            />
            <RailField
              title="Estimate"
              icon={<Gauge className="size-3.5 text-muted-foreground" />}
              label={m.estimate != null ? `${m.estimate} ${m.estimate === 1 ? "Point" : "Points"}` : <Placeholder>Set estimate</Placeholder>}
              disabled={!editable}
              menu={(close) => (
                <>
                  <PopoverItem icon={<Gauge className="size-4" />} label="No estimate" active={m.estimate == null} onClick={() => (patch({ estimate: null }), close())} />
                  {estimateOptions.map((n) => (
                    <PopoverItem key={n} icon={<Gauge className="size-4" />} label={`${n} ${n === 1 ? "point" : "points"}`} active={m.estimate === n} onClick={() => (patch({ estimate: n }), close())} />
                  ))}
                </>
              )}
            />
            </>
            )}
            {m.cycle && (
              <RailField
                title={m.cycle.title}
                icon={<IterationCcw className="size-3.5 text-muted-foreground" />}
                label={m.cycle.currentLabel ?? <Placeholder>Set {m.cycle.title.toLowerCase()}</Placeholder>}
                disabled={!editable}
                menu={(close) => (
                  <>
                    <PopoverItem icon={<IterationCcw className="size-4" />} label={`No ${m.cycle!.title.toLowerCase()}`} active={!m.cycle!.currentId} onClick={() => (patch({ cycleId: null }), close())} />
                    {m.cycle!.options.length === 0 && <div className="px-2.5 py-1.5 text-[12px] text-muted-foreground">No {m.cycle!.title.toLowerCase()}s</div>}
                    {m.cycle!.options.map((c) => (
                      <PopoverItem key={c.id} icon={<IterationCcw className="size-4" />} label={c.label} active={c.id === m.cycle!.currentId} onClick={() => (patch({ cycleId: c.id }), close())} />
                    ))}
                  </>
                )}
              />
            )}
            <DatePicker value={m.dueDate} onChange={(v) => patch({ dueDate: v })} disabled={!editable} triggerClassName={FIELD_ROW} />
            {m.slots?.properties}
          </RailSection>

          {!m.plain && (
          <RailSection title="Labels">
            <div className="flex flex-wrap items-center gap-1.5 px-2 pb-1">
              {m.labels.map((l) => (
                <span key={l.id} className="flex items-center gap-1.5 rounded-full border border-border px-2 py-0.5 text-[12px] text-foreground">
                  <span className="size-2 rounded-full" style={{ backgroundColor: l.color ?? "var(--muted-foreground)" }} />
                  {l.name}
                </span>
              ))}
              {m.labels.length === 0 && !editable && <span className="text-[13px] text-muted-foreground">No labels</span>}
              {editable && (
                <Popover
                  align="end"
                  buttonTitle="Add label"
                  buttonClassName={`${ICON_BUTTON} size-6`}
                  button={<Plus className="size-3.5" />}
                  panelClassName={MENU_PANEL}
                >
                  {() => {
                    const ids = m.labels.map((x) => x.id);
                    const appliedIds = new Set(ids);
                    const toggle = (labelId: string) =>
                      patch({ labelIds: appliedIds.has(labelId) ? ids.filter((x) => x !== labelId) : [...ids, labelId] });
                    const create = actions?.createLabel;
                    return (
                      <LabelDropdown
                        all={m.labelOptions}
                        appliedIds={appliedIds}
                        onToggle={toggle}
                        onCreate={create ? async (name) => patch({ labelIds: [...ids, await create(name)] }) : undefined}
                      />
                    );
                  }}
                </Popover>
              )}
            </div>
          </RailSection>
          )}

          {m.project && (
            <RailSection title="Project">
              <RailField
                title="Project"
                icon={<Box className="size-3.5 text-muted-foreground" />}
                label={m.project.name ?? <Placeholder>Set project</Placeholder>}
                disabled={!editable}
                menu={(close) => (
                  <>
                    <PopoverItem icon={<Box className="size-4" />} label="No project" active={!m.project!.id} onClick={() => (patch({ projectId: null }), close())} />
                    {m.project!.options.map((p) => (
                      <PopoverItem key={p.id} icon={<Box className="size-4" />} label={p.label} active={p.id === m.project!.id} onClick={() => (patch({ projectId: p.id }), close())} />
                    ))}
                  </>
                )}
              />
            </RailSection>
          )}

          {showRelations && (
            <RailSection title="Related" action={m.slots?.relationsAction}>
              <div className="flex flex-col gap-2 pb-1">
                {m.relations.length === 0 && <p className="px-2 text-[13px] text-muted-foreground">No related issues</p>}
                {groupRelations(m.relations).map(([type, items]) => (
                  <div key={type} className="flex flex-col">
                    {type !== "related" && (
                      <span className="px-2 pb-0.5 text-[12px] font-medium text-muted-foreground">{relationGroupLabel(type)}</span>
                    )}
                    {items.map((relation, index) => (
                      <div key={`${relation.issue.id}-${index}`} className="group flex items-center">
                        <button
                          type="button"
                          onClick={() => openIssue(relation.issue.id)}
                          title={`${relation.issue.identifier} ${relation.issue.title}`}
                          className={FIELD_ROW}
                        >
                          <span className="flex size-3.5 shrink-0 items-center justify-center">
                            {relation.issue.stateType ? (
                              <StatusIcon type={relation.issue.stateType} color={relation.issue.stateColor ?? ""} />
                            ) : (
                              <Link2 className="size-3.5 text-muted-foreground" />
                            )}
                          </span>
                          <span className="truncate">{relation.issue.title}</span>
                        </button>
                        {actions?.removeRelation && (
                          <button
                            type="button"
                            aria-label={`Remove ${relation.issue.identifier}`}
                            onClick={() => actions.removeRelation?.(relation)}
                            className="mr-1 shrink-0 rounded p-1 text-muted-foreground opacity-0 hover:text-destructive focus-visible:opacity-100 group-hover:opacity-100 group-focus-within:opacity-100"
                          >
                            <X className="size-3.5" />
                          </button>
                        )}
                      </div>
                    ))}
                  </div>
                ))}
                {m.hasMoreRelations && <p className="px-2 pt-1 text-[12px] text-muted-foreground">Showing the first 50 relations.</p>}
              </div>
            </RailSection>
          )}

        </aside>
      </div>
      {expandedResource && (
        <ResourceModal
          attachment={expandedResource}
          markdownComponents={md}
          users={m.mentionUsers}
          onClose={() => setExpandedResource(null)}
        />
      )}
    </>
  );
}

function ResourceModal({
  attachment,
  markdownComponents,
  users,
  onClose,
}: {
  attachment: DetailAttachment;
  markdownComponents: Components;
  users: TaskUser[];
  onClose: () => void;
}) {
  const closeRef = useRef<HTMLButtonElement>(null);
  const userMentionPlugin = useMemo(() => createUserMentionRemarkPlugin(users), [users]);
  useEffect(() => {
    closeRef.current?.focus();
  }, []);
  const openOriginal = () => {
    const external = safeExternalUrl(attachment.url);
    if (external) openUrl(external).catch(() => gooeyToast.error("Couldn't open the resource"));
    else gooeyToast.error("Blocked unsafe link");
  };
  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-6"
      data-drawer-resource-modal
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          onClose();
        }
      }}
    >
      <section role="dialog" aria-modal="true" aria-labelledby="resource-modal-title" className="issues-overlay drawer-scrollbar flex max-h-[84vh] w-[min(760px,92vw)] flex-col overflow-hidden rounded-lg border border-border bg-popover">
        <header className="flex items-start gap-3 border-b border-border px-5 py-3.5">
          <div className="min-w-0 flex-1">
            <h2 id="resource-modal-title" className="truncate text-[15px] font-semibold tracking-tight text-foreground">{attachment.title}</h2>
            <p className="mt-0.5 truncate text-[13px] text-muted-foreground">{attachment.subtitle ?? attachment.sourceType ?? "Resource"}</p>
          </div>
          <IconBtn title="Open original" onClick={openOriginal}><ExternalLink className="size-4" /></IconBtn>
          <button ref={closeRef} type="button" aria-label="Close resource" title="Close" onClick={onClose} className={ICON_BUTTON}>
            <X className="size-4" />
          </button>
        </header>
        <div className="drawer-scrollbar min-h-0 overflow-y-auto px-6 py-5">
          {attachment.body ? (
            <div className="astryn-prose max-w-none">
              <ReactMarkdown remarkPlugins={[remarkGfm, userMentionPlugin]} components={markdownComponents} urlTransform={mentionAwareUrlTransform}>{attachment.body}</ReactMarkdown>
            </div>
          ) : (
            <div className="flex flex-wrap items-center gap-x-4 gap-y-3">
              <IndicatorLamp tone="off" />
              <p className="min-w-0 flex-1 text-[13px] text-muted-foreground">This resource does not include expandable content.</p>
              <Button type="button" variant="outline" onClick={openOriginal}>Open original</Button>
            </div>
          )}
        </div>
      </section>
    </div>
  );
}

/** A main-column zone: separated by whitespace only, a 13px title with its reading, and an optional action. */
export function DrawerSection({ title, meta, aside, children }: { title: string; meta?: string; aside?: ReactNode; children: ReactNode }) {
  const [open, setOpen] = useState(true);
  return (
    <section className="mt-8">
      <div className="mb-2 flex min-h-8 items-center gap-2">
        <button
          type="button"
          onClick={() => setOpen((value) => !value)}
          aria-expanded={open}
          className="dash-control -ml-1.5 flex items-center gap-1.5 rounded-md px-1.5 py-1 text-[13px] font-semibold tracking-tight text-foreground transition-colors hover:bg-accent"
        >
          {title}
          {meta && <span className="font-normal tabular-nums text-muted-foreground">{meta}</span>}
          <ChevronDown className={`size-3.5 text-muted-foreground transition-transform ${open ? "" : "-rotate-90"}`} />
        </button>
        {aside && <div className="ml-auto flex items-center">{aside}</div>}
      </div>
      {open && children}
    </section>
  );
}

function IconBtn({ title, onClick, children }: { title: string; onClick: () => void; children: ReactNode }) {
  return (
    <button type="button" title={title} aria-label={title} onClick={onClick} className={ICON_BUTTON}>
      {children}
    </button>
  );
}

/** A rail zone: a muted heading that collapses it, an optional action, then its rows. Zones are separated by whitespace only. */
function RailSection({ title, children, action }: { title: string; children: ReactNode; action?: ReactNode }) {
  const [open, setOpen] = useState(true);
  return (
    <section className="px-3 pt-5">
      <div className="flex min-h-7 items-center gap-1 px-1">
        <button
          type="button"
          aria-expanded={open}
          onClick={() => setOpen((o) => !o)}
          className="dash-control group/heading flex flex-1 items-center gap-1 rounded-md px-1 py-0.5 text-left text-[13px] text-muted-foreground transition-colors hover:text-foreground"
        >
          {title}
          <ChevronDown className={`size-3.5 transition-all group-hover/heading:opacity-100 group-focus-visible/heading:opacity-100 ${open ? "opacity-0" : "-rotate-90 opacity-100"}`} />
        </button>
        {action}
      </div>
      {open && <div className="mt-0.5">{children}</div>}
    </section>
  );
}

/** Muted placeholder text for an empty property ("Set priority"). */
function Placeholder({ children }: { children: ReactNode }) {
  return <span className="text-muted-foreground">{children}</span>;
}

/** A clickable property row that opens a portal dropdown (read-only when disabled). */
export function RailField({ title, icon, label, menu, disabled }: { title: string; icon: ReactNode; label: ReactNode; menu: (close: () => void) => ReactNode; disabled?: boolean }) {
  // Fixed-width, centered icon slot so every row's label starts at the same x
  // regardless of the leading icon's intrinsic size (e.g. the priority bars
  // vs the 14px status icon) — keeps the rail's labels in one clean column.
  const content = (
    <>
      <span className="flex size-3.5 shrink-0 items-center justify-center">{icon}</span>
      <span className="truncate">{label}</span>
    </>
  );
  if (disabled) {
    return <div title={title} className="flex min-w-0 items-center gap-2 px-2 py-1.5 text-[13px] text-foreground">{content}</div>;
  }
  return (
    <Popover
      align="end"
      buttonTitle={title}
      buttonClassName={FIELD_ROW}
      panelClassName={`max-h-[18rem] w-60 overflow-y-auto ${MENU_PANEL}`}
      button={<span className="flex min-w-0 items-center gap-2">{content}</span>}
    >
      {menu}
    </Popover>
  );
}
