import { lazy, Suspense, useRef, useState, type ComponentType, type KeyboardEvent, type ReactNode } from "react";
import { cn } from "@/lib/utils";
import { MODULES, useModules } from "@/lib/modules";
import type { ModuleId } from "@/lib/commands";
import { setInboxSource, storedInboxSource } from "./inboxSource";

const InboxView = lazy(() =>
  import("./InboxView").then((m) => ({ default: m.InboxView })),
);
const SlackPage = lazy(() =>
  import("@/features/slack/SlackPage").then((m) => ({ default: m.SlackPage })),
);
const TeamsPage = lazy(() =>
  import("@/features/teams/TeamsPage").then((m) => ({ default: m.TeamsPage })),
);
const GoogleChatPage = lazy(() =>
  import("@/features/google-chat/GoogleChatPage").then((m) => ({ default: m.GoogleChatPage })),
);
const GmailPage = lazy(() =>
  import("@/features/gmail/GmailPage").then((m) => ({ default: m.GmailPage })),
);

/** One entry per "needs my attention" source, in tab order. A new source is one more row. */
const SOURCES: { module: ModuleId; label: string; Page: ComponentType }[] = [
  { module: "linear", label: "Linear", Page: InboxView },
  { module: "slack", label: "Slack", Page: SlackPage },
  { module: "teams", label: "Teams", Page: TeamsPage },
  { module: "google-chat", label: "Google Chat", Page: GoogleChatPage },
  { module: "gmail", label: "Gmail", Page: GmailPage },
];

function InboxFallback() {
  return (
    <div role="status" aria-busy="true" className="h-full w-full bg-background">
      <span className="sr-only">Loading…</span>
    </div>
  );
}

/** The single "needs my attention" page: read-only tabs over each active source. */
export function InboxPage() {
  const { isActive } = useModules();
  const sources = SOURCES.filter((s) => isActive(s.module));
  const [selected, setSelected] = useState(storedInboxSource);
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

  // A compact segmented control: every tab shows its icon, the open one also its name.
  const tabs: ReactNode =
    sources.length > 1 ? (
      <div role="tablist" aria-label="Inbox source" className="inline-flex gap-0.5 rounded-lg bg-sidebar-accent/60 p-0.5">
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
              aria-label={label}
              title={label}
              tabIndex={on ? 0 : -1}
              onClick={() => select(module)}
              onKeyDown={(e) => onKeyDown(e, i)}
              className={cn(
                "dash-control flex items-center gap-1.5 rounded-md px-2 py-1 text-[12px] transition-colors",
                on ? "bg-background font-medium text-foreground" : "text-muted-foreground hover:bg-sidebar-accent hover:text-foreground",
              )}
            >
              <Icon aria-hidden className="size-3.5" />
              {on && label}
            </button>
          );
        })}
      </div>
    ) : null;

  // Linear hosts the tabs in its own list column; the other sources are full-width pages under a slim bar.
  if (current.module === "linear") {
    return (
      <Suspense fallback={<InboxFallback />}>
        <InboxView sourceTabs={tabs} />
      </Suspense>
    );
  }

  return (
    <div className="flex h-full min-h-0 flex-col bg-background">
      {tabs && (
        <div className="flex shrink-0 items-center gap-3 border-b border-border bg-sidebar px-4 py-2">
          <span className="text-[14px] font-medium text-foreground">Inbox</span>
          {tabs}
        </div>
      )}
      <div role="tabpanel" id="inbox-panel" aria-labelledby={`inbox-tab-${current.module}`} className="min-h-0 flex-1">
        <Suspense fallback={<InboxFallback />}>
          <Page />
        </Suspense>
      </div>
    </div>
  );
}
