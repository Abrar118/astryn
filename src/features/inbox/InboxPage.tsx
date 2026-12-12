import { useRef, useState, type ComponentType, type KeyboardEvent } from "react";
import { cn } from "@/lib/utils";
import { MODULES, useModules } from "@/lib/modules";
import type { ModuleId } from "@/lib/commands";
import { SlackPage } from "@/features/slack/SlackPage";
import { TeamsPage } from "@/features/teams/TeamsPage";
import { GoogleChatPage } from "@/features/google-chat/GoogleChatPage";
import { GmailPage } from "@/features/gmail/GmailPage";
import { InboxView } from "./InboxView";

/** One entry per "needs my attention" source, in tab order. A new source is one more row. */
const SOURCES: { module: ModuleId; label: string; Page: ComponentType }[] = [
  { module: "linear", label: "Linear", Page: InboxView },
  { module: "slack", label: "Slack", Page: SlackPage },
  { module: "teams", label: "Teams", Page: TeamsPage },
  { module: "google-chat", label: "Google Chat", Page: GoogleChatPage },
  { module: "gmail", label: "Gmail", Page: GmailPage },
];

const SOURCE_KEY = "astryn.inbox.source";

/** Preselect `module`'s tab the next time the Inbox mounts (e.g. when a dashboard row opens it). */
export function setInboxSource(module: ModuleId) {
  try {
    localStorage.setItem(SOURCE_KEY, module);
  } catch {
    // Storage unavailable: the Inbox falls back to its first source.
  }
}

function storedSource(): string | null {
  try {
    return localStorage.getItem(SOURCE_KEY);
  } catch {
    return null;
  }
}

/** The single "needs my attention" page: read-only tabs over each active source. */
export function InboxPage() {
  const { isActive } = useModules();
  const sources = SOURCES.filter((s) => isActive(s.module));
  const [selected, setSelected] = useState(storedSource);
  const tabRefs = useRef<(HTMLButtonElement | null)[]>([]);

  const current = sources.find((s) => s.module === selected) ?? sources[0];
  if (!current) return null;
  const { Page } = current;

  const select = (module: ModuleId) => {
    setSelected(module);
    setInboxSource(module);
  };
  const onKeyDown = (e: KeyboardEvent, index: number) => {
    const next =
      e.key === "ArrowRight" ? (index + 1) % sources.length
      : e.key === "ArrowLeft" ? (index - 1 + sources.length) % sources.length
      : e.key === "Home" ? 0
      : e.key === "End" ? sources.length - 1
      : -1;
    if (next < 0) return;
    e.preventDefault();
    select(sources[next].module);
    tabRefs.current[next]?.focus();
  };

  return (
    <div className="flex h-full min-h-0 flex-col bg-background">
      {sources.length > 1 && (
        <div className="shrink-0 border-b border-border px-4 py-2">
          <div role="tablist" aria-label="Inbox source" className="inline-flex gap-0.5 rounded-lg border border-border bg-sidebar p-0.5">
            {sources.map(({ module, label }, i) => {
              const Icon = MODULES[module].icon;
              const on = module === current.module;
              return (
                <button
                  key={module}
                  ref={(el) => {
                    tabRefs.current[i] = el;
                  }}
                  type="button"
                  role="tab"
                  id={`inbox-tab-${module}`}
                  aria-selected={on}
                  aria-controls="inbox-panel"
                  tabIndex={on ? 0 : -1}
                  onClick={() => select(module)}
                  onKeyDown={(e) => onKeyDown(e, i)}
                  className={cn(
                    "dash-control flex items-center gap-1.5 rounded-md px-3 py-1 text-[13px] transition-colors",
                    on ? "bg-card font-medium text-foreground" : "text-muted-foreground hover:bg-sidebar-accent hover:text-foreground",
                  )}
                >
                  <Icon aria-hidden className="size-3.5" />
                  {label}
                </button>
              );
            })}
          </div>
        </div>
      )}
      <div role="tabpanel" id="inbox-panel" aria-labelledby={`inbox-tab-${current.module}`} className="min-h-0 flex-1">
        <Page />
      </div>
    </div>
  );
}
