import { useEffect, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { ChevronRight, ExternalLink, Star } from "lucide-react";
import {
  getGmailThread,
  gmailOpenLink,
  type GmailCategory,
  type GmailMessage,
  type GmailThread,
} from "@/lib/commands";
import { useWorkspace } from "@/lib/tabs";
import { cn } from "@/lib/utils";
import { requestSettingsSection } from "@/features/settings/settingsSection";
import {
  formatAccountFailures,
  useGmailInbox,
  useGmailSync,
  useGoogleReady,
} from "@/lib/googleQueries";
import { IndicatorLamp } from "@/components/IndicatorLamp";
import { SetupState } from "@/components/SetupState";
import { SyncHeader, syncLamp } from "@/components/SyncHeader";
import { relativeTime } from "@/features/inbox/notifications";

const CATEGORIES: { id: GmailCategory; label: string }[] = [
  { id: "primary", label: "Primary" },
  { id: "updates", label: "Updates" },
  { id: "promotions", label: "Promotions" },
  { id: "social", label: "Social" },
  { id: "forums", label: "Forums" },
];

type Filter = GmailCategory | "all";

/** Received time: relative inside a day, else the Asia/Dhaka calendar date. */
export function mailTime(dateMs: number, nowMs: number = Date.now()): string {
  if (nowMs - dateMs < 24 * 60 * 60 * 1000) return relativeTime(new Date(dateMs).toISOString(), nowMs);
  return new Intl.DateTimeFormat("en", { month: "short", day: "numeric", timeZone: "Asia/Dhaka" }).format(dateMs);
}

async function openThread(accountId: string, threadId: string) {
  try {
    await openUrl(await gmailOpenLink(accountId, threadId));
  } catch {
    /* sanitized: nothing to open just no-ops */
  }
}

function sender(t: GmailThread): string {
  return t.fromName ?? t.fromAddr ?? "Unknown sender";
}

/** A thread's cached messages as plain text, set into the row as a well. Read again when `version` changes (after each sync). */
function MailReader({ accountId, threadId, version }: { accountId: string; threadId: string; version: number }) {
  const [messages, setMessages] = useState<GmailMessage[] | "failed" | null>(null);
  useEffect(() => {
    let live = true;
    getGmailThread(accountId, threadId)
      .then((m) => { if (live) setMessages(m); })
      .catch(() => { if (live) setMessages("failed"); });
    return () => { live = false; };
  }, [accountId, threadId, version]);

  if (messages === null || messages === "failed" || messages.length === 0) {
    return (
      <div className="mx-3 mb-2 flex items-center gap-3 rounded-lg bg-background py-3 pr-4 pl-8 text-[13px] text-muted-foreground">
        <IndicatorLamp tone="off" />
        {messages === null ? "Reading cached messages…" : messages === "failed" ? "Couldn't read this thread." : "No cached messages."}
      </div>
    );
  }

  return (
    <div className="mx-3 mb-2 flex flex-col gap-4 rounded-lg bg-background py-3 pr-4 pl-8">
      {messages.map((m) => (
        <article key={m.id} className="flex flex-col gap-1">
          <p className="flex items-baseline gap-2 text-[12px] text-muted-foreground">
            <span className="truncate font-medium text-foreground">{m.sent ? "You" : (m.fromName ?? m.fromAddr ?? "Unknown sender")}</span>
            <span className="shrink-0 tabular-nums">{mailTime(m.dateMs)}</span>
          </p>
          {/* Untrusted mail: a text node only, never HTML. */}
          <p className="break-words whitespace-pre-wrap text-[14px] text-foreground">
            {m.bodyText || m.snippet || "No text in this message."}
          </p>
        </article>
      ))}
    </div>
  );
}

function MailRow({ thread, showAccount, version }: { thread: GmailThread; showAccount: boolean; version: number }) {
  const who = sender(thread);
  const [open, setOpen] = useState(false);
  return (
    <li>
      <div className="flex items-start gap-1 rounded-lg pr-3 transition-colors hover:bg-accent">
        <button
          type="button"
          onClick={() => setOpen((v) => !v)}
          aria-expanded={open}
          aria-label={`${open ? "Collapse" : "Expand"} ${thread.subject}, from ${who}`}
          className="dash-control grid min-w-0 flex-1 grid-cols-[16px_8px_minmax(0,1fr)_auto] items-start gap-x-3 py-3 pl-4 text-left"
        >
          <ChevronRight aria-hidden className={cn("mt-0.5 size-4 text-muted-foreground transition-transform motion-reduce:transition-none", open && "rotate-90")} />
          <IndicatorLamp tone={thread.important ? "warning" : "neutral"} className="mt-1.5" />
          <span className="min-w-0">
            <span className="flex min-w-0 items-baseline gap-2 text-[12px] text-muted-foreground">
              <span className="truncate font-medium text-foreground">{who}</span>
              {thread.messageCount > 1 && <span className="shrink-0 tabular-nums">{thread.messageCount} messages</span>}
              {thread.important && <span className="shrink-0 text-foreground">important</span>}
              {showAccount && thread.accountEmail && (
                <span className="truncate text-muted-foreground">{thread.accountEmail}</span>
              )}
            </span>
            <span className="mt-0.5 block truncate text-[14px] text-foreground">{thread.subject}</span>
            {thread.snippet && <span className="mt-0.5 block truncate text-[13px] text-muted-foreground">{thread.snippet}</span>}
          </span>
          <span className="flex shrink-0 items-center gap-2 pt-0.5 text-[12px] text-muted-foreground">
            {thread.starred && <Star aria-label="starred" className="size-3.5 fill-current" />}
            <span className="tabular-nums">{mailTime(thread.dateMs)}</span>
          </span>
        </button>
        <button
          type="button"
          onClick={() => void openThread(thread.accountId, thread.threadId)}
          aria-label={`Open in Gmail: ${thread.subject}, from ${who}`}
          title="Open in Gmail"
          className="dash-control mt-2 flex size-7 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-background hover:text-foreground"
        >
          <ExternalLink aria-hidden className="size-3.5" />
        </button>
      </div>
      {open && <MailReader accountId={thread.accountId} threadId={thread.threadId} version={version} />}
    </li>
  );
}

/**
 * Gmail: the unread inbox across all Gmail-assigned accounts, newest first,
 * filtered by Gmail's tabs (Primary, Updates, Promotions, Social, Forums).
 * Read-only; replying and archiving happen in Gmail.
 */
export function GmailPage() {
  const { setActiveView } = useWorkspace();
  const { ready, needsReconnect, loaded, accounts } = useGoogleReady("gmail");
  const { data: inbox, dataUpdatedAt } = useGmailInbox();
  const sync = useGmailSync(ready);
  const [filter, setFilter] = useState<Filter>("all");

  if (loaded && !ready) {
    return (
      <SetupState
        title="Gmail"
        message={needsReconnect ? "Reconnect Google to grant read access to Gmail." : "Sign in with Google to see your unread inbox."}
        action="Open Google settings"
        onAction={() => {
          requestSettingsSection("google");
          setActiveView("settings");
        }}
      />
    );
  }

  const threads = inbox?.threads ?? [];
  const showAccount = accounts.length > 1;
  const failedAccounts = sync.data?.accounts.filter((a) => !a.ok && a.error !== "rate_limited") ?? [];
  const catchUpLeft = (sync.data?.catchingUp ?? []).reduce((sum, a) => sum + a.remaining, 0);
  const connectedState =
    accounts.some((a) => a.state === "connected")
      ? "connected"
      : accounts.some((a) => a.state === "unverified")
        ? "unverified"
        : "not_configured";
  const connectedDetail =
    accounts.length > 1
      ? `gmail · ${accounts.length} accounts`
      : accounts[0]?.email
        ? `gmail · ${accounts[0].email}`
        : "gmail";

  const counts = (id: Filter) => (id === "all" ? threads.length : threads.filter((t) => t.category === id).length);
  const shown = filter === "all" ? threads : threads.filter((t) => t.category === filter);
  const filters: { id: Filter; label: string }[] = [
    { id: "all", label: "All" },
    ...CATEGORIES.filter((c) => counts(c.id) > 0 || c.id === filter),
  ];

  return (
    <main className="flex h-full min-h-0 flex-col overflow-hidden bg-background">
      <SyncHeader
        title="Gmail"
        status={syncLamp({
          state: connectedState,
          syncFailed: sync.isError || failedAccounts.length > 0,
          connectedDetail,
        })}
        refreshing={sync.isFetching}
        onRefresh={() => void sync.refetch()}
      />
      <div className="drawer-scrollbar min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto w-full max-w-[920px] px-6 pt-5 pb-8">
          <section aria-label="Unread mail" className="dash-panel dash-face">
            {failedAccounts.length > 0 && (
              <div role="alert" className="dash-zone flex items-center gap-2.5 px-4 py-2.5 text-[12px] text-foreground">
                <IndicatorLamp tone="warning" />
                <span className="min-w-0 truncate">Sync failed: {formatAccountFailures(failedAccounts)}</span>
              </div>
            )}
            {catchUpLeft > 0 && (
              <p role="status" className="dash-zone px-4 py-2 text-[12px] text-muted-foreground">
                Reading older mail: {catchUpLeft} {catchUpLeft === 1 ? "message" : "messages"} left.
              </p>
            )}
            <div role="group" aria-label="Category" className="dash-zone flex flex-wrap gap-1 px-4 py-3">
              {filters.map((f) => {
                const on = f.id === filter;
                return (
                  <button
                    key={f.id}
                    type="button"
                    aria-pressed={on}
                    onClick={() => setFilter(f.id)}
                    className={cn(
                      "dash-control flex items-center gap-1.5 rounded-md px-2.5 py-1 text-[13px] transition-colors",
                      on ? "bg-accent font-medium text-foreground" : "text-muted-foreground hover:bg-accent/60 hover:text-foreground",
                    )}
                  >
                    {f.label}
                    <span className="tabular-nums text-muted-foreground">{counts(f.id)}</span>
                  </button>
                );
              })}
            </div>
            <section aria-label="Threads" className="dash-zone">
              {shown.length === 0 ? (
                <div className="flex items-center gap-3 px-4 py-4">
                  <IndicatorLamp tone="off" />
                  <p className="text-[13px] text-muted-foreground">
                    {threads.length === 0 ? "No unread mail." : "No unread mail in this category."}
                  </p>
                </div>
              ) : (
                <ul aria-label="Unread threads" className="flex flex-col gap-1 px-1 pb-2">
                  {shown.map((t) => (
                    <MailRow key={`${t.accountId}:${t.threadId}`} thread={t} showAccount={showAccount} version={dataUpdatedAt} />
                  ))}
                </ul>
              )}
            </section>
          </section>
        </div>
      </div>
    </main>
  );
}
