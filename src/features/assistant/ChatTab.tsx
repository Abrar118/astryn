import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type RefObject,
} from "react";
import { Channel } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { useQueryClient } from "@tanstack/react-query";
import ReactMarkdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { Send, Square } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  ASSISTANT_KEYS,
  otherModelName,
  useAssistantChannels,
  useAssistantHistory,
  useAssistantStatus,
} from "@/lib/assistantQueries";
import {
  MAIN_CHANNEL_ID,
  assistantCancel,
  assistantSend,
  errorText,
  markAssistantChannelRead,
} from "@/lib/commands";
import { formatDhakaTime } from "@/features/dashboard/assistantItems";
import { ChannelBar } from "./ChannelBar";

const MAX_MESSAGE_CHARS = 8_000;
const BOTTOM_THRESHOLD_PX = 24;
const SERVER_DOWN_MSG = "The model server isn't running. Start it with: llm start";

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

function formatChatError(err: unknown): string {
  const msg = errorText(err);
  if (msg === "The model server isn't running." || msg.includes("isn't running")) {
    return SERVER_DOWN_MSG;
  }
  return msg;
}

function charCount(text: string): number {
  return [...text].length;
}

function AssistantMarkdown({ content }: { content: string }) {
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
}

export function ChatTab({
  inputRef,
  visible = true,
}: {
  inputRef: RefObject<HTMLTextAreaElement | null>;
  visible?: boolean;
}) {
  const qc = useQueryClient();
  const { data: status } = useAssistantStatus();
  const { data: channelsData } = useAssistantChannels();
  const channels = channelsData ?? [];

  const [channelId, setChannelId] = useState(MAIN_CHANNEL_ID);
  const { data: history = [], isLoading: historyLoading, isError: historyError } = useAssistantHistory(channelId);

  const [drafts, setDrafts] = useState<Record<number, string>>({});
  const [runningChannelId, setRunningChannelId] = useState<number | null>(null);
  const [pendingUser, setPendingUser] = useState<string | null>(null);
  const [liveAnswer, setLiveAnswer] = useState("");
  const [errors, setErrors] = useState<Record<number, string | undefined>>({});
  const [otherModels, setOtherModels] = useState<Record<number, { name: string; text: string } | undefined>>({});
  const [announcement, setAnnouncement] = useState("");

  const runningRef = useRef(false);
  const mountedRef = useRef(true);
  const scrollRef = useRef<HTMLDivElement>(null);
  const atBottomRef = useRef(true);
  const bufferRef = useRef("");
  const rafRef = useRef<number | null>(null);
  const markedUnreadRef = useRef<Set<number>>(new Set());

  const setDraftFor = useCallback((id: number, value: string) => {
    setDrafts((prev) => ({ ...prev, [id]: value }));
  }, []);

  const setErrorFor = useCallback((id: number, message: string | undefined) => {
    setErrors((prev) => ({ ...prev, [id]: message }));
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
    if (!mountedRef.current || !bufferRef.current) return;
    const chunk = bufferRef.current;
    bufferRef.current = "";
    setLiveAnswer((prev) => prev + chunk);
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
  }, [channelId, history.length, isRunningHere, liveAnswer, pendingUser]);

  const count = charCount(draft);
  const trimmedCount = charCount(draft.trim());
  const tooLong = count > MAX_MESSAGE_CHARS;

  const send = async (targetChannelId: number, text: string, replace: boolean) => {
    const trimmed = text.trim();
    if (runningRef.current) return;
    if (!trimmed) return;
    if (charCount(trimmed) > MAX_MESSAGE_CHARS) {
      setErrorFor(targetChannelId, "Message must be 1 to 8,000 characters.");
      return;
    }

    runningRef.current = true;
    setRunningChannelId(targetChannelId);
    setErrorFor(targetChannelId, undefined);
    setOtherModelFor(targetChannelId, undefined);
    setAnnouncement("");
    setDraftFor(targetChannelId, "");
    setPendingUser(trimmed);
    setLiveAnswer("");
    clearPendingStream();
    atBottomRef.current = true;

    const channel = new Channel<string>((chunk) => {
      if (!chunk) return;
      bufferRef.current += chunk;
      scheduleFlush();
    });

    try {
      await assistantSend(targetChannelId, trimmed, replace, channel);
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
        setAnnouncement("Answer ready");
      }
    } catch (err) {
      clearPendingStream();
      if (mountedRef.current) {
        setPendingUser(null);
        setLiveAnswer("");
        setDraftFor(targetChannelId, text);
        const other = otherModelName(err);
        if (other) {
          setOtherModelFor(targetChannelId, { name: other, text });
        } else {
          setErrorFor(targetChannelId, formatChatError(err));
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
        setErrorFor(channelId, formatChatError(err));
      }
    }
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
        className="drawer-scrollbar flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-4 py-3"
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
          <p className="text-[13px] text-muted-foreground">{emptyText}</p>
        )}

        {history.map((msg) => {
          const time = formatDhakaTime(msg.createdAt);
          if (msg.role === "user") {
            return (
              <div key={msg.id} className="ml-8 rounded-lg border border-border bg-card px-3 py-2">
                <p className="whitespace-pre-wrap break-words text-[13px] text-foreground">
                  {msg.content}
                </p>
                {time && (
                  <p className="mt-1 text-right text-[11px] tabular-nums text-muted-foreground">
                    {time}
                  </p>
                )}
              </div>
            );
          }
          return (
            <div key={msg.id} className="mr-4 flex flex-col gap-1">
              <span className="text-[11px] font-medium text-muted-foreground">
                Assistant{time ? ` · ${time}` : ""}
              </span>
              <AssistantMarkdown content={msg.content} />
            </div>
          );
        })}

        {isRunningHere && pendingUser !== null && (
          <div className="ml-8 rounded-lg border border-border bg-card px-3 py-2">
            <p className="whitespace-pre-wrap break-words text-[13px] text-foreground">
              {pendingUser}
            </p>
          </div>
        )}

        {isRunningHere && (
          <div className="mr-4 flex flex-col gap-1">
            <span className="text-[11px] font-medium text-muted-foreground">Assistant</span>
            {liveAnswer ? (
              <AssistantMarkdown content={liveAnswer} />
            ) : (
              <p className="text-[13px] text-muted-foreground">Thinking…</p>
            )}
          </div>
        )}
      </div>

      <div className="flex shrink-0 flex-col gap-2 border-t border-border bg-background px-3 py-3">
        {status?.router === "down" && !error && !otherModel && (
          <p className="rounded-md border border-warning/40 bg-card px-3 py-2 text-[12px] text-foreground">
            {SERVER_DOWN_MSG}
          </p>
        )}

        {otherModel && (
          <div
            role="alert"
            className="flex flex-wrap items-center gap-2 rounded-md border border-border bg-card px-3 py-2 text-[12px] text-foreground"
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
            className="flex flex-wrap items-center gap-2 rounded-md border border-destructive/40 bg-card px-3 py-2 text-[12px] text-foreground"
          >
            <span className="min-w-0 flex-1 break-words text-destructive">{error}</span>
            <Button
              type="button"
              variant="outline"
              size="xs"
              disabled={isAnyRunning || tooLong}
              onClick={() => void send(channelId, draft, false)}
            >
              Try again
            </Button>
          </div>
        )}

        {isRunningElsewhere && (
          <div className="flex items-center justify-between gap-2 rounded-md bg-muted px-3 py-1.5 text-[12px] text-muted-foreground">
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

        <textarea
          ref={inputRef}
          value={draft}
          readOnly={isRunningHere}
          onChange={(e) => {
            setDraftFor(channelId, e.currentTarget.value);
            if (error) setErrorFor(channelId, undefined);
          }}
          onKeyDown={onKeyDown}
          rows={3}
          aria-label="Message"
          aria-invalid={tooLong || undefined}
          placeholder="Ask the assistant…"
          className="w-full resize-none rounded-lg border-0 bg-muted px-2.5 py-2 text-[13px] text-foreground outline-none ring-0 placeholder:text-muted-foreground focus-visible:ring-2 focus-visible:ring-ring read-only:opacity-50 aria-invalid:ring-2 aria-invalid:ring-destructive"
        />

        <div className="flex items-center justify-between gap-2">
          <span
            className={`text-[11px] tabular-nums ${tooLong ? "text-destructive" : "text-muted-foreground"}`}
          >
            {tooLong
              ? `Too long (${count.toLocaleString()} / 8,000)`
              : count >= 7_000
                ? `${count.toLocaleString()} / 8,000`
                : "Enter to send · Shift+Enter for new line"}
          </span>

          {isRunningHere ? (
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() => void handleStop()}
            >
              <Square className="size-3.5" aria-hidden />
              Stop
            </Button>
          ) : (
            <Button
              type="button"
              size="sm"
              disabled={isRunningElsewhere || trimmedCount === 0 || tooLong}
              onClick={() => void send(channelId, draft, false)}
            >
              <Send className="size-3.5" aria-hidden />
              Send
            </Button>
          )}
        </div>
      </div>
    </div>
  );
}
