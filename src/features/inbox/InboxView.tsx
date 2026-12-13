import { useWorkspace } from "@/lib/tabs";
import { requestSettingsSection } from "@/features/settings/settingsSection";
import { SetupState } from "@/components/SetupState";
import { useRef, useState, type ComponentType, type KeyboardEvent, type ReactNode } from "react";
import {
  AtSign,
  Check,
  Inbox,
  MessageSquare,
  Plus,
  RefreshCw,
  RotateCw,
  UserPlus,
  X,
  type LucideProps,
} from "lucide-react";
import { MODULES } from "@/lib/modules";
import { useConnectionStatus, useIssueDetail, useNotifications } from "@/lib/queries";
import type { Notification } from "@/lib/commands";
import { Avatar } from "@/components/Avatar";
import { IndicatorLamp, type Lamp } from "@/components/IndicatorLamp";
import { StatusIcon } from "@/features/drawer/issueGlyphs";
import { IssueDetail } from "@/features/drawer/IssueDrawer";
import { notificationLabel, relativeTime } from "./notifications";

/** The notification kind as a small monochrome glyph on the actor avatar.
 *  Kind is a category, not a state, so it never takes a colour. */
function kindGlyph(n: Notification): ComponentType<LucideProps> {
  const k = n.kind.toLowerCase();
  if (k.includes("mention")) return AtSign;
  if (k.includes("comment")) return MessageSquare;
  if (k.includes("assign")) return UserPlus;
  if (k.includes("status") || k.includes("state")) {
    if (n.issueStateType === "completed") return Check;
    if (n.issueStateType === "canceled") return X;
  }
  return Plus;
}

function NotificationRow({
  n,
  active,
  tabIndex,
  onFocus,
  onClick,
  rowRef,
}: {
  n: Notification;
  active: boolean;
  tabIndex: number;
  onFocus: () => void;
  onClick: () => void;
  rowRef: (el: HTMLButtonElement | null) => void;
}) {
  const Glyph = kindGlyph(n);
  const SourceIcon = MODULES.linear.icon;
  return (
    <button
      ref={rowRef}
      type="button"
      role="option"
      aria-selected={active}
      tabIndex={tabIndex}
      onFocus={onFocus}
      onClick={onClick}
      aria-label={`${n.read ? "" : "Unread: "}${n.issueIdentifier} ${n.issueTitle}. ${notificationLabel(n)}`}
      className={`dash-control grid w-full grid-cols-[32px_minmax(0,1fr)_auto] items-center gap-x-3 rounded-lg px-2.5 py-2 text-left transition-colors ${
        active ? "bg-sidebar-accent" : "hover:bg-sidebar-accent/60"
      }`}
    >
      {/* No actor (a system notification): the source icon stands in for the avatar, with no action badge. */}
      <span className="relative flex size-8 items-center justify-center">
        {n.actorName ? (
          <>
            <Avatar name={n.actorName} size={32} />
            <span className="absolute -right-1 -bottom-1 flex size-4 items-center justify-center rounded-full bg-sidebar text-muted-foreground">
              <Glyph aria-hidden className="size-2.5" strokeWidth={2.5} />
            </span>
          </>
        ) : (
          <span className="flex size-8 items-center justify-center rounded-full bg-sidebar-accent text-muted-foreground">
            <SourceIcon aria-hidden className="size-4" />
          </span>
        )}
      </span>

      <span className="min-w-0">
        <span className={`flex items-baseline gap-1.5 text-[13px] ${n.read ? "text-muted-foreground" : "font-semibold text-foreground"}`}>
          <span className="shrink-0">{n.issueIdentifier}</span>
          <span className="min-w-0 truncate">{n.issueTitle}</span>
        </span>
        <span className="mt-0.5 block truncate text-[12px] text-muted-foreground">
          {notificationLabel(n)}
        </span>
      </span>

      <span className="flex shrink-0 flex-col items-end gap-1">
        <StatusIcon type={n.issueStateType} color={n.issueStateColor} />
        <span className="text-[12px] tabular-nums text-muted-foreground">{relativeTime(n.createdAt)}</span>
      </span>
    </button>
  );
}

/** A one-line state message: lamp, what happened, and the way back. */
function InboxMessage({
  tone,
  title,
  body,
  onRetry,
}: {
  tone: Lamp;
  title: string;
  body?: string;
  onRetry?: () => void;
}) {
  return (
    <div className="flex items-start gap-3 px-4 py-5">
      <IndicatorLamp tone={tone} className="mt-1.5" />
      <div className="min-w-0 flex-1">
        <p className="text-[13px] font-medium text-foreground">{title}</p>
        {body && <p className="mt-0.5 text-[12px] text-muted-foreground">{body}</p>}
        {onRetry && (
          <button
            type="button"
            onClick={onRetry}
            className="dash-control mt-3 flex items-center gap-1.5 rounded-md border border-input px-2.5 py-1 text-[12px] text-foreground transition-colors hover:bg-accent"
          >
            <RotateCw aria-hidden className="size-3.5" />
            Retry
          </button>
        )}
      </div>
    </div>
  );
}

/** Right-pane issue detail for the selected notification — reuses the drawer's
 *  shared IssueDetail composition (description + properties + activity). */
function NotificationDetail({ issueId, onClose }: { issueId: string; onClose: () => void }) {
  const { data: result, isError, isLoading, refetch } = useIssueDetail(issueId);
  if (isError && !result) {
    return (
      <div className="max-w-[560px] pt-4">
        <InboxMessage
          tone="warning"
          title="Couldn't load this issue."
          onRetry={() => refetch()}
        />
      </div>
    );
  }
  if (!result) {
    return (
      <div className="max-w-[560px] pt-4">
        <InboxMessage tone="off" title={isLoading ? "Reading the issue…" : "Issue unavailable."} />
      </div>
    );
  }
  return (
    <div className="flex h-full w-full flex-col">
      <IssueDetail id={issueId} result={result} mode="page" onClose={onClose} />
    </div>
  );
}

/** The Linear inbox: a chrome list column beside a raised detail pane. `sourceTabs` is the
 *  Inbox page's source switcher, hosted in the list header so it reads as part of this column. */
export function InboxView({ sourceTabs }: { sourceTabs?: ReactNode } = {}) {
  const linearStatus = useConnectionStatus();
  const { setActiveView } = useWorkspace();
  const { data, isLoading, isError, isFetching, refetch } = useNotifications();
  const list = data?.notifications ?? [];
  const hasMore = data?.hasMore ?? false;
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [cursor, setCursor] = useState(0);
  const rowRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const selected = list.find((n) => n.id === selectedId) ?? null;
  const unread = list.filter((n) => !n.read).length;
  const focusIndex = Math.min(cursor, Math.max(0, list.length - 1));

  // j / k and the arrows move through the list (Linear's inbox keys); Enter opens.
  const onListKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    const keys: Record<string, number> = {
      j: focusIndex + 1, ArrowDown: focusIndex + 1, k: focusIndex - 1, ArrowUp: focusIndex - 1, Home: 0, End: list.length - 1,
    };
    if (!(event.key in keys)) return;
    event.preventDefault();
    const next = Math.max(0, Math.min(list.length - 1, keys[event.key]));
    setCursor(next);
    rowRefs.current[next]?.focus();
  };

  if (linearStatus.data?.state === "not_configured") {
    return (
      <div className="flex h-full min-h-0 flex-col">
        {sourceTabs && <div className="shrink-0 border-b border-border px-4 py-2">{sourceTabs}</div>}
        <div className="min-h-0 flex-1">
          <SetupState
            title="Inbox"
            message="Connect Linear to read your notifications here."
            action="Connect Linear"
            onAction={() => {
              requestSettingsSection("linear");
              setActiveView("settings");
            }}
          />
        </div>
      </div>
    );
  }

  return (
    <div className="flex h-full min-h-0 bg-sidebar">
      {/* Left column: chrome surface with the header, source tabs and notification list */}
      <aside aria-label="Notifications" className="flex w-[440px] shrink-0 flex-col">
        <header className="flex shrink-0 items-center gap-2 px-4 pt-3 pb-1">
          <h1 className="text-[14px] font-medium text-foreground">Inbox</h1>
          {list.length > 0 && (
            <span className="text-[12px] tabular-nums text-muted-foreground">
              {unread > 0 ? `${unread} unread` : "all read"}
            </span>
          )}
          <button
            type="button"
            aria-label="Refresh"
            title="Refresh"
            disabled={isFetching}
            onClick={() => void refetch()}
            className="dash-control ml-auto flex size-7 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-foreground disabled:opacity-60"
          >
            <RefreshCw aria-hidden className={`size-4 ${isFetching ? "animate-spin motion-reduce:animate-none" : ""}`} />
          </button>
        </header>
        {sourceTabs && <div className="shrink-0 px-3 pb-2">{sourceTabs}</div>}

        {/* The tabpanel the source tabs control (the Linear tab's panel) */}
        <div
          {...(sourceTabs ? { role: "tabpanel", id: "inbox-panel", "aria-labelledby": "inbox-tab-linear" } : {})}
          className="drawer-scrollbar min-h-0 flex-1 overflow-y-auto px-2 pb-24"
        >
          {isError && list.length === 0 ? (
            <InboxMessage
              tone="warning"
              title="Couldn't load notifications."
              onRetry={() => refetch()}
            />
          ) : isLoading && list.length === 0 ? (
            <InboxMessage tone="off" title="Reading notifications…" />
          ) : list.length === 0 ? (
            <InboxMessage tone="success" title="You're all caught up" body="Linear has no notifications for you." />
          ) : (
            <>
              <div role="listbox" aria-label="Notifications" onKeyDown={onListKeyDown} className="flex flex-col gap-0.5">
                {list.map((n, index) => (
                  <NotificationRow
                    key={n.id}
                    n={n}
                    active={n.id === selectedId}
                    tabIndex={index === focusIndex ? 0 : -1}
                    onFocus={() => setCursor(index)}
                    onClick={() => setSelectedId(n.id)}
                    rowRef={(el) => { rowRefs.current[index] = el; }}
                  />
                ))}
              </div>
              {hasMore && (
                <p className="px-2.5 py-3 text-[12px] text-muted-foreground">
                  Showing your most recent notifications
                </p>
              )}
            </>
          )}
        </div>
      </aside>

      {/* Right pane: raised surface holding the selected issue in the shared task detail */}
      <section
        aria-label="Notification detail"
        className="my-2 mr-2 min-w-0 flex-1 overflow-hidden rounded-xl border border-border bg-background"
      >
        {selected ? (
          <NotificationDetail key={selected.issueId} issueId={selected.issueId} onClose={() => setSelectedId(null)} />
        ) : (
          <div className="flex h-full flex-col items-center justify-center gap-2 px-8 text-center">
            <Inbox aria-hidden className="size-6 text-muted-foreground" />
            <p className="max-w-[44ch] text-[13px] text-pretty text-muted-foreground">
              {list.length > 0
                ? "Select a notification to read its issue here. j / k to move, enter to open."
                : "Notifications from Linear land here."}
            </p>
          </div>
        )}
      </section>
    </div>
  );
}
