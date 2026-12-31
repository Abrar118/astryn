import { useConnectionStatus } from "@/lib/queries";
import { useWorkspace } from "@/lib/tabs";
import { requestSettingsSection } from "@/features/settings/settingsSection";
import { SetupState } from "@/components/SetupState";
import {
  Fragment,
  useEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
  type ReactNode,
} from "react";
import {
  DndContext,
  DragOverlay,
  KeyboardSensor,
  PointerSensor,
  pointerWithin,
  useDraggable,
  useDroppable,
  useSensor,
  useSensors,
  type DragEndEvent,
  type DragStartEvent,
} from "@dnd-kit/core";
import { useSearchParams } from "react-router-dom";
import {
  Box,
  CalendarDays,
  ChartGantt,
  ChevronDown,
  Gauge,
  GitPullRequest,
  IterationCcw,
  LayoutGrid,
  Link2,
  List as ListIcon,
  Milestone,
  RotateCcw,
  SlidersHorizontal,
  Table2,
} from "lucide-react";
import {
  useActiveTrackers,
  useTaskFilterOptions,
  useTaskStatuses,
  useTasks,
  useTaskUsers,
  useUpdateTask,
  useViewer,
} from "@/lib/taskQueries";
import { ME, TRACKER_ADAPTERS, isReadOnly, positionOf, trackerOf, type TaskPatch, type TrackerId } from "@/lib/tracker";
import { useLocalTree } from "@/lib/localTaskQueries";
import { MODULES, useModules } from "@/lib/modules";
import { dhakaDateFromTimestamp, dhakaToday, isOverdue } from "@/lib/dates";
import type { IssueListItem, IssueFilters, LocalSpace, LocalTask, UpdateIssuePatch, WorkflowState } from "@/lib/commands";
import { assigneeChoices } from "@/features/calendar/FilterBar";
import { dropPosition, nestTasks } from "./rowOrder";
import { isClosed } from "@/features/local-tasks/localTaskModel";
import { QuickAdd } from "@/features/local-tasks/QuickAdd";
import { SprintDialog } from "@/features/local-tasks/SprintDialog";
import { TaskSidebar } from "@/features/local-tasks/TaskSidebar";
import { WorkflowDialog, type WorkflowScope } from "@/features/local-tasks/WorkflowDialog";
import { Avatar } from "@/components/Avatar";
import { AssigneeSelect } from "@/components/AssigneeSelect";
import { useIssueMenu } from "./IssueContextMenu";
import {
  DEFAULT_DISPLAY,
  VIEW_KEY,
  parseViewConfig,
  pruneFilters,
  type Completed,
  type DisplayProps,
  type GroupBy,
  type Ordering,
  type Source,
  type ViewConfig,
  type ViewMode,
} from "./viewConfig";
import {
  IssueRow,
  LabelPills,
  Pill,
  PriorityIcon,
  compareIssues,
  cycleText,
  dueLabel,
  fmtDate,
  PRIORITY_COLORS,
  PRIORITY_LABELS,
  PRIORITY_ORDER,
  stateRank,
} from "./IssueRow";
import { IndicatorLamp } from "@/components/IndicatorLamp";
import { StatusIcon } from "../drawer/issueGlyphs";
import { DisplayOptions, LampToggle, OptionRow, miniSelect } from "./DisplayOptions";
import { SourceSelect } from "./SourceSelect";
import { CalendarView } from "./views/CalendarView";
import { TableView } from "./views/TableView";
import { TimelineView } from "./views/TimelineView";

/** Layout choices in the Display panel. */
const LAYOUTS = [
  ["list", ListIcon, "List"],
  ["board", LayoutGrid, "Board"],
  ["table", Table2, "Table"],
  ["calendar", CalendarDays, "Calendar"],
  ["timeline", ChartGantt, "Timeline"],
] as const;

function isTyping(target: EventTarget | null): boolean {
  const el = target as HTMLElement | null;
  if (!el) return false;
  return ["INPUT", "TEXTAREA", "SELECT"].includes(el.tagName) || el.isContentEditable;
}

/** Toolbar filter controls: a quiet outline control on the faceplate. */
const TOOL_CONTROL =
  "dash-control flex h-7 items-center gap-1.5 rounded-md border-0 bg-muted px-2 text-[12px] text-foreground transition-colors hover:bg-accent disabled:cursor-not-allowed disabled:opacity-60";

function loadConfig(key: string): ViewConfig {
  return parseViewConfig(localStorage.getItem(key));
}

// ── Grouping & ordering ──────────────────────────────────────────────────────

type Group = { key: string; label: string; color?: string; type?: string; issues: IssueListItem[]; rank: number };

function groupIssues(
  issues: IssueListItem[],
  by: GroupBy,
  usersById: Map<string, string>,
  states: WorkflowState[],
  /** Jira alone: one column per board column, in the board's order (unknown statuses last). */
  boardOrder = false,
): Group[] {
  if (by === "none") return [{ key: "all", label: "All issues", issues, rank: 0 }];
  const map = new Map<string, Group>();
  const columnOf = new Map<string, string>();
  if (by === "status") {
    for (const state of states) {
      const column = boardOrder && state.column ? state.column : state.name;
      columnOf.set(state.id, column);
      if (!map.has(column)) {
        map.set(column, {
          key: column,
          label: column,
          color: state.color,
          type: state.type,
          issues: [],
          rank: boardOrder && state.rank != null ? state.rank : stateRank(state.type, state.name),
        });
      }
    }
  }
  for (const i of issues) {
    let key: string;
    let label: string;
    let color: string | undefined;
    let type: string | undefined;
    let rank: number;
    if (by === "status") {
      const column = boardOrder && i.stateId ? columnOf.get(i.stateId) : undefined;
      key = column ?? (i.stateName || i.stateType || "none");
      label = column ?? (i.stateName || "No status");
      color = i.stateColor || undefined;
      type = i.stateType;
      rank = (boardOrder ? 1000 : 0) + stateRank(i.stateType, i.stateName);
    } else if (by === "assignee") {
      key = i.assigneeId ?? "none";
      label = i.assigneeName || (i.assigneeId ? usersById.get(i.assigneeId) ?? "Unknown" : "No assignee");
      rank = i.assigneeId ? 0 : 9;
    } else if (by === "priority") {
      key = String(i.priority);
      label = PRIORITY_LABELS[i.priority] ?? "No priority";
      color = PRIORITY_COLORS[i.priority];
      rank = PRIORITY_ORDER.indexOf(i.priority);
    } else {
      key = i.projectId ?? "none";
      label = i.projectName || "No project";
      rank = i.projectId ? 0 : 9;
    }
    let g = map.get(key);
    if (!g) {
      g = { key, label, color, type, issues: [], rank };
      map.set(key, g);
    }
    g.issues.push(i);
  }
  return [...map.values()].sort((a, b) => a.rank - b.rank || a.label.localeCompare(b.label));
}

// ── Rows & cards ─────────────────────────────────────────────────────────────

type AvatarInfo = { name: string; avatarUrl?: string | null } | null;

/** Pure visual for a board card (used both in columns and the drag overlay). */
function BoardCardView({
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
    <>
      <div className="mb-1.5 flex items-center justify-between">
        <span className="font-mono text-xs text-muted-foreground">{display.id ? issue.identifier : ""}</span>
        {display.assignee &&
          (avatar ? (
            <Avatar name={avatar.name} src={avatar.avatarUrl} size={18} />
          ) : (
            <span className="size-[18px] shrink-0 rounded-full border border-dashed border-border" />
          ))}
      </div>
      <div className="mb-2 line-clamp-2 text-[13px] font-medium leading-snug text-foreground">{issue.title}</div>
      {display.labels && issue.labels.length > 0 && (
        <div className="mb-2">
          <LabelPills labels={issue.labels} max={3} />
        </div>
      )}
      <div className="flex flex-wrap items-center gap-2">
        {display.priority && <PriorityIcon p={issue.priority} />}
        {display.project && issue.projectName && (
          <Pill>
            <Box className="size-3" />
            <span className="max-w-32 truncate">{issue.projectName}</span>
          </Pill>
        )}
        {display.milestone && issue.milestoneName && (
          <Pill>
            <Milestone className="size-3" />
            <span className="max-w-28 truncate">{issue.milestoneName}</span>
          </Pill>
        )}
        {display.cycle && cycle && (
          <Pill>
            <IterationCcw className="size-3" />
            {cycle}
          </Pill>
        )}
        {display.estimate && issue.estimate != null && (
          <Pill>
            <Gauge className="size-3" />
            {issue.estimate}
          </Pill>
        )}
        {display.pullRequests && issue.prCount > 0 && (
          <Pill>
            <GitPullRequest className="size-3" />
            {issue.prCount}{issue.attachmentsTruncated ? "+" : ""}
          </Pill>
        )}
        {display.links && issue.linkCount > 0 && (
          <Pill>
            <Link2 className="size-3" />
            {issue.linkCount}{issue.attachmentsTruncated ? "+" : ""}
          </Pill>
        )}
        {display.dueDate && issue.dueDate && (
          <Pill className={overdue ? "text-destructive" : ""}>
            {overdue ? <IndicatorLamp tone="danger" className="mx-0.5 size-1.5" /> : <CalendarDays className="size-3" />}
            {dueLabel(issue.dueDate, today)}
          </Pill>
        )}
      </div>
      {display.created && (
        <div className="mt-2 text-[12px] tabular-nums text-muted-foreground">Created {fmtDate(dhakaDateFromTimestamp(issue.createdAt))}</div>
      )}
    </>
  );
}

/** A Jira sprint's filter id: its number, which the Rust cache stores as the task's cycle number. */
const jiraSprintKey = (t: IssueListItem): string | null =>
  trackerOf(t.id) === "jira" && t.cycleNumber != null ? `jr_sprint_${t.cycleNumber}` : null;

const CARD_CLASS = "rounded-xl bg-card p-3 transition-colors hover:bg-accent";

/** A draggable board card (@dnd-kit). Disabled groupings render it click-only. */
function BoardCard({
  issue,
  display,
  avatar,
  today,
  disabled,
  onOpen,
  onContextMenu,
}: {
  issue: IssueListItem;
  display: DisplayProps;
  avatar: AvatarInfo;
  today: string;
  disabled: boolean;
  onOpen: (id: string) => void;
  onContextMenu: (e: ReactMouseEvent) => void;
}) {
  const { attributes, listeners, setNodeRef, isDragging } = useDraggable({ id: issue.id, disabled });
  const drop = useDroppable({ id: `card:${issue.id}`, disabled });
  return (
    <div
      ref={(el) => {
        setNodeRef(el);
        drop.setNodeRef(el);
      }}
      {...attributes}
      {...listeners}
      // Enter opens the card; Space (the sensor's key) picks it up to move.
      onKeyDown={(e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          onOpen(issue.id);
          return;
        }
        listeners?.onKeyDown?.(e);
      }}
      onClick={() => onOpen(issue.id)}
      onContextMenu={onContextMenu}
      style={{ touchAction: "none" }}
      className={`select-none ${disabled ? "cursor-pointer" : "cursor-grab active:cursor-grabbing"} ${CARD_CLASS} ${
        isDragging ? "opacity-40" : ""
      }`}
    >
      <BoardCardView issue={issue} display={display} avatar={avatar} today={today} />
    </div>
  );
}

/** A list row that can be dragged to reorder (and dropped on to be placed before). Static when `disabled`. */
function ReorderRow({
  id,
  disabled,
  onOpen,
  children,
}: {
  id: string;
  disabled: boolean;
  onOpen: (id: string) => void;
  children: ReactNode;
}) {
  const { attributes, listeners, setNodeRef, isDragging } = useDraggable({ id, disabled });
  const drop = useDroppable({ id: `card:${id}`, disabled });
  if (disabled) return <>{children}</>;
  return (
    <div
      ref={(el) => {
        setNodeRef(el);
        drop.setNodeRef(el);
      }}
      {...attributes}
      {...listeners}
      // Enter opens the row; Space (the sensor's key) picks it up to move.
      onKeyDown={(e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          onOpen(id);
          return;
        }
        listeners?.onKeyDown?.(e);
      }}
      data-drop={(drop.isOver && !isDragging) || undefined}
      className={`${isDragging ? "opacity-40" : ""} data-[drop]:shadow-[inset_0_2px_0_var(--ring)]`}
    >
      {children}
    </div>
  );
}

/** A list group is a drop target too, so a row can be dropped at the end of a group. */
function ListGroup({ id, children }: { id: string; children: ReactNode }) {
  const { setNodeRef } = useDroppable({ id });
  return <div ref={setNodeRef}>{children}</div>;
}

/** A droppable board column. */
function BoardColumn({ group, children }: { group: Group; children: ReactNode }) {
  const { setNodeRef, isOver } = useDroppable({ id: group.key });
  return (
    <div
      ref={setNodeRef}
      className={`flex w-80 shrink-0 flex-col rounded-xl transition-colors ${
        isOver ? "bg-accent/40" : ""
      }`}
    >
      <div className="flex items-center gap-2 px-3 py-3 text-[13px] font-semibold text-foreground">
        <GroupHeading group={group} />
      </div>
      <div className="drawer-scrollbar flex flex-col gap-2 overflow-y-auto px-2.5 pb-4">{children}</div>
    </div>
  );
}

function GroupHeading({ group }: { group: Group }) {
  return (
    <>
      {group.type ? (
        <StatusIcon type={group.type} color={group.color || "var(--muted-foreground)"} />
      ) : group.color ? (
        <span className="size-2 rounded-full" style={{ backgroundColor: group.color }} />
      ) : null}
      <span className="truncate">{group.label}</span>
      <span className="font-normal tabular-nums text-muted-foreground">{group.issues.length}</span>
    </>
  );
}

// ── Options popover ──────────────────────────────────────────────────────────

function Popover({
  trigger,
  buttonClassName,
  children,
}: {
  trigger: (open: boolean) => ReactNode;
  buttonClassName: string;
  children: (close: () => void) => ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const onDoc = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && setOpen(false);
    document.addEventListener("mousedown", onDoc);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDoc);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);
  return (
    <div className="relative" ref={ref}>
      <button type="button" aria-expanded={open} onClick={() => setOpen((o) => !o)} className={buttonClassName}>
        {trigger(open)}
      </button>
      {open && (
        <div className="glass absolute right-0 z-30 mt-1 w-72 rounded-xl p-3">
          {children(() => setOpen(false))}
        </div>
      )}
    </div>
  );
}

// ── View ─────────────────────────────────────────────────────────────────────

/**
 * The Tickets page. With `lockedSource` it shows only that tracker (the
 * "Google Tasks" view) and keeps its own saved display config, so it never
 * overwrites the main page's source.
 */
export function IssuesView({ lockedSource }: { lockedSource?: TrackerId } = {}) {
  const storeKey = lockedSource ? `${VIEW_KEY}:${lockedSource}` : VIEW_KEY;
  const linearStatus = useConnectionStatus();
  const { setActiveView } = useWorkspace();
  const today = dhakaToday();
  const activeTrackers = useActiveTrackers();
  const { isScreenOn } = useModules();
  const trackers = lockedSource ? activeTrackers : activeTrackers.filter((t) => isScreenOn("list", t));
  const viewer = useViewer();
  const { data: issues } = useTasks({});
  const { data: filterOpts } = useTaskFilterOptions();
  const { data: allUsers } = useTaskUsers();
  const { data: allStates } = useTaskStatuses();
  const { data: tree } = useLocalTree();
  const update = useUpdateTask();
  const { openMenu } = useIssueMenu();
  const [, setParams] = useSearchParams();

  const cfg = useRef<ViewConfig | null>(null);
  if (!cfg.current) cfg.current = loadConfig(storeKey);
  const [filters, setFilters] = useState<IssueFilters>(cfg.current.filters);
  const [groupBy, setGroupBy] = useState<GroupBy>(cfg.current.groupBy);
  const [viewMode, setViewMode] = useState<ViewMode>(cfg.current.viewMode);
  const [source, setSource] = useState<Source>(cfg.current.source);
  const [ordering, setOrdering] = useState<Ordering>(cfg.current.ordering);
  const [completed, setCompleted] = useState<Completed>(cfg.current.completed);
  const [showSubIssues, setShowSubIssues] = useState(cfg.current.showSubIssues);
  const [display, setDisplay] = useState<DisplayProps>(cfg.current.display);
  const [collapsed, setCollapsed] = useState<Record<string, boolean>>({});
  // Folded parents in the list: keyed by task id, so sub-tasks start shown.
  const [folded, setFolded] = useState<Record<string, boolean>>({});
  const [activeCardId, setActiveCardId] = useState<string | null>(null);
  const [sprintId, setSprintId] = useState<string | null>(null);
  const [addSignal, setAddSignal] = useState(0);
  const [workflow, setWorkflow] = useState<WorkflowScope | null>(null);
  const [sprintSpace, setSprintSpace] = useState<LocalSpace | null>(null);
  // distance:5 so a plain click opens the drawer instead of starting a drag.
  const sensors = useSensors(
    useSensor(PointerSensor, { activationConstraint: { distance: 5 } }),
    // Space picks up and drops a card or row; Enter stays free to open it.
    useSensor(KeyboardSensor, { keyboardCodes: { start: ["Space"], cancel: ["Escape"], end: ["Space"] } }),
  );

  // The trackers whose tasks show: one when the saved source is still active, else all of them.
  const trackerKey = trackers.join();
  const sourceNow: Source = lockedSource ?? (source !== "all" && trackers.includes(source) ? source : "all");
  const selected = useMemo(
    () => (sourceNow === "all" ? trackers : trackers.includes(sourceNow) ? [sourceNow] : []),
    [sourceNow, trackerKey],
  );
  const linearOnly = selected.length === 1 && selected[0] === "linear";
  const localSelected = selected.includes("local-tasks");
  // Jira alone: statuses group into the board's own columns, in the board's order.
  const jiraOnly = selected.length === 1 && selected[0] === "jira";
  // Google Tasks alone: no assignee, priority or projects, and its lists are the scope.
  const googleOnly = selected.length === 1 && selected[0] === "google-tasks";

  const users = useMemo(() => (allUsers ?? []).filter((u) => selected.includes(u.tracker)), [allUsers, selected]);
  const assigneeOptions = useMemo(
    () => assigneeChoices(users, viewer.viewerIds, viewer.name),
    [users, viewer.viewerIds, viewer.name],
  );
  const teams = useMemo(
    () => filterOpts?.teams.filter((t) => selected.includes(trackerOf(t.id))),
    [filterOpts, selected],
  );
  const projects = useMemo(
    () => filterOpts?.projects.filter((p) => selected.includes(trackerOf(p.id))),
    [filterOpts, selected],
  );
  const workflowStates = useMemo(
    () => (allStates ?? []).filter((state) => selected.includes(trackerOf(state.id))),
    [allStates, selected],
  );

  // Filters persist by raw tracker id, so a workspace or source switch can leave one
  // pointing at an entity that no longer exists — which filters the list down to
  // nothing with no visible cause. Drop those once the option lists have loaded.
  useEffect(() => {
    setFilters((f) => pruneFilters(f, { teams, projects, users: users.length ? assigneeOptions : undefined }));
  }, [teams, projects, users, assigneeOptions]);

  // Persist the view config (filters + display options) across reloads/launches.
  useEffect(() => {
    try {
      localStorage.setItem(
        storeKey,
        JSON.stringify({ filters, groupBy, viewMode, source, ordering, completed, showSubIssues, display }),
      );
    } catch {
      // Storage unavailable — keep in-memory state only.
    }
  }, [storeKey, filters, groupBy, viewMode, source, ordering, completed, showSubIssues, display]);

  // A saved filter pointing at a tracker that is off here must not hide the rest.
  const activeFilterTeam = filters.teamId && selected.includes(trackerOf(filters.teamId)) ? filters.teamId : undefined;
  const activeFilterProject = filters.projectId && selected.includes(trackerOf(filters.projectId)) ? filters.projectId : undefined;
  const activeFilterAssignee =
    filters.assigneeId && (filters.assigneeId === ME || selected.includes(trackerOf(filters.assigneeId)))
      ? filters.assigneeId
      : undefined;

  // Local tasks: the sidebar's list is the team filter; a sprint narrows it further.
  const scopeListId = tree?.lists.some((l) => l.id === activeFilterTeam) ? activeFilterTeam ?? null : null;
  const scopeList = tree?.lists.find((l) => l.id === scopeListId);
  const sprints = tree?.sprints.filter((s) => s.spaceId === scopeList?.spaceId) ?? [];
  // Jira sprints ride the cycle fields; they are listed from the tasks themselves, newest first.
  const jiraSprints = useMemo(() => {
    const seen = new Map<string, { id: string; name: string; n: number }>();
    for (const t of issues ?? []) {
      const key = jiraSprintKey(t);
      if (!key || !t.cycleName || t.cycleNumber == null) continue;
      if (activeFilterTeam && t.teamId !== activeFilterTeam) continue;
      seen.set(key, { id: key, name: t.cycleName, n: t.cycleNumber });
    }
    return selected.includes("jira") ? [...seen.values()].sort((a, b) => b.n - a.n) : [];
  }, [issues, selected, activeFilterTeam]);
  const sprintOptions = [...sprints.map((s) => ({ id: s.id, name: s.name })), ...jiraSprints];
  const activeSprint = sprintOptions.some((s) => s.id === sprintId) ? sprintId : null;
  const addListId = scopeListId ?? tree?.lists[0]?.id ?? null;
  // Adding is offered only where the tracker that owns the target list can create.
  const canAdd = localSelected && !!addListId && TRACKER_ADAPTERS[trackerOf(addListId)].capabilities.create;
  // Google Tasks alone: add to the list being filtered to, else the first list.
  const googleLists = teams?.filter((t) => trackerOf(t.id) === "google-tasks") ?? [];
  const addGoogleListId = googleOnly ? googleLists.find((l) => l.id === activeFilterTeam)?.id ?? googleLists[0]?.id ?? null : null;
  const canAddGoogle = !!addGoogleListId && TRACKER_ADAPTERS["google-tasks"].capabilities.create;
  // The list new tasks go to, whichever tracker owns it.
  const addTarget = canAdd ? addListId : canAddGoogle ? addGoogleListId : null;
  const openCounts = useMemo(() => {
    const m = new Map<string, number>();
    for (const t of issues ?? []) {
      if (trackerOf(t.id) === "local-tasks" && !isClosed(t) && t.teamId) m.set(t.teamId, (m.get(t.teamId) ?? 0) + 1);
    }
    return m;
  }, [issues]);

  // N adds a task, like the inline "Add task" row.
  useEffect(() => {
    if (!addTarget) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "n" || e.metaKey || e.ctrlKey || e.altKey || isTyping(e.target)) return;
      if (document.querySelector("[data-command-shortcut-blocker], [data-popover-open]")) return;
      e.preventDefault();
      setAddSignal((n) => n + 1);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [addTarget]);

  const usersById = useMemo(() => new Map(users.map((u) => [u.id, u.name])), [users]);
  const avatarOf = (id: string | null): AvatarInfo => {
    if (!id) return null;
    const u = users.find((x) => x.id === id);
    return u ? { name: u.name, avatarUrl: u.avatarUrl } : null;
  };

  const visible = useMemo(() => {
    // "Me" is one entry for every tracker; with no viewer known yet it filters nothing.
    const mine = viewer.viewerIds;
    const assignee = activeFilterAssignee === ME && mine.length === 0 ? undefined : activeFilterAssignee;
    let arr = (issues ?? []).filter(
      (i) =>
        selected.includes(trackerOf(i.id)) &&
        (!activeFilterTeam || i.teamId === activeFilterTeam) &&
        (!assignee || (assignee === ME ? mine.includes(i.assigneeId ?? "") : i.assigneeId === assignee)) &&
        (!activeFilterProject || i.projectId === activeFilterProject) &&
        (!activeSprint || ((i as LocalTask).sprintId ?? jiraSprintKey(i)) === activeSprint),
    );
    if (completed === "active") arr = arr.filter((i) => i.stateType !== "completed" && i.stateType !== "canceled");
    if (!showSubIssues) arr = arr.filter((i) => !i.parentId);
    return arr;
  }, [issues, selected, activeFilterTeam, activeFilterAssignee, activeFilterProject, viewer.viewerIds, activeSprint, completed, showSubIssues]);

  const groups = useMemo(() => {
    const applicableStates = workflowStates.filter((state) => !activeFilterTeam || state.teamId === activeFilterTeam);
    const gs = groupIssues(visible, groupBy, usersById, applicableStates, jiraOnly);
    // Hand-ordered trackers break ties by `position`; the sort is stable for the rest.
    for (const g of gs) g.issues.sort((a, b) => compareIssues(a, b, ordering) || (positionOf(a) ?? 0) - (positionOf(b) ?? 0));
    return gs;
  }, [visible, groupBy, ordering, usersById, workflowStates, activeFilterTeam, jiraOnly]);

  const open = (id: string) => setParams({ issue: id });

  // ── Board drag & drop ──────────────────────────────────────────────────────
  // Dropping a card into another column applies the patch implied by the current
  // grouping. Status is team-scoped (a Linear team, a local list), so we resolve
  // the target stateId from the states of the task's OWN team with that name.
  const statesByTeamName = useMemo(() => {
    const m = new Map<string, string>();
    for (const state of workflowStates) {
      m.set(`${state.teamId}::${state.name}`, state.id);
    }
    return m;
  }, [workflowStates]);
  const dndEnabled = groupBy === "status" || groupBy === "assignee" || groupBy === "priority";
  const canReorder = (id: string) => TRACKER_ADAPTERS[trackerOf(id)].capabilities.reorder;
  const canNest = (t: { id: string }) => TRACKER_ADAPTERS[trackerOf(t.id)].capabilities.nestSubtasks;
  // A status group's inline add: the status of that name in the list tasks are added to.
  const addStatusId = (g: Group) =>
    addTarget && groupBy === "status" ? statesByTeamName.get(`${addTarget}::${g.label}`) : undefined;

  const patchForDrop = (issue: IssueListItem, g: Group): UpdateIssuePatch | null => {
    if (groupBy === "assignee") {
      const target = g.key === "none" ? null : g.key;
      return issue.assigneeId === target ? null : { assigneeId: target };
    }
    if (groupBy === "priority") {
      const target = Number(g.key);
      return issue.priority === target ? null : { priority: target };
    }
    if (groupBy === "status") {
      const stateId = issue.teamId ? statesByTeamName.get(`${issue.teamId}::${g.label}`) : undefined;
      return !stateId || stateId === issue.stateId ? null : { stateId };
    }
    return null;
  };

  // Card drag via @dnd-kit: dropping a card on another column applies the patch
  // implied by the current grouping. Cards are non-draggable when the grouping
  // doesn't map to a mutation (project / none); a click always opens the drawer.
  const activeCard = activeCardId ? (issues ?? []).find((i) => i.id === activeCardId) ?? null : null;

  const onBoardDragStart = (e: DragStartEvent) => setActiveCardId(e.active.id as string);

  // Dropping on a column (or group) moves the task there; dropping on a card also places it
  // before that card, for trackers that order by hand. Others only ever change group.
  const onBoardDragEnd = (e: DragEndEvent) => {
    setActiveCardId(null);
    const { active, over } = e;
    if (!over) return;
    const id = String(active.id);
    const overId = String(over.id);
    const onCard = overId.startsWith("card:");
    const targetId = onCard ? overId.slice(5) : null;
    if (targetId === id) return;
    const target = groups.find((g) => (onCard ? g.issues.some((i) => i.id === targetId) : g.key === overId));
    const issue = (issues ?? []).find((i) => i.id === id);
    if (!target || !issue) return;
    const move = patchForDrop(issue, target);
    const reorder = canReorder(id) && (!!move || (onCard && target.issues.some((i) => i.id === id)) || !onCard);
    if (!move && !reorder) return;
    const patch: TaskPatch = { ...move };
    if (reorder) {
      const peers = target.issues.filter((i) => i.id !== id && trackerOf(i.id) === trackerOf(id));
      patch.position = dropPosition(peers, targetId);
    }
    update.mutate({ id, patch });
  };

  const reset = () => {
    setGroupBy("status");
    setViewMode("list");
    setOrdering("status");
    setCompleted("all");
    setShowSubIssues(true);
    setDisplay(DEFAULT_DISPLAY);
  };

  const sel = `${TOOL_CONTROL} appearance-none pr-7`;
  const viewProps = {
    tasks: visible,
    today,
    onOpen: open,
    onMenu: (e: ReactMouseEvent, id: string) => openMenu(e, id),
  };

  if (linearOnly && linearStatus.data?.state === "not_configured") {
    return (
      <SetupState
        title="Tickets"
        message="Connect Linear to list your workspace's tickets here."
        action="Connect Linear"
        onAction={() => {
          requestSettingsSection("linear");
          setActiveView("settings");
        }}
      />
    );
  }

  return (
    <div className="lt-surface flex h-full min-h-0">
      {localSelected && tree && (
        <TaskSidebar
          tree={tree}
          selectedListId={scopeListId}
          foreignScope={!!activeFilterTeam && !scopeListId}
          openCounts={openCounts}
          onSelect={(id) => {
            setFilters((f) => ({ ...f, teamId: id ?? undefined }));
            setSprintId(null);
          }}
          actions={{ onWorkflow: setWorkflow, onSprints: setSprintSpace }}
        />
      )}
      <div className="flex h-full min-w-0 flex-1 flex-col bg-background">
        {/* Header: the page heading with its count as a reading, then the filters */}
        <div className="flex flex-wrap items-center gap-x-2 gap-y-2 px-4 pt-4 pb-3">
          <h1 className="mr-3 flex items-baseline gap-2 text-[20px] font-semibold tracking-tight text-foreground">
            {lockedSource ? MODULES[lockedSource].name : "Tickets"}
            <span className="dash-numeral text-[20px] text-muted-foreground" aria-label={`${visible.length} shown`}>
              {visible.length}
            </span>
          </h1>
          {trackers.length > 1 && !lockedSource && (
            <SourceSelect value={sourceNow} trackers={trackers} onChange={setSource} triggerClassName={TOOL_CONTROL} />
          )}
          {!googleOnly && (
            <AssigneeSelect
              value={activeFilterAssignee ?? null}
              onChange={(id) => setFilters((f) => ({ ...f, assigneeId: id ?? undefined }))}
              users={assigneeOptions}
              meId={ME}
              emptyLabel="All assignees"
              triggerClassName={TOOL_CONTROL}
            />
          )}
          <div className="relative">
            <select
              aria-label={googleOnly ? "List" : "Team"}
              className={sel}
              value={activeFilterTeam ?? "__all"}
              onChange={(e) => setFilters((f) => ({ ...f, teamId: e.target.value === "__all" ? undefined : e.target.value }))}
            >
              <option value="__all">{googleOnly ? "All lists" : "All teams"}</option>
              {teams?.map((t) => (
                <option key={t.id} value={t.id}>{t.key}</option>
              ))}
            </select>
            <ChevronDown className="pointer-events-none absolute right-2 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground" />
          </div>
          {!googleOnly && (
            <div className="relative">
              <select
                aria-label="Project"
                className={sel}
                value={activeFilterProject ?? "__all"}
                onChange={(e) => setFilters((f) => ({ ...f, projectId: e.target.value === "__all" ? undefined : e.target.value }))}
              >
                <option value="__all">All projects</option>
                {projects?.map((p) => (
                  <option key={p.id} value={p.id}>{p.name}</option>
                ))}
              </select>
              <ChevronDown className="pointer-events-none absolute right-2 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground" />
            </div>
          )}
          {sprintOptions.length > 0 && (
            <div className="relative">
              <select
                aria-label="Sprint"
                className={sel}
                value={activeSprint ?? ""}
                onChange={(e) => setSprintId(e.target.value || null)}
              >
                <option value="">All sprints</option>
                {sprintOptions.map((sp) => (
                  <option key={sp.id} value={sp.id}>{sp.name}</option>
                ))}
              </select>
              <ChevronDown className="pointer-events-none absolute right-2 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground" />
            </div>
          )}

          <div className="ml-auto">
            <Popover
              buttonClassName={TOOL_CONTROL}
              trigger={() => (
                <>
                  <SlidersHorizontal className="size-3.5 text-muted-foreground" /> Display
                </>
              )}
            >
              {() => (
                <div className="flex flex-col gap-3 text-[12px]">
                  {/* Layout: the active side sits on the faceplate */}
                  <div role="group" aria-label="Layout" className="grid grid-cols-3 gap-0.5 rounded-md bg-sidebar p-0.5">
                    {LAYOUTS.map(([mode, Icon, label]) => (
                      <button
                        key={mode}
                        type="button"
                        aria-pressed={viewMode === mode}
                        onClick={() => setViewMode(mode)}
                        className={`dash-control flex items-center justify-center gap-1.5 rounded-[6px] px-2 py-1 transition-colors ${
                          viewMode === mode ? "bg-popover text-foreground" : "text-muted-foreground hover:text-foreground"
                        }`}
                      >
                        <Icon className="size-3.5" /> {label}
                      </button>
                    ))}
                  </div>

                  <div className="flex flex-col gap-2 pt-2">
                    {(viewMode === "list" || viewMode === "board") && (
                    <OptionRow label={viewMode === "board" ? "columns" : "grouping"}>
                      <select
                        aria-label={viewMode === "board" ? "Columns" : "Grouping"}
                        className={miniSelect}
                        value={groupBy}
                        onChange={(e) => setGroupBy(e.target.value as GroupBy)}
                      >
                        <option value="status">Status</option>
                        {!googleOnly && (
                          <>
                            <option value="assignee">Assignee</option>
                            <option value="priority">Priority</option>
                            <option value="project">Project</option>
                          </>
                        )}
                        <option value="none">None</option>
                      </select>
                    </OptionRow>
                    )}
                    <DisplayOptions
                      ordering={ordering}
                      onOrdering={setOrdering}
                      completed={completed}
                      onCompleted={setCompleted}
                      display={display}
                      onToggleDisplay={(k) => setDisplay((d) => ({ ...d, [k]: !d[k] }))}
                    />
                    <LampToggle className="-mx-1.5" label="show sub-issues" on={showSubIssues} onClick={() => setShowSubIssues((v) => !v)} />
                  </div>

                  <div className="flex justify-end pt-2">
                    <button
                      type="button"
                      onClick={reset}
                      className="dash-control flex items-center gap-1 rounded-md px-1.5 py-1 text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                    >
                      <RotateCcw className="size-3" /> Reset
                    </button>
                  </div>
                </div>
              )}
            </Popover>
          </div>
        </div>

        {addTarget && (
          <div className="px-1 pb-1">
            <QuickAdd
              base={{ listId: addTarget }}
              label={canAdd ? "Add local task (N)" : "Add task (N)"}
              autoOpen={addSignal}
            />
          </div>
        )}

        {/* Content: rows straight on the faceplate, divided by hairlines */}
        <div className="min-h-0 flex-1 overflow-hidden">
          {visible.length === 0 ? (
            <div className="flex items-start gap-3 px-4 py-6">
              <IndicatorLamp tone="off" className="mt-1.5" />
              <div>
                <p className="text-[13px] font-medium text-foreground">No issues</p>
                <p className="mt-0.5 text-[13px] text-muted-foreground">Sync to populate, or relax the filters.</p>
              </div>
            </div>
          ) : viewMode === "list" || viewMode === "board" ? (
            <DndContext
              sensors={sensors}
              collisionDetection={pointerWithin}
              onDragStart={onBoardDragStart}
              onDragEnd={onBoardDragEnd}
              onDragCancel={() => setActiveCardId(null)}
            >
              {viewMode === "list" ? (
                // Vertical scroll only; each IssueRow scrolls horizontally on its own
                // (so a narrow split pane never shifts the whole list / clips the left).
                <div className="drawer-scrollbar h-full overflow-y-auto pb-6">
                  {groups.map((g) => {
                    const { roots, kids } = nestTasks(g.issues, canNest);
                    const nests = g.issues.some(canNest);
                    const statusId = addStatusId(g);
                    const renderRow = (i: IssueListItem, depth: number) => {
                      const sub = kids.get(i.id) ?? [];
                      return (
                        <Fragment key={i.id}>
                          <ReorderRow id={i.id} disabled={!canReorder(i.id)} onOpen={open}>
                            <IssueRow
                              issue={i}
                              display={display}
                              avatar={avatarOf(i.assigneeId)}
                              onOpen={open}
                              onContextMenu={(e) => openMenu(e, i.id)}
                              today={today}
                              nest={
                                nests
                                  ? { depth, childCount: sub.length, expanded: !folded[i.id], onToggle: () => setFolded((f) => ({ ...f, [i.id]: !f[i.id] })) }
                                  : undefined
                              }
                            />
                          </ReorderRow>
                          {!folded[i.id] && sub.map((k) => renderRow(k, depth + 1))}
                        </Fragment>
                      );
                    };
                    return (
                      <ListGroup key={g.key} id={g.key}>
                        <button
                          type="button"
                          aria-expanded={!collapsed[g.key]}
                          onClick={() => setCollapsed((c) => ({ ...c, [g.key]: !c[g.key] }))}
                          className="issues-group dash-control sticky top-0 z-10 flex w-full items-center gap-2 bg-card px-4 py-2.5 text-[13px] font-semibold text-foreground"
                        >
                          <ChevronDown className={`size-3.5 text-muted-foreground transition-transform ${collapsed[g.key] ? "-rotate-90" : ""}`} />
                          <GroupHeading group={g} />
                        </button>
                        {!collapsed[g.key] && (
                          <>
                            {roots.map((i) => renderRow(i, 0))}
                            {statusId && <QuickAdd base={{ listId: addTarget as string, statusId }} className="rounded-none pl-[42px]" />}
                          </>
                        )}
                      </ListGroup>
                    );
                  })}
                </div>
              ) : (
                // Cards sit one lightness step above the faceplate; columns are
                // separated by a single hairline rather than a gap.
                <div className="drawer-scrollbar flex h-full gap-2 overflow-x-auto bg-background px-2">
                  {groups.map((g) => {
                    const statusId = addStatusId(g);
                    return (
                      <BoardColumn key={g.key} group={g}>
                        {g.issues.map((i) => (
                          <BoardCard
                            key={i.id}
                            issue={i}
                            display={display}
                            avatar={avatarOf(i.assigneeId)}
                            today={today}
                            disabled={(!dndEnabled && !canReorder(i.id)) || isReadOnly(i.id)}
                            onOpen={open}
                            onContextMenu={(e) => openMenu(e, i.id)}
                          />
                        ))}
                        {statusId && <QuickAdd base={{ listId: addTarget as string, statusId }} />}
                      </BoardColumn>
                    );
                  })}
                </div>
              )}
              <DragOverlay dropAnimation={null}>
                {activeCard ? (
                  <div className={`${CARD_CLASS} issues-overlay w-72 cursor-grabbing`}>
                    <BoardCardView issue={activeCard} display={display} avatar={avatarOf(activeCard.assigneeId)} today={today} />
                  </div>
                ) : null}
              </DragOverlay>
            </DndContext>
          ) : viewMode === "table" ? (
            <TableView {...viewProps} />
          ) : viewMode === "calendar" ? (
            <CalendarView {...viewProps} />
          ) : (
            <TimelineView {...viewProps} />
          )}
        </div>
      </div>
      {workflow && tree && <WorkflowDialog scope={workflow} tree={tree} onClose={() => setWorkflow(null)} />}
      {sprintSpace && tree && (
        <SprintDialog spaceId={sprintSpace.id} spaceName={sprintSpace.name} tree={tree} onClose={() => setSprintSpace(null)} />
      )}
    </div>
  );
}
