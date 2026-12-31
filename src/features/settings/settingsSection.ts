import { GOOGLE_MODULES, type IconComponent, type ViewOwner } from "@/lib/modules";
import { BitbucketIcon, ClickUpIcon, GitHubIcon, GitLabIcon, GoogleIcon, JiraIcon, LinearIcon, TeamsIcon } from "@/components/BrandIcons";
import {
  Blocks,
  BookText,
  BrainCircuit,
  Calendar,
  ListTodo,
  MessageCircle,
  MessageSquare,
  Palette,
} from "lucide-react";

export type SettingsSection =
  | "modules"
  | "linear"
  | "github"
  | "jira"
  | "bitbucket"
  | "gitlab"
  | "slack"
  | "teams"
  | "google"
  | "clickup"
  | "whatsapp"
  | "documentation"
  | "local-tasks"
  | "ai"
  | "appearance"
  | "calendar";

export type SettingsGroup = {
  label: string;
  items: { id: SettingsSection; label: string; icon: IconComponent; module: ViewOwner; tint?: string }[];
};

/**
 * Sidebar structure. Order here is the order rendered. Icons are component
 * references rather than JSX so this stays a plain `.ts` registry; SettingsNav
 * sizes them. Where a section maps onto a sidebar view (Slack, Documentation,
 * Calendar) it reuses that view's icon so the two navigations agree.
 */
export const SETTINGS_GROUPS: SettingsGroup[] = [
  {
    label: "Modules",
    items: [{ id: "modules", label: "Modules", icon: Blocks, module: "core", tint: "tint-blue" }],
  },
  {
    label: "Connections",
    items: [
      { id: "linear", label: "Linear", icon: LinearIcon, module: "linear" },
      { id: "github", label: "GitHub", icon: GitHubIcon, module: "github" },
      { id: "jira", label: "Jira", icon: JiraIcon, module: "jira" },
      { id: "bitbucket", label: "Bitbucket", icon: BitbucketIcon, module: "bitbucket" },
      { id: "gitlab", label: "GitLab", icon: GitLabIcon, module: "gitlab" },
      { id: "slack", label: "Slack", icon: MessageSquare, module: "slack", tint: "tint-pink" },
      { id: "teams", label: "Teams", icon: TeamsIcon, module: "teams" },
      { id: "google", label: "Google", icon: GoogleIcon, module: GOOGLE_MODULES },
      { id: "clickup", label: "ClickUp", icon: ClickUpIcon, module: "clickup" },
      { id: "whatsapp", label: "WhatsApp", icon: MessageCircle, module: "whatsapp", tint: "tint-green" },
    ],
  },
  {
    label: "Workspace",
    items: [
      { id: "local-tasks", label: "Local tasks", icon: ListTodo, module: "local-tasks", tint: "tint-green" },
      { id: "documentation", label: "Documentation", icon: BookText, module: "docs", tint: "tint-amber" },
      { id: "ai", label: "Assistant", icon: BrainCircuit, module: "llm", tint: "tint-violet" },
    ],
  },
  {
    label: "Preferences",
    items: [
      { id: "appearance", label: "Appearance", icon: Palette, module: "core", tint: "tint-pink" },
      { id: "calendar", label: "Calendar", icon: Calendar, module: "core", tint: "tint-red" },
    ],
  },
];

export const DEFAULT_SECTION: SettingsSection = SETTINGS_GROUPS[0].items[0].id;

const RELOAD_SECTION_KEY = "astryn.settings.section";
const VALID_SECTIONS = new Set<string>(SETTINGS_GROUPS.flatMap((g) => g.items.map((i) => i.id)));
const RETIRED_SECTIONS: Record<string, SettingsSection> = { agents: "ai" };

function resolveSection(raw: string | null): SettingsSection | null {
  if (!raw) return null;
  if (raw in RETIRED_SECTIONS) return RETIRED_SECTIONS[raw];
  return VALID_SECTIONS.has(raw) ? (raw as SettingsSection) : null;
}

// Deep-link seam. `setActiveView("settings")` carries no parameters, so a screen
// that wants to send the user to a *specific* section (Docs' "add a repository"
// empty state) parks it here first. Settings consumes it once on mount — the same
// module-store trick lib/reportsStore.ts uses to survive tab remounts.
let requested: SettingsSection | null = null;

export function requestSettingsSection(section: SettingsSection): void {
  requested = resolveSection(section);
}

/** Persist a one-shot Settings section across a full webview reload. */
export function requestSettingsSectionAcrossReload(section: SettingsSection): void {
  const resolved = resolveSection(section);
  requested = resolved;
  try {
    if (resolved) sessionStorage.setItem(RELOAD_SECTION_KEY, resolved);
    else sessionStorage.removeItem(RELOAD_SECTION_KEY);
  } catch {
    // Storage unavailable — reload still lands on DEFAULT_SECTION ("modules").
  }
}

/** True while a post-reload navigation to Settings is pending. */
export function hasPendingSettingsReload(): boolean {
  try {
    const raw = sessionStorage.getItem(RELOAD_SECTION_KEY);
    return resolveSection(raw) !== null;
  } catch {
    return false;
  }
}

/** Read and clear the pending section, so a later visit opens where you left off. */
export function takeRequestedSection(): SettingsSection | null {
  const section = requested;
  requested = null;
  let persisted: SettingsSection | null = null;
  try {
    const raw = sessionStorage.getItem(RELOAD_SECTION_KEY);
    sessionStorage.removeItem(RELOAD_SECTION_KEY);
    persisted = resolveSection(raw);
  } catch {
    // Storage unavailable.
  }
  return section ?? persisted;
}
