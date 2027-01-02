import { memo,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type KeyboardEvent,
  type RefObject,
} from "react";
import { Channel } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { useQueryClient } from "@tanstack/react-query";
import ReactMarkdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { ArrowUp, FileText, Square, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useOptionalAssistantPanel } from "@/lib/assistantPanel";
import { useOptionalWorkspace } from "@/lib/tabs";
import { requestSettingsSection } from "@/features/settings/settingsSection";
import { getOpenContext, subscribeOpenContext } from "@/features/files/openContext";
import { cn } from "@/lib/utils";
import {
  ASSISTANT_KEYS,
  otherModelName,
  useAssistantChannels,
  useAssistantHistory,
  useAssistantStatus,
  useModelServerStatus,
} from "@/lib/assistantQueries";
import {
  MAIN_CHANNEL_ID,
  assistantCancel,
  assistantSend,
  errorText,
  markAssistantChannelRead,
  startModelServer,
} from "@/lib/commands";
import {
  ActivitySteps,
  NO_ACTIVITY,
  addChatEvents,
  approvalsByMessage,
  contextLine,
  ContextRing,
  noLookup,
  latestContext,
  type ChatEvent,
  type LiveActivity,
} from "@/lib/chatActivity";
import { formatDhakaTime } from "@/features/dashboard/assistantItems";
import { desktopReadout, desktopUnreachable } from "@/lib/desktopModel";
import { ChannelBar } from "./ChannelBar";
import { ChatApprovals } from "./ChatApprovals";

const MAX_MESSAGE_CHARS = 8_000;
const BOTTOM_THRESHOLD_PX = 24;
const SERVER_DOWN_MSG = "The model server isn't running.";

function safeHttpUrl(raw: string | null | undefined): string | null {
  if (!raw) return null;
  try {
    const parsed = new URL(raw);
    return parsed.protocol === "http:" || parsed.protocol === "https:" ? parsed.href : null;
  } catch {
    return null;
  }
}

function assistantUrlTransform(url: string): string {
  return safeHttpUrl(url) ?? "";
}

function isServerDownError(err: unknown): boolean {
  const msg = errorText(err);
  return msg === SERVER_DOWN_MSG || msg.includes("isn't running");
}

function formatChatError(err: unknown): string {
  return isServerDownError(err) ? SERVER_DOWN_MSG : errorText(err);
}

type ChatError = {
  message: string;
  serverDown: boolean;
};

function charCount(text: string): number {
  return [...text].length;
}

// Memoized: live thinking re-renders the tab often, and history doesn't change.
const AssistantMarkdown = memo(function AssistantMarkdown({ content }: { content: string }) {
  const components = useMemo<Components>(
    () => ({
      a: ({ href, children }) => {
        const safe = safeHttpUrl(href);
        if (!safe) {
          return <span>{children}</span>;
        }
        return (
          <a
            href={safe}
            rel="noreferrer noopener"
            onClick={(e) => {
              e.preventDefault();
              void openUrl(safe).catch(() => undefined);
            }}
            className="underline decoration-muted-foreground underline-offset-2 hover:decoration-foreground"
          >
            {children}
          </a>
        );
      },
      img: ({ alt }) => <span>{alt ?? ""}</span>,
    }),
    [],
  );

  return (
    <div className="astryn-prose min-w-0 max-w-none break-words text-[13px] leading-relaxed text-foreground">
      <ReactMarkdown
        remarkPlugins={[remarkGfm]}
        skipHtml
        urlTransform={assistantUrlTransform}
        components={components}
      >
        {content}
      </ReactMarkdown>
    </div>
  );
});

export function ChatTab({
  inputRef,
  visible = true,
}: {
  inputRef: RefObject<HTMLTextAreaElement | null>;
  visible?: boolean;
}) {
  const qc = useQueryClient();
  const panel = useOptionalAssistantPanel();
  const workspace = useOptionalWorkspace();
  const seedVersion = panel?.seedVersion ?? 0;
  const takeSeed = panel?.takeSeed;
  const { data: status } = useAssistantStatus();
  const { data: serverStatus } = useModelServerStatus();
  const serverSetUp = Boolean(serverStatus?.programSet && serverStatus?.modelsSet);
  const { data: channelsData } = useAssistantChannels();
  const channels = channelsData ?? [];

  const [channelId, setChannelId] = useState(MAIN_CHANNEL_ID);
  const { data: history = [], isLoading: historyLoading, isError: historyError } = useAssistantHistory(channelId);

  const [drafts, setDrafts] = useState<Record<number, string>>({});
  const [runningChannelId, setRunningChannelId] = useState<number | null>(null);
  const [pendingUser, setPendingUser] = useState<string | null>(null);
  const [liveAnswer, setLiveAnswer] = useState("");
  const [liveActivity, setLiveActivity] = useState<LiveActivity>(NO_ACTIVITY);
  const [errors, setErrors] = useState<Record<number, ChatError | undefined>>({});
  const [startingServer, setStartingServer] = useState(false);
  const [otherModels, setOtherModels] = useState<Record<number, { name: string; text: string } | undefined>>({});
  const [announcement, setAnnouncement] = useState("");

  const openFile = useSyncExternalStore(subscribeOpenContext, getOpenContext);
  /** A file the owner chose to leave out of their messages. */
  const [leftOut, setLeftOut] = useState<string | null>(null);
  const openKey = openFile ? `${openFile.folderId}:${openFile.path}` : null;
  const about = openFile && openKey !== leftOut ? openFile : null;

  const runningRef = useRef(false);
  const mountedRef = useRef(true);
  const scrollRef = useRef<HTMLDivElement>(null);
  const atBottomRef = useRef(true);
  const bufferRef = useRef("");
  const eventsRef = useRef<ChatEvent[]>([]);
  const rafRef = useRef<number | null>(null);
  const markedUnreadRef = useRef<Set<number>>(new Set());

  const setDraftFor = useCallback((id: number, value: string) => {
    setDrafts((prev) => ({ ...prev, [id]: value }));
  }, []);

  const setErrorFor = useCallback((id: number, error: ChatError | undefined) => {
    setErrors((prev) => ({ ...prev, [id]: error }));
  }, []);

  const setOtherModelFor = useCallback(
    (id: number, value: { name: string; text: string } | undefined) => {
      setOtherModels((prev) => ({ ...prev, [id]: value }));
    },
    [],
  );

  // If the current channel disappears from the list, fall back to Main.
  useEffect(() => {
    if (!channelsData) return;
    if (channelId === MAIN_CHANNEL_ID) return;
    if (!channelsData.some((c) => c.id === channelId)) {
      setChannelId(MAIN_CHANNEL_ID);
    }
  }, [channelsData, channelId]);

  // Put a one-time ask() prompt into Main's draft without sending it.
  useEffect(() => {
    if (!visible || !takeSeed) return;
    const seed = takeSeed();
    if (!seed) return;
    setChannelId(MAIN_CHANNEL_ID);
    setDrafts((prev) => (prev[MAIN_CHANNEL_ID] ? prev : { ...prev, [MAIN_CHANNEL_ID]: seed }));
    inputRef.current?.focus();
  }, [visible, seedVersion, takeSeed, inputRef]);

  // Mark the shown channel read once per unread transition while visible.
  useEffect(() => {
    if (!channelsData) return;
    for (const ch of channelsData) {
      if (!ch.unread) {
        markedUnreadRef.current.delete(ch.id);
      }
    }
    if (!visible) return;
    const current = channelsData.find((c) => c.id === channelId);
    if (!current || !current.unread) return;
    if (markedUnreadRef.current.has(channelId)) return;

    markedUnreadRef.current.add(channelId);
    markAssistantChannelRead(channelId)
      .then(() => qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.channels }))
      .catch(() => undefined);
  }, [channelsData, channelId, visible, qc]);

  const approvalIds = useMemo(() => approvalsByMessage(history), [history]);
  const currentChannel = channels.find((c) => c.id === channelId);
  const draft = drafts[channelId] ?? "";
  const error = errors[channelId] ?? null;
  const otherModel = otherModels[channelId] ?? null;
  const isAnyRunning = runningChannelId !== null;
  const isRunningHere = runningChannelId === channelId;
  const isRunningElsewhere = runningChannelId !== null && runningChannelId !== channelId;
  const runningChannelName =
    runningChannelId !== null
      ? (channels.find((c) => c.id === runningChannelId)?.name ??
        (runningChannelId === MAIN_CHANNEL_ID ? "Main" : "another channel"))
      : "";
  const emptyText =
    channelId === MAIN_CHANNEL_ID
      ? "Ask about your tasks, mail, meetings, or reminders."
      : currentChannel?.purpose.trim()
        ? currentChannel.purpose.trim()
        : "Nothing here yet.";

  const flushBuffer = useCallback(() => {
    rafRef.current = null;
    if (!mountedRef.current) return;
    const chunk = bufferRef.current;
    const events = eventsRef.current;
    bufferRef.current = "";
    eventsRef.current = [];
    if (chunk) setLiveAnswer((prev) => prev + chunk);
    if (events.length > 0) setLiveActivity((prev) => addChatEvents(prev, events));
  }, []);

  const scheduleFlush = useCallback(() => {
    if (rafRef.current !== null) return;
    rafRef.current = requestAnimationFrame(flushBuffer);
  }, [flushBuffer]);

  const clearPendingStream = useCallback(() => {
    if (rafRef.current !== null) {
      cancelAnimationFrame(rafRef.current);
      rafRef.current = null;
    }
    bufferRef.current = "";
    eventsRef.current = [];
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      clearPendingStream();
    };
  }, [clearPendingStream]);

  const handleScroll = () => {
    const el = scrollRef.current;
    if (!el) return;
    atBottomRef.current = el.scrollHeight - el.scrollTop - el.clientHeight <= BOTTOM_THRESHOLD_PX;
  };

  useEffect(() => {
    atBottomRef.current = true;
  }, [channelId]);

  useEffect(() => {
    if (!atBottomRef.current) return;
    const el = scrollRef.current;
    if (el) {
      el.scrollTop = el.scrollHeight;
    }
  }, [channelId, history.length, isRunningHere, liveAnswer, liveActivity, pendingUser]);

  const context = (isRunningHere ? liveActivity.context : null) ?? latestContext(history);
  const contextText = contextLine(context);

  const count = charCount(draft);
  const trimmedCount = charCount(draft.trim());
  const tooLong = count > MAX_MESSAGE_CHARS;

  useEffect(() => {
    const el = inputRef.current;
    if (!el) return;
    el.style.height = "34px";
    if (draft) {
      el.style.height = `${Math.max(34, Math.min(100, el.scrollHeight))}px`;
    }
  }, [draft, inputRef]);

  const send = async (targetChannelId: number, text: string, replace: boolean) => {
    const trimmed = text.trim();
    if (runningRef.current) return;
    if (!trimmed) return;
    if (charCount(trimmed) > MAX_MESSAGE_CHARS) {
      setErrorFor(targetChannelId, { message: "Message must be 1 to 8,000 characters.", serverDown: false });
      return;
    }

    runningRef.current = true;
    setRunningChannelId(targetChannelId);
    setErrorFor(targetChannelId, undefined);
    setOtherModelFor(targetChannelId, undefined);
    setAnnouncement("");
    // Unsaved typing is saved first, so the assistant reads what is on screen.
    const file = about
      ? { folderId: about.folderId, path: about.path, selection: about.selection || null }
      : null;
    if (about) {
      try {
        await about.save();
      } catch (err) {
        runningRef.current = false;
        setRunningChannelId(null);
        setErrorFor(targetChannelId, {
          message: `Couldn't save ${about.path}, so nothing was sent. ${errorText(err)}`,
          serverDown: false,
        });
        return;
      }
    }
    setDraftFor(targetChannelId, "");
    setPendingUser(trimmed);
    setLiveAnswer("");
    setLiveActivity(NO_ACTIVITY);
    clearPendingStream();
    atBottomRef.current = true;

    const channel = new Channel<ChatEvent>((event) => {
      if (event.type === "text") {
        bufferRef.current += event.delta;
      } else {
        eventsRef.current.push(event);
      }
      scheduleFlush();
      // A file tool may just have changed a file, so the screen reads it again.
      if (file && event.type === "toolResult") void qc.invalidateQueries({ queryKey: ["files"] });
    });

    try {
      await assistantSend(targetChannelId, trimmed, replace, channel, file);
      clearPendingStream();
      await Promise.all([
        qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.historyOf(targetChannelId) }),
        qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.channels }),
        qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.approvals }),
        qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.reminders }),
        qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.status }),
      ]);
      if (mountedRef.current) {
        setPendingUser(null);
        setLiveAnswer("");
        setLiveActivity(NO_ACTIVITY);
        setAnnouncement("Answer ready");
      }
    } catch (err) {
      clearPendingStream();
      if (mountedRef.current) {
        setPendingUser(null);
        setLiveAnswer("");
        setLiveActivity(NO_ACTIVITY);
        setDraftFor(targetChannelId, text);
        const other = otherModelName(err);
        if (other) {
          setOtherModelFor(targetChannelId, { name: other, text });
        } else {
          setErrorFor(targetChannelId, {
            message: formatChatError(err),
            serverDown: isServerDownError(err),
          });
        }
      }
    } finally {
      runningRef.current = false;
      if (mountedRef.current) {
        setRunningChannelId(null);
      }
    }
  };

  const handleStop = async () => {
    try {
      await assistantCancel();
    } catch (err) {
      if (mountedRef.current) {
        setErrorFor(channelId, {
          message: formatChatError(err),
          serverDown: isServerDownError(err),
        });
      }
    }
  };

  const handleStartServer = async (retryText: string | null) => {
    if (startingServer) return;
    setStartingServer(true);
    setErrorFor(channelId, undefined);
    try {
      const next = await startModelServer();
      qc.setQueryData(ASSISTANT_KEYS.modelServer, next);
      await qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.status });
      if (mountedRef.current && retryText && retryText.trim()) {
        void send(channelId, retryText, false);
      }
    } catch (err) {
      if (mountedRef.current) {
        setErrorFor(channelId, { message: errorText(err), serverDown: false });
      }
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.modelServer });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.status });
    } finally {
      if (mountedRef.current) {
        setStartingServer(false);
      }
    }
  };

  const handleOpenServerSettings = () => {
    requestSettingsSection("ai");
    workspace?.setActiveView("settings");
  };

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key !== "Enter") return;
    if (e.shiftKey) return;
    if (e.nativeEvent.isComposing || e.keyCode === 229) return;
    e.preventDefault();
    if (isAnyRunning || tooLong) return;
    void send(channelId, draft, false);
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <ChannelBar
        channels={channels}
        currentChannelId={channelId}
        onSelectChannel={setChannelId}
      />

      <div aria-live="polite" className="sr-only">
        {announcement}
      </div>

      <div
        ref={scrollRef}
        onScroll={handleScroll}
        className="drawer-scrollbar flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-4 py-3"
      >
        {historyLoading && history.length === 0 && (
          <p className="text-[13px] text-muted-foreground">Loading messages…</p>
        )}
        {historyError && history.length === 0 && (
          <p role="alert" className="text-[13px] text-destructive">
            Couldn&apos;t load chat history.
          </p>
        )}
        {!historyLoading && !historyError && history.length === 0 && !(isRunningHere && pendingUser !== null) && (
          <p className="my-auto text-center text-[13px] text-muted-foreground">{emptyText}</p>
        )}

        {history.map((msg) => {
          const time = formatDhakaTime(msg.createdAt);
          if (msg.role === "user") {
            return (
              <div
                key={msg.id}
                className="max-w-[84%] self-end rounded-[14px] rounded-br-[5px] bg-muted px-3.5 py-2"
              >
                <p className="whitespace-pre-wrap break-words text-[13.5px] text-foreground">
                  {msg.content}
                </p>
                {time && (
                  <p className="mt-0.5 text-right text-[11px] tabular-nums text-muted-foreground">
                    {time}
                  </p>
                )}
              </div>
            );
          }
          return (
            <div key={msg.id} className="mr-4 flex flex-col gap-1">
              <span className="text-[11.5px] font-medium text-muted-foreground">
                Assistant{time ? ` · ${time}` : ""}
              </span>
              <ActivitySteps steps={msg.activity ?? []} live={false} />
              <AssistantMarkdown content={msg.content} />
              {noLookup(msg) && (
                <span className="text-[11px] text-muted-foreground">No lookup made</span>
              )}
              {approvalIds.has(msg.id) && <ChatApprovals ids={approvalIds.get(msg.id)!} />}
            </div>
          );
        })}

        {isRunningHere && pendingUser !== null && (
          <div className="max-w-[84%] self-end rounded-[14px] rounded-br-[5px] bg-muted px-3.5 py-2">
            <p className="whitespace-pre-wrap break-words text-[13.5px] text-foreground">
              {pendingUser}
            </p>
          </div>
        )}

        {isRunningHere && (
          <div className="mr-4 flex flex-col gap-1">
            <span className="text-[11.5px] font-medium text-muted-foreground">Assistant</span>
            <ActivitySteps steps={liveActivity.steps} live />
            {liveAnswer ? (
              <AssistantMarkdown content={liveAnswer} />
            ) : (
              <p className="flex items-center gap-1.5 text-[13px] text-muted-foreground">
                <span>Thinking…</span>
                <span aria-hidden className="inline-block h-3.5 w-1.5 rounded-[2px] bg-primary-text animate-pulse motion-reduce:animate-none" />
              </p>
            )}
          </div>
        )}
      </div>

      <div className="flex shrink-0 flex-col gap-2 px-3 pt-1 pb-2.5">
        {desktopUnreachable(status) && status && !error && (
          <div className="flex flex-wrap items-center gap-2 rounded-xl bg-card px-3 py-2 text-[12px] text-foreground dark:bg-muted">
            <span aria-hidden className="size-1.5 shrink-0 rounded-full bg-warning" />
            <span className="min-w-0 flex-1">
              {desktopReadout(status).text}
              {desktopReadout(status).detail ? `. ${desktopReadout(status).detail}.` : ""}
            </span>
            {status.router === "pairAgain" && (
              <Button type="button" variant="outline" size="xs" onClick={handleOpenServerSettings}>
                Open settings
              </Button>
            )}
          </div>
        )}

        {status?.router === "down" && !error && !otherModel && (
          <div className="flex flex-wrap items-center gap-2 rounded-xl bg-card px-3 py-2 text-[12px] text-foreground dark:bg-muted">
            <span aria-hidden className="size-1.5 shrink-0 rounded-full bg-warning" />
            <span className="min-w-0 flex-1">{SERVER_DOWN_MSG}</span>
            {serverSetUp ? (
              <Button
                type="button"
                variant="outline"
                size="xs"
                disabled={startingServer || serverStatus?.state === "starting"}
                onClick={() => void handleStartServer(null)}
              >
                {startingServer || serverStatus?.state === "starting"
                  ? "Starting…"
                  : "Start the model server"}
              </Button>
            ) : (
              <Button
                type="button"
                variant="outline"
                size="xs"
                onClick={handleOpenServerSettings}
              >
                Set up the model server
              </Button>
            )}
          </div>
        )}

        {otherModel && (
          <div
            role="alert"
            className="flex flex-wrap items-center gap-2 rounded-xl bg-card px-3 py-2 text-[12px] text-foreground dark:bg-muted"
          >
            <span className="min-w-0 flex-1 break-words">
              {otherModel.name} is loaded. Replace it with Qwen?
            </span>
            <div className="flex shrink-0 items-center gap-1.5">
              <Button
                type="button"
                size="xs"
                disabled={isAnyRunning}
                onClick={() => void send(channelId, otherModel.text, true)}
              >
                Replace
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="xs"
                onClick={() => setOtherModelFor(channelId, undefined)}
              >
                Cancel
              </Button>
            </div>
          </div>
        )}

        {error && (
          <div
            role="alert"
            className="flex flex-wrap items-center gap-2 rounded-xl bg-card px-3 py-2 text-[12px] text-foreground dark:bg-muted"
          >
            <span aria-hidden className="size-1.5 shrink-0 rounded-full bg-destructive" />
            <span className="min-w-0 flex-1 break-words text-destructive">{error.message}</span>
            {error.serverDown ? (
              serverSetUp ? (
                <Button
                  type="button"
                  variant="outline"
                  size="xs"
                  disabled={isAnyRunning || startingServer || serverStatus?.state === "starting"}
                  onClick={() => void handleStartServer(draft)}
                >
                  {startingServer || serverStatus?.state === "starting"
                    ? "Starting…"
                    : "Start the model server"}
                </Button>
              ) : (
                <Button
                  type="button"
                  variant="outline"
                  size="xs"
                  onClick={handleOpenServerSettings}
                >
                  Set up the model server
                </Button>
              )
            ) : (
              <Button
                type="button"
                variant="outline"
                size="xs"
                disabled={isAnyRunning || tooLong}
                onClick={() => void send(channelId, draft, false)}
              >
                Try again
              </Button>
            )}
          </div>
        )}

        {isRunningElsewhere && (
          <div className="flex items-center justify-between gap-2 rounded-xl bg-muted px-3 py-1.5 text-[12px] text-muted-foreground">
            <span className="min-w-0 truncate">
              Answering in &ldquo;{runningChannelName}&rdquo;…
            </span>
            <Button
              type="button"
              variant="outline"
              size="xs"
              onClick={() => void handleStop()}
            >
              <Square className="size-3" aria-hidden />
              Stop
            </Button>
          </div>
        )}

        {openFile && (
          <div className="flex items-center gap-1.5 px-3 text-[12px] text-muted-foreground">
            <FileText className="size-3.5 shrink-0" aria-hidden />
            {about ? (
              <>
                <span className="min-w-0 truncate">
                  About {about.path}
                  {about.selection ? " (highlighted text)" : ""}
                </span>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-xs"
                  aria-label="Leave the file out"
                  onClick={() => setLeftOut(openKey)}
                >
                  <X className="size-3.5" aria-hidden />
                </Button>
              </>
            ) : (
              <Button type="button" variant="ghost" size="xs" onClick={() => setLeftOut(null)}>
                Ask about {openFile.path}
              </Button>
            )}
          </div>
        )}

        <div className="flex items-end gap-1.5 rounded-[22px] bg-muted p-1 focus-within:ring-2 focus-within:ring-ring has-[textarea[aria-invalid=true]]:ring-2 has-[textarea[aria-invalid=true]]:ring-destructive">
          <textarea
            ref={inputRef}
            value={draft}
            readOnly={isRunningHere}
            onChange={(e) => {
              setDraftFor(channelId, e.currentTarget.value);
              if (error) setErrorFor(channelId, undefined);
            }}
            onKeyDown={onKeyDown}
            rows={1}
            aria-label="Message"
            aria-invalid={tooLong || undefined}
            placeholder="Ask the assistant…"
            className="no-scrollbar min-h-[34px] max-h-[100px] min-w-0 flex-1 resize-none rounded-[18px] border-0 bg-transparent px-3 py-[7px] text-[13.5px] leading-[20px] text-foreground outline-none ring-0 placeholder:text-muted-foreground read-only:opacity-50"
          />

          {isRunningHere ? (
            <button
              type="button"
              aria-label="Stop"
              onClick={() => void handleStop()}
              className="dash-control flex size-[34px] shrink-0 items-center justify-center rounded-full bg-primary text-primary-foreground transition-colors hover:bg-primary/90"
            >
              <Square className="size-3.5 fill-current" aria-hidden />
            </button>
          ) : (
            <button
              type="button"
              aria-label="Send"
              disabled={isRunningElsewhere || trimmedCount === 0 || tooLong}
              onClick={() => void send(channelId, draft, false)}
              className={cn(
                "dash-control flex size-[34px] shrink-0 items-center justify-center rounded-full transition-colors disabled:cursor-default disabled:opacity-50",
                !isRunningElsewhere && trimmedCount > 0 && !tooLong
                  ? "bg-primary text-primary-foreground hover:bg-primary/90"
                  : "bg-transparent text-muted-foreground",
              )}
            >
              <ArrowUp className="size-4" aria-hidden />
            </button>
          )}
        </div>

        <div
          className={`flex flex-wrap items-center gap-x-3 px-3 text-[11px] tabular-nums text-muted-foreground ${contextText ? "justify-between" : "justify-center"}`}
        >
          <span className={tooLong ? "text-destructive" : undefined}>
            {tooLong
              ? `Too long (${count.toLocaleString()} / 8,000)`
              : count >= 7_000
                ? `${count.toLocaleString()} / 8,000`
                : "Enter to send · Shift+Enter for new line"}
          </span>
          {contextText && (
            <span className="ml-auto flex items-center gap-1.5 whitespace-nowrap">
              <ContextRing context={context} />
              {contextText}
            </span>
          )}
        </div>
      </div>
    </div>
  );
}
