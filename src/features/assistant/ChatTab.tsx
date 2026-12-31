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
import { ASSISTANT_KEYS, otherModelName, useAssistantHistory, useAssistantStatus } from "@/lib/assistantQueries";
import { assistantCancel, assistantSend, errorText } from "@/lib/commands";
import { formatDhakaTime } from "@/features/dashboard/assistantItems";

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

export function ChatTab({ inputRef }: { inputRef: RefObject<HTMLTextAreaElement | null> }) {
  const qc = useQueryClient();
  const { data: status } = useAssistantStatus();
  const { data: history = [], isLoading: historyLoading, isError: historyError } = useAssistantHistory();

  const [draft, setDraft] = useState("");
  const [running, setRunning] = useState(false);
  const [pendingUser, setPendingUser] = useState<string | null>(null);
  const [liveAnswer, setLiveAnswer] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [otherModel, setOtherModel] = useState<{ name: string; text: string } | null>(null);
  const [announcement, setAnnouncement] = useState("");

  const runningRef = useRef(false);
  const mountedRef = useRef(true);
  const scrollRef = useRef<HTMLDivElement>(null);
  const atBottomRef = useRef(true);
  const bufferRef = useRef("");
  const rafRef = useRef<number | null>(null);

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
    if (!atBottomRef.current) return;
    const el = scrollRef.current;
    if (el) {
      el.scrollTop = el.scrollHeight;
    }
  }, [history.length, liveAnswer, pendingUser]);

  const count = charCount(draft);
  const trimmedCount = charCount(draft.trim());
  const tooLong = count > MAX_MESSAGE_CHARS;

  const send = async (text: string, replace: boolean) => {
    const trimmed = text.trim();
    if (runningRef.current) return;
    if (!trimmed) return;
    if (charCount(trimmed) > MAX_MESSAGE_CHARS) {
      setError("Message must be 1 to 8,000 characters.");
      return;
    }

    runningRef.current = true;
    setRunning(true);
    setError(null);
    setOtherModel(null);
    setAnnouncement("");
    setDraft("");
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
      await assistantSend(trimmed, replace, channel);
      clearPendingStream();
      await Promise.all([
        qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.history }),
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
        setDraft(text);
        const other = otherModelName(err);
        if (other) {
          setOtherModel({ name: other, text });
        } else {
          setError(formatChatError(err));
        }
      }
    } finally {
      runningRef.current = false;
      if (mountedRef.current) {
        setRunning(false);
      }
    }
  };

  const handleStop = async () => {
    try {
      await assistantCancel();
    } catch (err) {
      if (mountedRef.current) {
        setError(formatChatError(err));
      }
    }
  };

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key !== "Enter") return;
    if (e.shiftKey) return;
    if (e.nativeEvent.isComposing || e.keyCode === 229) return;
    e.preventDefault();
    if (running || tooLong) return;
    void send(draft, false);
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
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
        {!historyLoading && !historyError && history.length === 0 && pendingUser === null && (
          <p className="text-[13px] text-muted-foreground">
            Ask about your tasks, mail, meetings, or reminders.
          </p>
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

        {pendingUser !== null && (
          <div className="ml-8 rounded-lg border border-border bg-card px-3 py-2">
            <p className="whitespace-pre-wrap break-words text-[13px] text-foreground">
              {pendingUser}
            </p>
          </div>
        )}

        {running && (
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
                disabled={running}
                onClick={() => void send(otherModel.text, true)}
              >
                Replace
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="xs"
                onClick={() => setOtherModel(null)}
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
              disabled={running || tooLong}
              onClick={() => void send(draft, false)}
            >
              Try again
            </Button>
          </div>
        )}

        <textarea
          ref={inputRef}
          value={draft}
          readOnly={running}
          onChange={(e) => {
            setDraft(e.currentTarget.value);
            if (error) setError(null);
          }}
          onKeyDown={onKeyDown}
          rows={3}
          aria-label="Message"
          aria-invalid={tooLong || undefined}
          placeholder="Ask the assistant…"
          className="w-full resize-none rounded-lg border border-input bg-transparent px-2.5 py-2 text-[13px] text-foreground outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 read-only:opacity-50 aria-invalid:border-destructive dark:bg-input/30"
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

          {running ? (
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
              disabled={trimmedCount === 0 || tooLong}
              onClick={() => void send(draft, false)}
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
