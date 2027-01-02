import type { ComponentType } from "react";
import {
  BitbucketIcon,
  ClickUpIcon,
  GitHubIcon,
  GitLabIcon,
  GmailIcon,
  GoogleCalendarIcon,
  GoogleChatIcon,
  GoogleDriveIcon,
  GoogleTasksIcon,
  JiraIcon,
  LinearIcon,
  SlackIcon,
  TeamsIcon,
} from "@/components/BrandIcons";
import { useQuery } from "@tanstack/react-query";
import {
  BookText,
  BrainCircuit,
  Calendar,
  FolderOpen,
  GraduationCap,
  LayoutDashboard,
  Link2,
  List,
  ListTodo,
  Newspaper,
  NotebookPen,
  Settings as SettingsIcon,
  SquareCheck,
} from "lucide-react";
import { listModules, type Capability, type ModuleId, type ModulesView, type ScreenId, type ScreenSwitch } from "@/lib/commands";
import type { Tab, ViewKind } from "@/lib/paneModel";
import { trackerOf, type TrackerId } from "@/lib/tracker";

export type NavView = Exclude<ViewKind, "issue">;

/** Any icon a view or module shows: a Lucide glyph or a brand mark. */
export type IconComponent = ComponentType<{ className?: string }>;

/**
 * A view's owner: one module, the app core, or `{ anyOf }` — shown while any
 * active module provides one of those capabilities. Adding a provider of a
 * capability needs no change here; a new capability joins an `anyOf` list.
 * A module list (Settings only) is owned by any of those modules, e.g. the Google account.
 */
export type ViewOwner = ModuleId | ModuleId[] | "core" | { anyOf: Capability[] };

const TRACKER: ViewOwner = { anyOf: ["tracker"] };
/** Tasks and Google Calendar events share the Calendar screen. */
const PLANNER: ViewOwner = { anyOf: ["tracker", "calendar"] };

/** The one view registry: label, icon and owner for every navigable view. */
export const VIEW_META: Record<NavView, { label: string; icon: IconComponent; module: ViewOwner }> = {
  dashboard: { label: "Today", icon: LayoutDashboard, module: "core" },
  calendar: { label: "Calendar", icon: Calendar, module: PLANNER },
  list: { label: "Tickets", icon: List, module: TRACKER },
  "google-tasks": { label: "Google Tasks", icon: GoogleTasksIcon, module: "google-tasks" },
  prs: { label: "GitHub PRs", icon: GitHubIcon, module: "github" },
  "bitbucket-prs": { label: "Bitbucket PRs", icon: BitbucketIcon, module: "bitbucket" },
  "gitlab-mrs": { label: "GitLab MRs", icon: GitLabIcon, module: "gitlab" },
  docs: { label: "Docs", icon: BookText, module: "docs" },
  reports: { label: "Reports", icon: NotebookPen, module: "reports" },
  news: { label: "News", icon: Newspaper, module: "news" },
  files: { label: "Files", icon: FolderOpen, module: "files" },
  settings: { label: "Settings", icon: SettingsIcon, module: "core" },
};

export const NAV_VIEWS = Object.keys(VIEW_META) as NavView[];

/** Screens the owner can switch off on top of their module. Calendar, Dashboard and Settings always stay on. */
export const SWITCHABLE_SCREENS: ScreenId[] = ["list"];

export type IsActive = (id: ModuleId) => boolean;

export function ownerActive(owner: ViewOwner, isActive: IsActive): boolean {
  if (owner === "core") return true;
  if (typeof owner === "string") return isActive(owner);
  if (Array.isArray(owner)) return owner.some(isActive);
  return MODULE_IDS.some((id) => isActive(id) && MODULES[id].provides.some((c) => owner.anyOf.includes(c)));
}

export type NavPlaceId = "today" | "work" | "calendar" | "news" | "docs" | "files" | "settings";

/** One of the six sidebar places: a named group of navigable screens. */
export type NavPlace = {
  id: NavPlaceId;
  label: string;
  icon: IconComponent;
  views: readonly NavView[];
  /** Main sidebar list vs. the bottom utility footer. */
  section: "main" | "footer";
};

/** The one navigation table: every navigable screen belongs to one sidebar place. */
export const NAV_PLACES: readonly NavPlace[] = [
  { id: "today", label: "Today", icon: LayoutDashboard, views: ["dashboard", "reports"], section: "main" },
  { id: "work", label: "Work", icon: SquareCheck, views: ["list", "google-tasks", "prs", "gitlab-mrs", "bitbucket-prs"], section: "main" },
  { id: "calendar", label: "Calendar", icon: Calendar, views: ["calendar"], section: "main" },
  { id: "news", label: "News", icon: Newspaper, views: ["news"], section: "main" },
  { id: "docs", label: "Docs", icon: BookText, views: ["docs"], section: "main" },
  { id: "files", label: "Files", icon: FolderOpen, views: ["files"], section: "main" },
  { id: "settings", label: "Settings", icon: SettingsIcon, views: ["settings"], section: "footer" },
];

export type SidebarEntry = { place: NavPlace; views: NavView[] };

/** Active sidebar places in display order. A place is omitted when none of its screens is on. */
export function sidebarEntries(views: readonly NavView[]): SidebarEntry[] {
  const entries: SidebarEntry[] = [];
  for (const place of NAV_PLACES) {
    const members = place.views.filter((v) => views.includes(v));
    if (members.length > 0) entries.push({ place, views: members });
  }
  return entries;
}

/** The sidebar place that owns `view`, or null for non-place views (an issue tab). */
export function placeForView(view: ViewKind): NavPlace | null {
  if (view === "issue") return null;
  return NAV_PLACES.find((p) => p.views.includes(view)) ?? null;
}

/** True unless the `(module, screen)` pair is switched off. */
export function screenOnFor(
  screen: ScreenId,
  module: ModuleId,
  disabledScreens: readonly ScreenSwitch[] = [],
): boolean {
  return !disabledScreens.some((d) => d.module === module && d.screen === screen);
}

function isSwitchableScreen(view: NavView): view is ScreenId {
  return (SWITCHABLE_SCREENS as readonly string[]).includes(view);
}

export function visibleViews(isActive: IsActive, disabledScreens: readonly ScreenSwitch[] = []): NavView[] {
  return NAV_VIEWS.filter((v) => viewActive(v, isActive, disabledScreens));
}

/**
 * A view is shown when its owner is active; a switchable screen stays shown
 * while any active module that owns it has it switched on.
 * Issue views need a tracker; use `tabActive` when the tab (and so its task) is known.
 */
export function viewActive(
  view: ViewKind,
  isActive: IsActive,
  disabledScreens: readonly ScreenSwitch[] = [],
): boolean {
  if (view === "issue") return ownerActive(TRACKER, isActive);
  if (isSwitchableScreen(view)) {
    return MODULE_IDS.some(
      (id) => isActive(id) && screenListedUnder(view, id) && screenOnFor(view, id, disabledScreens),
    );
  }
  return ownerActive(VIEW_META[view].module, isActive);
}

/** A task tab stays open only while the tracker that owns its task is on. */
export function tabActive(tab: Tab, isActive: IsActive, disabledScreens: readonly ScreenSwitch[] = []): boolean {
  if (tab.view === "issue" && tab.issueId) return isActive(trackerOf(tab.issueId));
  return viewActive(tab.view, isActive, disabledScreens);
}

type ModuleDef = {
  kind: "provider" | "feature";
  provides: Capability[];
  requires: Capability[];
  optional: Capability[];
  name: string;
  icon: IconComponent;
  description: string;
  /** What "Remove data" deletes. */
  removes: string[];
  /** Shown in the remove-data confirmation when the data exists nowhere else. */
  warning?: string;
};

/**
 * The one definition per module: the TS mirror of the Rust manifest (kind,
 * capabilities) plus its user-facing name, icon and copy. Order is display order.
 */
export const MODULES: Record<ModuleId, ModuleDef> = {
  linear: { kind: "provider", provides: ["tracker", "notifications"], requires: [], optional: [], name: "Linear", icon: LinearIcon, description: "Issues and calendar; the assistant also reads your Linear notifications.", removes: ["Linear API key", "cached issues"] },
  github: { kind: "provider", provides: ["code-host", "docs-source"], requires: [], optional: [], name: "GitHub", icon: GitHubIcon, description: "Pull requests and repository documentation.", removes: ["GitHub token", "favorite repositories", "cached pull requests", "cached docs files"] },
  slack: { kind: "provider", provides: ["chat"], requires: [], optional: [], name: "Slack", icon: SlackIcon, description: "Read by the assistant and notifications: messages and mentions from your workspace.", removes: ["Slack token and cookie", "cached Slack messages"] },
  llm: {
    kind: "provider",
    provides: ["llm"],
    requires: [],
    optional: [],
    name: "Assistant",
    icon: BrainCircuit,
    description: "Your assistant on this computer, and report write-ups.",
    removes: [
      "model server address, model name and key",
      "assistant chats, memories, reminders, approvals and briefs",
      "allowed project folders and session history",
      "paired phones and phone settings",
    ],
  },
  docs: { kind: "feature", provides: [], requires: [], optional: ["docs-source"], name: "Docs", icon: BookText, description: "Docs from GitHub repositories, ClickUp Docs, Google Drive and local folders, and doc links on tasks.", removes: ["documentation sources (your local files are kept)", "cached docs", "doc links on tasks"] },
  reports: { kind: "feature", provides: [], requires: ["tracker"], optional: ["code-host", "llm"], name: "Reports", icon: NotebookPen, description: "Daily scrum and weekly review.", removes: [] },
  news: {
    kind: "feature",
    provides: [],
    requires: [],
    optional: [],
    name: "News",
    icon: Newspaper,
    description: "News from 48 sources, grouped into stories, with neutral summaries.",
    removes: ["cached news articles and stories", "saved stories and summaries", "cached news images"],
  },
  "link-previews": { kind: "feature", provides: [], requires: [], optional: [], name: "Link previews", icon: Link2, description: "Rich previews for pasted links.", removes: [] },
  "local-tasks": {
    kind: "provider",
    provides: ["tracker"],
    requires: [],
    optional: [],
    name: "Local tasks",
    icon: ListTodo,
    description: "Spaces, lists and sprints kept on this computer — no account needed.",
    removes: ["all local spaces, lists and tasks", "their workflows, sprints and labels"],
    warning: "These tasks exist only on this computer. A final backup is saved to the backups folder first.",
  },
  jira: { kind: "provider", provides: ["tracker"], requires: [], optional: [], name: "Jira", icon: JiraIcon, description: "Read-only Jira Cloud tickets in Issues and Calendar.", removes: ["Jira API token", "site, email and chosen projects", "cached Jira tickets"] },
  bitbucket: { kind: "provider", provides: ["code-host"], requires: [], optional: [], name: "Bitbucket", icon: BitbucketIcon, description: "Pull requests from Bitbucket Cloud.", removes: ["Bitbucket email and API token", "favorite repositories", "cached pull requests"] },
  gitlab: { kind: "provider", provides: ["code-host"], requires: [], optional: [], name: "GitLab", icon: GitLabIcon, description: "Merge requests from GitLab.", removes: ["GitLab token", "favorite repositories", "cached merge requests", "the saved GitLab host"] },
  clickup: { kind: "provider", provides: ["docs-source"], requires: [], optional: [], name: "ClickUp", icon: ClickUpIcon, description: "ClickUp Docs as a documentation source.", removes: ["ClickUp token", "cached ClickUp Doc pages"] },
  teams: { kind: "provider", provides: ["chat"], requires: [], optional: [], name: "Microsoft Teams", icon: TeamsIcon, description: "Read by the assistant and notifications: unread chats and mentions from Teams.", removes: ["Teams sign-in", "app registration settings", "cached Teams messages"] },
  "google-tasks": { kind: "provider", provides: ["tracker"], requires: [], optional: [], name: "Google Tasks", icon: GoogleTasksIcon, description: "Your Google Tasks lists as an editable tracker: Issues and Calendar.", removes: ["cached task lists and tasks (they stay in Google; your Google sign-in is kept, sign out in Settings, Google)"] },
  "google-calendar": { kind: "provider", provides: ["calendar"], requires: [], optional: [], name: "Google Calendar", icon: GoogleCalendarIcon, description: "Your Google Calendar events beside tasks on Calendar.", removes: ["cached events", "which calendars are shown (your Google sign-in is kept; sign out in Settings, Google)"] },
  "google-drive": { kind: "provider", provides: ["docs-source"], requires: [], optional: [], name: "Google Drive", icon: GoogleDriveIcon, description: "Google Docs, Slides, Markdown and text files in the Drive folders you pick, as a documentation source. Slides give their text only, no pictures.", removes: ["cached Google Docs and their search index (the folders you picked stay; your Google sign-in is kept)"] },
  "google-chat": { kind: "provider", provides: ["chat"], requires: [], optional: [], name: "Google Chat", icon: GoogleChatIcon, description: "Read by the assistant and notifications: unread spaces, DMs, mentions and threads from Google Chat.", removes: ["cached Google Chat messages (your Google sign-in is kept; sign out in Settings, Google)"] },
  gmail: { kind: "provider", provides: ["mail"], requires: [], optional: [], name: "Gmail", icon: GmailIcon, description: "Read by the assistant and notifications. Keeps the text of the last 30 days of inbox and sent mail on this computer.", removes: ["cached mail, including the message text of the last 30 days (your Google sign-in is kept; sign out in Settings, Google)"] },
  files: { kind: "feature", provides: [], requires: [], optional: ["llm"], name: "Files", icon: FolderOpen, description: "Open and edit files in folders you pick: Markdown, text, LaTeX and PDF.", removes: ["the list of picked folders, change history and notes (your files are kept)"] },
  "google-classroom": { kind: "provider", provides: [], requires: [], optional: [], name: "Google Classroom", icon: GraduationCap, description: "Lets the assistant read your classes, work, due dates, grades and announcements. Read-only, fetched when you ask.", removes: [] },
};

export const MODULE_IDS = Object.keys(MODULES) as ModuleId[];

/** The modules that provide `cap`, in display order. */
export const providersOf = (cap: Capability): ModuleId[] => MODULE_IDS.filter((id) => MODULES[id].provides.includes(cap));

/** The modules that provide the `tracker` capability — the one list of trackers. */
export const TRACKER_MODULES = providersOf("tracker") as TrackerId[];

/** Whether a switchable screen is offered under module `id` (a capability-owned screen sits under every provider). */
export function screenListedUnder(screen: ScreenId, id: ModuleId): boolean {
  const owner = VIEW_META[screen].module;
  if (owner === "core") return false;
  if (typeof owner === "string") return owner === id;
  if (Array.isArray(owner)) return owner.includes(id);
  return MODULES[id].provides.some((c) => owner.anyOf.includes(c));
}

/** True while at least one tracker module is active (the `tracker` capability). */
export function trackerModulesActive(isActive: IsActive): boolean {
  return TRACKER_MODULES.some((t) => isActive(t));
}

/** Capabilities `id` requires that no module in `selected` provides. */
export function previewMissing(id: ModuleId, selected: Set<ModuleId>): Capability[] {
  const provided = new Set<Capability>();
  for (const m of selected) MODULES[m].provides.forEach((c) => provided.add(c));
  return MODULES[id].requires.filter((c) => !provided.has(c));
}

export const MODULES_KEY = ["modules"] as const;

const NO_SCREENS_OFF: ScreenSwitch[] = [];

export function useModules(): {
  data?: ModulesView;
  isActive: IsActive;
  hasCapability: (cap: Capability) => boolean;
  disabledScreens: ScreenSwitch[];
  isViewActive: (view: ViewKind) => boolean;
  isScreenOn: (screen: ScreenId, module: ModuleId) => boolean;
  ready: boolean;
  isError: boolean;
  refetch: () => Promise<unknown>;
} {
  const { data, isError, refetch } = useQuery({ queryKey: MODULES_KEY, queryFn: listModules });
  // Until the first load resolves nothing is active, so only core entries render.
  const isActive: IsActive = (id) => !!data?.modules.find((m) => m.id === id && m.enabled && m.available);
  const hasCapability = (cap: Capability) =>
    !!data?.modules.some((m) => m.enabled && m.available && MODULES[m.id].provides.includes(cap));
  const disabledScreens = data?.disabledScreens ?? NO_SCREENS_OFF;
  const isViewActive = (view: ViewKind) => viewActive(view, isActive, disabledScreens);
  const isScreenOn = (screen: ScreenId, module: ModuleId) => isActive(module) && screenOnFor(screen, module, disabledScreens);
  return { data, isActive, hasCapability, disabledScreens, isViewActive, isScreenOn, ready: !!data, isError, refetch };
}

const CAPABILITY_NOUN: Record<Capability, string> = {
  tracker: "a task tracker",
  notifications: "a notification source",
  "code-host": "a code host",
  "docs-source": "a docs source",
  chat: "a chat provider",
  llm: "an assistant",
  calendar: "a calendar",
  mail: "a mail account",
};

/** Modules that share the one Google account (Settings, Google). Add a module here when it joins it. */
export const GOOGLE_MODULES: ModuleId[] = ["google-calendar", "google-drive", "google-chat", "gmail", "google-tasks", "google-classroom"];

/** "A or B", "A, B or C". */
const orList = (names: string[]) => (names.length > 2 ? `${names.slice(0, -1).join(", ")} or ${names[names.length - 1]}` : names.join(" or "));

/** What turns a missing capability on, phrased to follow "Needs " and built from the modules that provide it. */
export const CAPABILITY_PROVIDERS = Object.fromEntries(
  (Object.keys(CAPABILITY_NOUN) as Capability[]).map((cap) => [
    cap,
    `${CAPABILITY_NOUN[cap]} — turn on ${orList(providersOf(cap).map((id) => MODULES[id].name))}`,
  ]),
) as Record<Capability, string>;
