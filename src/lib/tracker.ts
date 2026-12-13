/**
 * Tracker-neutral task model (module spec 3). Calendar, This Week,
 * Dependencies, the task drawer, Reports and the Dashboard read tasks through
 * this registry so several trackers (Linear, local tasks, …) can be merged.
 * See docs/superpowers/specs/2026-10-28-swappable-tracker-design.md.
 */
import {
  createGoogleTask,
  createIssueRelation,
  createLocalRelation,
  createLocalTask,
  deleteGoogleTask,
  deleteIssue,
  deleteLocalTask,
  getJiraMe,
  getMe,
  listGoogleTasks,
  listGoogleTasksCalendar,
  listGoogleTasksFilterOptions,
  listGoogleTasksStatuses,
  listGoogleTasksUnscheduled,
  listCalendarIssues,
  listJiraCalendar,
  listJiraFilterOptions,
  listJiraRelations,
  listJiraStatuses,
  listJiraTasks,
  listJiraUnscheduled,
  listJiraUsers,
  listFilterOptions,
  listIssues,
  listLocalCalendar,
  listLocalFilterOptions,
  listLocalRelations,
  listLocalStatuses,
  listLocalTasks,
  listLocalUnscheduled,
  listRelations,
  listUnscheduled,
  listUsers,
  listWorkflowStates,
  updateGoogleTask,
  updateIssue,
  updateLocalTask,
  type CalendarIssue,
  type FilterOptions,
  type GoogleTaskDetail,
  type IssueDetailResult,
  type IssueFilters,
  type IssueListItem,
  type LiveDetail,
  type LocalTaskDetail,
  type Me,
  type ModuleId,
  type NewTask,
  type Relation,
  type RelationType,
  type UpdateIssuePatch,
  type User,
  type WorkflowState,
} from "./commands";

/**
 * Every tracker the app can merge: the modules that provide the `tracker`
 * capability (`TRACKER_MODULES` in modules.ts, checked against the adapters by
 * a test). Ids of non-Linear trackers carry a prefix (see `trackerOf`).
 */
export type TrackerId = Extract<ModuleId, "linear" | "local-tasks" | "jira" | "google-tasks">;

/** Local-task ids (tasks, lists, statuses, …) start with this. */
export const LOCAL_PREFIX = "lt_";
/** Google Tasks ids (tasks, task lists) start with this; the Tasks API's own ids follow it. */
export const GOOGLE_PREFIX = "gt_";
/** The Google Tasks viewer: every Google task is the signed-in user's own and carries this assignee id. */
export const GOOGLE_ME = "gt_me";
/** Jira ids (issues, projects, statuses, users) start with this; the display identifier stays the Jira key. */
export const JIRA_PREFIX = "jr_";
/** The local tracker's viewer: local tasks "assigned to me" carry this assignee id. */
export const LOCAL_ME = "lt_me";

/** A task row. Field meanings are tracker-neutral (team = workflow scope, cycle = iteration, …). */
export type Task = IssueListItem;
/** A task's sort position among its peers; only trackers that order by hand (local tasks) set one. */
export const positionOf = (t: Task): number | null => (t as Task & { position?: number }).position ?? null;
/** A task's start date; only trackers that have one (local tasks) set it. */
export const startDateOf = (t: Task): string | null => (t as Task & { startDate?: string | null }).startDate ?? null;
/** The light row the calendar and unscheduled rail render. */
export type TaskSummary = CalendarIssue;
export type TaskRelation = Relation;
/** A status; `type` is its category and `teamId` the workflow scope that owns it. */
export type TaskStatus = WorkflowState;
/** The neutral patch; `startDate`/`position` only apply to trackers that have them (local tasks). */
export type TaskPatch = UpdateIssuePatch & { startDate?: string | null; position?: number };
/** `assigneeId` may be `ME`, meaning "the viewer, in every tracker". */
export type TaskFilters = IssueFilters;
export type StatusCategory = "triage" | "backlog" | "unstarted" | "started" | "completed" | "canceled";

/** Filter sentinel: assigned to the viewer of each tracker. */
export const ME = "@me";

/** The tracker that owns a task (or user/status) id. Linear ids are bare; other trackers prefix theirs. */
export function trackerOf(id: string): TrackerId {
  if (id.startsWith(LOCAL_PREFIX)) return "local-tasks";
  if (id.startsWith(GOOGLE_PREFIX)) return "google-tasks";
  return id.startsWith(JIRA_PREFIX) ? "jira" : "linear";
}

/** True for tasks whose tracker is view-only (Jira): no editing affordance, nothing optimistic. */
export const isReadOnly = (id: string): boolean => TRACKER_ADAPTERS[trackerOf(id)].readOnly;

/** The rejection a read-only tracker gives any write that slips past the UI. */
export const READ_ONLY_MESSAGE = "This tracker is read-only. Make changes in the tracker itself.";

/**
 * Concrete filters for one tracker: `ME` becomes that tracker's viewer id.
 * Null when the tracker has no known viewer, i.e. nothing of it can be "mine".
 */
export function resolveFilters(
  tracker: TrackerId,
  filters: TaskFilters,
  viewerIds: Partial<Record<TrackerId, string>>,
): TaskFilters | null {
  if (filters.assigneeId !== ME) return filters;
  const viewer = viewerIds[tracker];
  return viewer ? { ...filters, assigneeId: viewer } : null;
}

/**
 * Concrete filters for every tracker. When `ME` is asked for but no tracker
 * knows its viewer (e.g. Linear's identity isn't cached yet), the assignee
 * filter is dropped rather than showing an empty screen.
 */
export function resolveAllFilters(
  trackers: TrackerId[],
  filters: TaskFilters,
  viewerIds: Partial<Record<TrackerId, string>>,
): [TrackerId, TaskFilters][] {
  if (filters.assigneeId === ME && !trackers.some((t) => viewerIds[t])) {
    const { assigneeId: _ignored, ...rest } = filters;
    return trackers.map((t) => [t, rest]);
  }
  return trackers.flatMap((t) => {
    const f = resolveFilters(t, filters, viewerIds);
    return f ? [[t, f] as [TrackerId, TaskFilters]] : [];
  });
}

/** What a tracker's tasks can do on the Issues page; the page offers a control only when the owner can. */
export type TrackerCapabilities = {
  /** Tasks carry a `position` and can be dragged into a new order. */
  reorder: boolean;
  /** Sub-tasks nest under their parent in the list view. */
  nestSubtasks: boolean;
  /** New tasks can be created inline, in a status group. */
  create: boolean;
  /**
   * Tasks carry a priority, an assignee, labels and an estimate. Google Tasks has
   * none of them, so its detail and menus leave those controls out.
   */
  richFields: boolean;
};

export type TrackerAdapter = {
  /** View-only tracker: the UI offers no edits and the write methods reject. */
  readOnly: boolean;
  capabilities: TrackerCapabilities;
  listTasks: (filters: TaskFilters) => Promise<Task[]>;
  listCalendar: (args: { start: string; end: string } & TaskFilters) => Promise<TaskSummary[]>;
  listUnscheduled: (filters: TaskFilters) => Promise<TaskSummary[]>;
  listRelations: () => Promise<TaskRelation[]>;
  listFilterOptions: () => Promise<FilterOptions>;
  listStatuses: () => Promise<TaskStatus[]>;
  listUsers: () => Promise<User[]>;
  /** The viewer query; Linear's lives at `["me"]` (comments and sync use it too). */
  viewerKey: readonly unknown[];
  getViewer: () => Promise<Me | null>;
  update: (id: string, patch: TaskPatch) => Promise<unknown>;
  remove: (id: string) => Promise<void>;
  /** Create a task (inline add); only meaningful where `capabilities.create`. */
  create: (input: NewTask) => Promise<unknown>;
  createRelation: (taskId: string, relatedId: string, type: RelationType) => Promise<void>;
  /** Where the task drawer caches this tracker's detail. */
  detailKey: (id: string) => readonly unknown[];
  /** Apply a patch to that cached detail, for optimistic edits. Pure. */
  patchDetail: (cached: unknown, patch: TaskPatch) => unknown;
};

/** Merge a patch's changed fields into a cached Linear detail result (any branch). */
export function patchLinearDetail(cached: unknown, patch: TaskPatch): IssueDetailResult {
  const result = cached as IssueDetailResult;
  const d = { ...(result.detail as Record<string, unknown>) };
  if (patch.title !== undefined) d.title = patch.title;
  if (patch.priority !== undefined) d.priority = patch.priority;
  if (patch.dueDate !== undefined) d.dueDate = patch.dueDate;
  if (patch.assigneeId !== undefined) d.assigneeId = patch.assigneeId;
  if (patch.description !== undefined) d.description = patch.description;
  if (patch.stateId !== undefined) {
    d.stateId = patch.stateId;
    if (result.source === "live") {
      const st = (result.detail as LiveDetail).teamStates.find((s) => s.id === patch.stateId);
      if (st) { d.stateName = st.name; d.stateType = st.type; d.stateColor = st.color; }
    }
  }
  return { ...result, detail: d } as IssueDetailResult;
}

/** Merge a patch's changed fields into a cached Google task detail (only the fields Google Tasks has). */
export function patchGoogleDetail(cached: unknown, patch: TaskPatch): GoogleTaskDetail {
  const d: GoogleTaskDetail = { ...(cached as GoogleTaskDetail) };
  if (patch.title !== undefined) d.title = patch.title;
  if (patch.dueDate !== undefined) d.dueDate = patch.dueDate;
  if (patch.description !== undefined) d.description = patch.description;
  if (patch.stateId !== undefined) {
    const st = d.statuses.find((s) => s.id === patch.stateId);
    if (st) {
      d.stateId = st.id;
      d.stateName = st.name;
      d.stateType = st.type;
      d.stateColor = st.color;
    }
  }
  return d;
}

/** Merge a patch's changed fields into a cached local-task detail. */
export function patchLocalDetail(cached: unknown, patch: TaskPatch): LocalTaskDetail {
  const d: LocalTaskDetail = { ...(cached as LocalTaskDetail) };
  if (patch.title !== undefined) d.title = patch.title;
  if (patch.priority !== undefined) d.priority = patch.priority;
  if (patch.dueDate !== undefined) d.dueDate = patch.dueDate;
  if (patch.startDate !== undefined) d.startDate = patch.startDate;
  if (patch.description !== undefined) d.description = patch.description;
  if (patch.estimate !== undefined) d.estimate = patch.estimate;
  if (patch.assigneeId !== undefined) {
    d.assigneeId = patch.assigneeId;
    d.assigneeName = patch.assigneeId ? "Me" : null;
  }
  if (patch.stateId !== undefined) {
    const st = d.statuses.find((s) => s.id === patch.stateId);
    if (st) {
      d.stateId = st.id;
      d.stateName = st.name;
      d.stateType = st.category;
      d.stateColor = st.color;
    }
  }
  return d;
}

// Bindings are wrapped so the commands are only touched when called (tests mock them partially).
export const TRACKER_ADAPTERS: Record<TrackerId, TrackerAdapter> = {
  linear: {
    readOnly: false,
    capabilities: { reorder: false, nestSubtasks: false, create: false, richFields: true },
    create: () => Promise.reject("Linear issues are created from Linear."),
    listTasks: (f) => listIssues(f),
    listCalendar: (a) => listCalendarIssues(a),
    listUnscheduled: (f) => listUnscheduled(f),
    listRelations: () => listRelations(),
    listFilterOptions: () => listFilterOptions(),
    listStatuses: () => listWorkflowStates(),
    listUsers: () => listUsers(),
    viewerKey: ["me"],
    getViewer: () => getMe(),
    update: (id, patch) => updateIssue(id, patch),
    remove: (id) => deleteIssue(id),
    createRelation: (taskId, relatedId, type) => createIssueRelation(taskId, relatedId, type),
    detailKey: (id) => ["issue", id],
    patchDetail: patchLinearDetail,
  },
  jira: {
    readOnly: true,
    capabilities: { reorder: false, nestSubtasks: false, create: false, richFields: true },
    create: () => Promise.reject(READ_ONLY_MESSAGE),
    listTasks: (f) => listJiraTasks(f),
    listCalendar: (a) => listJiraCalendar(a),
    listUnscheduled: (f) => listJiraUnscheduled(f),
    listRelations: () => listJiraRelations(),
    listFilterOptions: () => listJiraFilterOptions(),
    listStatuses: () => listJiraStatuses(),
    listUsers: () => listJiraUsers(),
    viewerKey: ["jira", "viewer"],
    getViewer: () => getJiraMe(),
    update: () => Promise.reject(READ_ONLY_MESSAGE),
    remove: () => Promise.reject(READ_ONLY_MESSAGE),
    createRelation: () => Promise.reject(READ_ONLY_MESSAGE),
    detailKey: (id) => ["jira-issue", id],
    patchDetail: (cached) => cached,
  },
  "local-tasks": {
    readOnly: false,
    capabilities: { reorder: true, nestSubtasks: true, create: true, richFields: true },
    create: (input) => createLocalTask(input),
    listTasks: (f) => listLocalTasks(f),
    listCalendar: (a) => listLocalCalendar(a),
    listUnscheduled: (f) => listLocalUnscheduled(f),
    listRelations: () => listLocalRelations(),
    listFilterOptions: () => listLocalFilterOptions(),
    listStatuses: () => listLocalStatuses(),
    listUsers: async () => [{ id: LOCAL_ME, name: "Me" }],
    viewerKey: ["local-tasks", "viewer"],
    // No display name: the greeting keeps another tracker's name or stays generic.
    getViewer: async () => ({ viewerId: LOCAL_ME, viewerName: "" }),
    update: (id, patch) => updateLocalTask(id, patch),
    remove: (id) => deleteLocalTask(id),
    createRelation: (taskId, relatedId, type) =>
      type === "duplicate"
        ? Promise.reject("Local tasks can be linked as blocking or related.")
        : createLocalRelation(taskId, relatedId, type),
    detailKey: (id) => ["local-task", id],
    patchDetail: patchLocalDetail,
  },
  "google-tasks": {
    readOnly: false,
    // Google orders by an opaque key and `tasks.move` needs a sibling id, not a position.
    capabilities: { reorder: false, nestSubtasks: true, create: true, richFields: false },
    listTasks: (f) => listGoogleTasks(f),
    listCalendar: (a) => listGoogleTasksCalendar(a),
    listUnscheduled: (f) => listGoogleTasksUnscheduled(f),
    listRelations: async () => [],
    listFilterOptions: () => listGoogleTasksFilterOptions(),
    listStatuses: () => listGoogleTasksStatuses(),
    // No other users: the "me" entry comes from the viewer.
    listUsers: async () => [],
    viewerKey: ["google-tasks", "viewer"],
    getViewer: async () => ({ viewerId: GOOGLE_ME, viewerName: "" }),
    update: (id, patch) => updateGoogleTask(id, patch),
    remove: (id) => deleteGoogleTask(id),
    create: (input) => createGoogleTask(input),
    createRelation: () => Promise.reject("Google Tasks can't link tasks."),
    detailKey: (id) => ["google-task", id],
    patchDetail: patchGoogleDetail,
  },
};
