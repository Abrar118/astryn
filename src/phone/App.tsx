import { useCallback, useEffect, useRef, useState } from "react";
import { Approvals } from "./Approvals";
import { Channels, MAIN_CHANNEL_ID, orderChannels } from "./Channels";
import { Conversation, type ActiveStream } from "./Conversation";
import {
  WIDE_QUERY,
  detectDevice,
  deviceLabel,
  isStandalone,
  matchesMedia,
  useRightCollapsible,
  useWide,
} from "./device";
import { More } from "./More";
import { News, type NewsFilter } from "./News";
import { Work } from "./Work";
import { Pair } from "./Pair";
import { Today } from "./Today";
import {
  SignedOut,
  Unreachable,
  getApprovals,
  getAttention,
  getBrief,
  getChannels,
  getChat,
  getReminders,
  getState,
  markChannelRead,
  type ApprovalView,
  type BriefRow,
  type ChannelView,
  type MessageRow,
  type PhoneState,
  type RankedItem,
  type ReminderRow,
} from "./api";
import { connectPhoneEvents } from "./events";
import { NO_ACTIVITY, addChatEvents, type ChatEvent } from "../lib/chatActivity";
import { useKeyboardInset } from "./keyboard";
import { Icon, StatusMark, TabBar, type TabId } from "./ui";

const VALID_TABS: readonly TabId[] = ["today", "work", "news", "chat", "approvals", "more"];
const MAX_CACHED_CHANNELS = 10;
const STREAM_HIDDEN_FLUSH_MS = 50;

function sameMessages(a: MessageRow[], b: MessageRow[]): boolean {
  if (a.length !== b.length) {
    return false;
  }
  for (let i = 0; i < a.length; i += 1) {
    const ma = a[i];
    const mb = b[i];
    if (
      ma.id !== mb.id ||
      ma.role !== mb.role ||
      ma.content !== mb.content ||
      ma.createdAt !== mb.createdAt
    ) {
      return false;
    }
  }
  return true;
}

function setChannelCache(
  cache: Map<number, MessageRow[]>,
  channelId: number,
  rows: MessageRow[],
): void {
  if (cache.has(channelId)) {
    cache.delete(channelId);
  }
  cache.set(channelId, rows);
  while (cache.size > MAX_CACHED_CHANNELS) {
    const oldest = cache.keys().next().value;
    if (oldest === undefined) {
      break;
    }
    cache.delete(oldest);
  }
}

export function parseInitialTab(search: string = window.location.search): TabId {
  const param = new URLSearchParams(search).get("tab");
  if (param && (VALID_TABS as readonly string[]).includes(param)) {
    return param as TabId;
  }
  return "today";
}

type ScreenState =
  | { kind: "loading" }
  | { kind: "pair" }
  | { kind: "unreachable" }
  | { kind: "error"; message: string }
  | { kind: "ready"; data: PhoneState };

interface SentQuestion {
  channelId: number;
  text: string;
  /** Newest message id before sending; a saved question has a higher one. */
  lastId: number;
  /** The PC answered the request. Events can arrive before that. */
  accepted: boolean;
  early: "done" | "error" | "reload" | null;
}

export function App() {
  useKeyboardInset();
  const wide = useWide();
  const rightCollapsible = useRightCollapsible();
  const [rightOpen, setRightOpen] = useState(false);
  const [focusApprovalsPending, setFocusApprovalsPending] = useState(
    () => parseInitialTab() === "approvals" && matchesMedia(WIDE_QUERY),
  );
  const [screen, setScreen] = useState<ScreenState>({ kind: "loading" });
  const [tab, setTab] = useState<TabId>(() => parseInitialTab());
  const [newsFilter, setNewsFilter] = useState<NewsFilter>("all");
  const [newsVersion, setNewsVersion] = useState(0);
  const [openChannelId, setOpenChannelId] = useState<number | null>(null);
  const [checking, setChecking] = useState(false);
  const [connected, setConnected] = useState(true);

  const [brief, setBrief] = useState<BriefRow | null>(null);
  const [attention, setAttention] = useState<RankedItem[]>([]);
  const [channels, setChannels] = useState<ChannelView[]>([]);
  const [messages, setMessages] = useState<MessageRow[]>([]);
  const [messagesLoading, setMessagesLoading] = useState(false);
  const [messagesError, setMessagesError] = useState<string | null>(null);
  const [approvals, setApprovals] = useState<ApprovalView[]>([]);
  const [approvalsLoaded, setApprovalsLoaded] = useState(false);
  const [approvalsLoading, setApprovalsLoading] = useState(false);
  const [approvalsError, setApprovalsError] = useState<string | null>(null);
  const [reminders, setReminders] = useState<ReminderRow[]>([]);
  const [drafts, setDrafts] = useState<Record<number, string>>({});
  const [streaming, setStreaming] = useState<ActiveStream | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  const [updateAvailable, setUpdateAvailable] = useState(false);

  const wideRef = useRef(wide);
  wideRef.current = wide;
  const prevWideRef = useRef(wide);
  const channelsRef = useRef<ChannelView[]>(channels);
  channelsRef.current = channels;
  const approvalsRegionRef = useRef<HTMLElement>(null);
  const tabRef = useRef<TabId>(tab);
  tabRef.current = tab;
  const openChannelIdRef = useRef<number | null>(openChannelId);
  openChannelIdRef.current = openChannelId;
  const chatReqSeqRef = useRef(0);
  const chatCacheRef = useRef<Map<number, MessageRow[]>>(new Map());
  const messagesRef = useRef<MessageRow[]>(messages);
  messagesRef.current = messages;
  /** What arrived since the last frame. */
  const streamBufRef = useRef<{ channelId: number; text: string; events: ChatEvent[] } | null>(null);
  const streamFlushRafRef = useRef<number | null>(null);
  const streamFlushTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  /** The question being answered. The PC saves it only together with its answer. */
  const sentRef = useRef<SentQuestion | null>(null);
  const toastTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const cancelStreamFlush = useCallback(() => {
    if (streamFlushRafRef.current !== null) {
      if (typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(streamFlushRafRef.current);
      }
      streamFlushRafRef.current = null;
    }
    if (streamFlushTimerRef.current !== null) {
      clearTimeout(streamFlushTimerRef.current);
      streamFlushTimerRef.current = null;
    }
  }, []);

  const flushStreamBuffer = useCallback(() => {
    cancelStreamFlush();
    const pending = streamBufRef.current;
    if (!pending) {
      return;
    }
    streamBufRef.current = null;
    setStreaming((prev) => {
      const base = prev && prev.channelId === pending.channelId ? prev : null;
      return {
        channelId: pending.channelId,
        text: (base?.text ?? "") + pending.text,
        activity: addChatEvents(base?.activity ?? NO_ACTIVITY, pending.events),
      };
    });
  }, [cancelStreamFlush]);

  const dropStreamBuffer = useCallback(
    (channelId?: number) => {
      if (channelId === undefined || streamBufRef.current?.channelId === channelId) {
        streamBufRef.current = null;
        cancelStreamFlush();
      }
    },
    [cancelStreamFlush],
  );

  const scheduleStreamFlush = useCallback(() => {
    if (streamFlushRafRef.current !== null || streamFlushTimerRef.current !== null) {
      return;
    }
    if (document.visibilityState === "hidden" || typeof requestAnimationFrame !== "function") {
      streamFlushTimerRef.current = setTimeout(() => {
        streamFlushTimerRef.current = null;
        flushStreamBuffer();
      }, STREAM_HIDDEN_FLUSH_MS);
    } else {
      streamFlushRafRef.current = requestAnimationFrame(() => {
        streamFlushRafRef.current = null;
        flushStreamBuffer();
      });
    }
  }, [flushStreamBuffer]);

  useEffect(() => {
    return () => {
      cancelStreamFlush();
    };
  }, [cancelStreamFlush]);

  const streamBuffer = useCallback((channelId: number) => {
    if (streamBufRef.current?.channelId !== channelId) {
      streamBufRef.current = { channelId, text: "", events: [] };
    }
    return streamBufRef.current;
  }, []);

  useEffect(() => {
    const worker = navigator.serviceWorker;
    if (!worker) {
      return;
    }
    const onMessage = (event: MessageEvent) => {
      const data: unknown = event.data;
      if (
        data &&
        typeof data === "object" &&
        (data as { type?: unknown }).type === "updated"
      ) {
        setUpdateAvailable(true);
      }
    };
    worker.addEventListener("message", onMessage);
    return () => {
      worker.removeEventListener("message", onMessage);
    };
  }, []);

  const showToast = useCallback((message: string) => {
    if (toastTimerRef.current !== null) {
      clearTimeout(toastTimerRef.current);
    }
    setToast(message);
    toastTimerRef.current = setTimeout(() => {
      toastTimerRef.current = null;
      setToast(null);
    }, 4_000);
  }, []);

  useEffect(() => {
    return () => {
      if (toastTimerRef.current !== null) {
        clearTimeout(toastTimerRef.current);
      }
    };
  }, []);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Tab") {
        document.documentElement.dataset.kbd = "1";
      }
    };
    const onPointerDown = () => {
      delete document.documentElement.dataset.kbd;
    };
    document.addEventListener("keydown", onKeyDown);
    document.addEventListener("pointerdown", onPointerDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      document.removeEventListener("pointerdown", onPointerDown);
    };
  }, []);

  /** Puts an unanswered question back in the message box. */
  const restoreSent = useCallback(() => {
    const sent = sentRef.current;
    sentRef.current = null;
    if (sent) {
      setDrafts((prev) =>
        prev[sent.channelId]?.trim()
          ? { ...prev, [sent.channelId]: `${sent.text}\n${prev[sent.channelId]}` }
          : { ...prev, [sent.channelId]: sent.text },
      );
    }
  }, []);

  const handleSignedOut = useCallback(() => {
    sentRef.current = null;
    dropStreamBuffer();
    chatCacheRef.current.clear();
    chatReqSeqRef.current += 1;
    openChannelIdRef.current = null;
    messagesRef.current = [];
    setBrief(null);
    setAttention([]);
    setChannels([]);
    setMessages([]);
    setMessagesError(null);
    setApprovals([]);
    setApprovalsLoaded(false);
    setApprovalsError(null);
    setReminders([]);
    setDrafts({});
    setStreaming(null);
    setOpenChannelId(null);
    setToast(null);
    setScreen({ kind: "pair" });
  }, [dropStreamBuffer]);

  const refreshState = useCallback(async () => {
    try {
      const data = await getState();
      setScreen((prev) => (prev.kind === "ready" ? { kind: "ready", data } : prev));
      return data;
    } catch (err) {
      if (err instanceof SignedOut) {
        handleSignedOut();
      }
      return null;
    }
  }, [handleSignedOut]);

  const refreshBriefAndAttention = useCallback(async () => {
    const [briefRes, attentionRes] = await Promise.allSettled([getBrief(), getAttention()]);
    if (briefRes.status === "fulfilled") {
      setBrief(briefRes.value);
    } else if (briefRes.reason instanceof SignedOut) {
      handleSignedOut();
      return;
    }
    if (attentionRes.status === "fulfilled") {
      setAttention(attentionRes.value);
    } else if (attentionRes.reason instanceof SignedOut) {
      handleSignedOut();
    }
  }, [handleSignedOut]);

  const refreshChannels = useCallback(async () => {
    try {
      const rows = await getChannels();
      setChannels(rows);
    } catch (err) {
      if (err instanceof SignedOut) {
        handleSignedOut();
      }
    }
  }, [handleSignedOut]);

  const refreshApprovals = useCallback(async () => {
    setApprovalsLoading(true);
    try {
      const rows = await getApprovals();
      setApprovals(rows);
      setApprovalsLoaded(true);
      setApprovalsError(null);
      const pendingCount = rows.filter((a) => a.status === "pending").length;
      setScreen((prev) =>
        prev.kind === "ready"
          ? { kind: "ready", data: { ...prev.data, pendingApprovals: pendingCount } }
          : prev,
      );
    } catch (err) {
      if (err instanceof SignedOut) {
        handleSignedOut();
        return;
      }
      setApprovalsError(
        err instanceof Error && err.message ? err.message : "Could not load approvals.",
      );
    } finally {
      setApprovalsLoading(false);
    }
  }, [handleSignedOut]);

  const refreshReminders = useCallback(async () => {
    try {
      const rows = await getReminders();
      setReminders(rows);
    } catch (err) {
      if (err instanceof SignedOut) {
        handleSignedOut();
      }
    }
  }, [handleSignedOut]);

  const refreshOpenChat = useCallback(
    async (channelId: number, markReadIfVisible: boolean) => {
      const seq = ++chatReqSeqRef.current;
      const hasCached = chatCacheRef.current.has(channelId);
      if (!hasCached) {
        setMessagesLoading(true);
      }
      setMessagesError(null);
      try {
        const rows = await getChat(channelId);
        if (chatReqSeqRef.current !== seq || openChannelIdRef.current !== channelId) {
          return;
        }
        const current = messagesRef.current;
        const next = sameMessages(current, rows) ? current : rows;
        setChannelCache(chatCacheRef.current, channelId, next);
        if (next !== current) {
          messagesRef.current = next;
          setMessages(next);
        }
        const channelVisible = wideRef.current
          ? tabRef.current !== "more"
          : tabRef.current === "chat";
        if (
          markReadIfVisible &&
          channelVisible &&
          document.visibilityState === "visible"
        ) {
          void markChannelRead(channelId)
            .then(() => {
              setChannels((prev) =>
                prev.map((c) => (c.id === channelId ? { ...c, unread: false } : c)),
              );
            })
            .catch((err) => {
              if (err instanceof SignedOut) {
                handleSignedOut();
              }
            });
        }
      } catch (err) {
        if (chatReqSeqRef.current !== seq) {
          return;
        }
        if (err instanceof SignedOut) {
          handleSignedOut();
          return;
        }
        setMessagesError(
          err instanceof Error && err.message ? err.message : "Could not load this conversation.",
        );
      } finally {
        if (chatReqSeqRef.current === seq) {
          setMessagesLoading(false);
        }
      }
    },
    [handleSignedOut],
  );

  /** After a gap in the stream: was the sent question answered, still running, or lost? */
  const settleSent = useCallback(
    async (busy: boolean) => {
      const sent = sentRef.current;
      if (!sent) {
        return;
      }
      if (!sent.accepted) {
        sent.early ??= "reload";
        return;
      }
      let rows: MessageRow[];
      try {
        rows = await getChat(sent.channelId);
      } catch {
        return;
      }
      if (sentRef.current !== sent) {
        return;
      }
      const saved = rows.some(
        (m) => m.id > sent.lastId && m.role === "user" && m.content === sent.text,
      );
      if (!saved && busy) {
        setStreaming((prev) => prev ?? { channelId: sent.channelId, text: "" });
        return;
      }
      dropStreamBuffer(sent.channelId);
      setStreaming((prev) => (prev && prev.channelId === sent.channelId ? null : prev));
      if (saved) {
        sentRef.current = null;
      } else {
        restoreSent();
        showToast("Your last message got no answer. It is back in the message box.");
      }
      if (openChannelIdRef.current === sent.channelId) {
        void refreshOpenChat(sent.channelId, true);
      }
    },
    [dropStreamBuffer, refreshOpenChat, restoreSent, showToast],
  );

  const reloadAll = useCallback(() => {
    // The state is read first, so "not busy" means the messages read next are final.
    void refreshState().then((data) => (data ? settleSent(data.chatBusy === true) : undefined));
    void refreshChannels();
    void refreshApprovals();
    if (
      openChannelIdRef.current !== null &&
      openChannelIdRef.current !== sentRef.current?.channelId
    ) {
      dropStreamBuffer(openChannelIdRef.current);
      setStreaming((prev) =>
        prev && prev.channelId === openChannelIdRef.current ? null : prev,
      );
      void refreshOpenChat(openChannelIdRef.current, true);
    }
    if (wideRef.current) {
      void refreshBriefAndAttention();
      void refreshReminders();
    } else if (tabRef.current === "today") {
      void refreshBriefAndAttention();
    } else if (tabRef.current === "more") {
      void refreshReminders();
    }
  }, [
    dropStreamBuffer,
    refreshApprovals,
    refreshBriefAndAttention,
    refreshChannels,
    refreshOpenChat,
    refreshReminders,
    refreshState,
    settleSent,
  ]);

  const loadState = useCallback(async () => {
    setChecking(true);
    try {
      const data = await getState();
      setScreen({ kind: "ready", data });
      void refreshBriefAndAttention();
      void refreshChannels();
      void refreshApprovals();
      void refreshReminders();
    } catch (err) {
      if (err instanceof SignedOut) {
        handleSignedOut();
      } else if (err instanceof Unreachable) {
        setScreen({ kind: "unreachable" });
      } else {
        setScreen({
          kind: "error",
          message: err instanceof Error && err.message ? err.message : "Could not reach Astryn.",
        });
      }
    } finally {
      setChecking(false);
    }
  }, [
    handleSignedOut,
    refreshApprovals,
    refreshBriefAndAttention,
    refreshChannels,
    refreshReminders,
  ]);

  useEffect(() => {
    void loadState();
  }, [loadState]);

  const isReady = screen.kind === "ready";
  const showNews = screen.kind === "ready" && screen.data.news === true;

  useEffect(() => {
    if (isReady && !showNews && tab === "news") {
      setTab("today");
    }
  }, [isReady, showNews, tab]);

  useEffect(() => {
    if (!isReady) {
      return;
    }
    return connectPhoneEvents({
      onConnectionChange: (isOnline) => {
        setConnected(isOnline);
      },
      onChatText: (channelId, delta) => {
        streamBuffer(channelId).text += delta;
        scheduleStreamFlush();
      },
      onChatActivity: (channelId, event) => {
        streamBuffer(channelId).events.push(event);
        scheduleStreamFlush();
      },
      onChatDone: (channelId) => {
        const sent = sentRef.current;
        if (sent?.accepted) {
          // Only one answer runs at a time, so ours is over too, even if this was another phone's.
          void settleSent(false);
        } else if (sent?.channelId === channelId) {
          sent.early = "done";
        }
        dropStreamBuffer(channelId);
        setStreaming((prev) => (prev && prev.channelId === channelId ? null : prev));
        void refreshChannels();
        if (openChannelIdRef.current === channelId) {
          void refreshOpenChat(channelId, true);
        }
      },
      onChatError: (channelId, error) => {
        const sent = sentRef.current;
        if (sent?.accepted && sent.channelId !== channelId) {
          void settleSent(false);
        } else if (sent?.accepted) {
          restoreSent();
        } else if (sent?.channelId === channelId) {
          sent.early = "error";
        }
        dropStreamBuffer(channelId);
        setStreaming((prev) => (prev && prev.channelId === channelId ? null : prev));
        showToast(error || "Could not get an answer.");
        void refreshChannels();
        if (openChannelIdRef.current === channelId) {
          void refreshOpenChat(channelId, true);
        }
      },
      onGaveUp: () => {
        // Signs out if this phone was removed on the PC.
        void refreshState();
      },
      onApprovals: () => {
        void refreshApprovals();
        void refreshState();
      },
      onBrief: () => {
        void refreshBriefAndAttention();
      },
      onNews: () => {
        setNewsVersion((prev) => prev + 1);
      },
      onResync: () => {
        reloadAll();
      },
      onReopen: () => {
        reloadAll();
      },
    });
  }, [
    dropStreamBuffer,
    isReady,
    refreshApprovals,
    refreshBriefAndAttention,
    refreshChannels,
    refreshOpenChat,
    refreshState,
    reloadAll,
    restoreSent,
    scheduleStreamFlush,
    settleSent,
    showToast,
    streamBuffer,
  ]);

  const handleOpenChannel = useCallback(
    (channelId: number) => {
      flushStreamBuffer();
      setTab("chat");
      openChannelIdRef.current = channelId;
      setOpenChannelId(channelId);
      const cached = chatCacheRef.current.get(channelId);
      if (cached) {
        setChannelCache(chatCacheRef.current, channelId, cached);
        messagesRef.current = cached;
        setMessages(cached);
        setMessagesLoading(false);
      } else {
        messagesRef.current = [];
        setMessages([]);
        setMessagesLoading(true);
      }
      setMessagesError(null);
      void refreshOpenChat(channelId, false);
    },
    [flushStreamBuffer, refreshOpenChat],
  );

  const handleBackFromChannel = useCallback(() => {
    flushStreamBuffer();
    chatReqSeqRef.current += 1;
    openChannelIdRef.current = null;
    setOpenChannelId(null);
    void refreshChannels();
  }, [flushStreamBuffer, refreshChannels]);

  const handleTabSelect = useCallback(
    (nextTab: TabId) => {
      setTab(nextTab);
      openChannelIdRef.current = null;
      setOpenChannelId(null);
      if (nextTab === "today") {
        void refreshBriefAndAttention();
      } else if (nextTab === "chat") {
        void refreshChannels();
      } else if (nextTab === "approvals") {
        void refreshApprovals();
      } else if (nextTab === "more") {
        void refreshReminders();
      }
    },
    [refreshApprovals, refreshBriefAndAttention, refreshChannels, refreshReminders],
  );

  const handleDraftChange = useCallback((channelId: number, value: string) => {
    setDrafts((prev) => ({ ...prev, [channelId]: value }));
  }, []);

  const handleSending = useCallback((channelId: number, text: string) => {
    sentRef.current = {
      channelId,
      text,
      lastId: Math.max(0, ...messagesRef.current.map((m) => m.id)),
      accepted: false,
      early: null,
    };
  }, []);

  /** The request failed. The text is still in the message box. */
  const handleSendFailed = useCallback(() => {
    sentRef.current = null;
  }, []);

  const handleMessageSent = useCallback((channelId: number, text: string) => {
    const nowIso = new Date().toISOString();
    const sent = sentRef.current;
    if (!sent) {
      return;
    }
    sent.accepted = true;
    if (sent.early === "error") {
      sentRef.current = null;
      return;
    }
    setDrafts((prev) => {
      const next = { ...prev };
      delete next[channelId];
      return next;
    });
    if (sent.early === "done") {
      void settleSent(false);
      return;
    }
    if (openChannelIdRef.current === channelId) {
      setMessages((prev) => {
        const next = [
          ...prev,
          { id: -Date.now(), role: "user", content: text, createdAt: nowIso },
        ];
        messagesRef.current = next;
        setChannelCache(chatCacheRef.current, channelId, next);
        return next;
      });
    } else if (chatCacheRef.current.has(channelId)) {
      const cached = chatCacheRef.current.get(channelId)!;
      setChannelCache(chatCacheRef.current, channelId, [
        ...cached,
        { id: -Date.now(), role: "user", content: text, createdAt: nowIso },
      ]);
    }
    setStreaming((prev) => (prev && prev.channelId === channelId ? prev : { channelId, text: "" }));
    if (sent.early === "reload") {
      void refreshState().then((data) => (data ? settleSent(data.chatBusy === true) : undefined));
    }
  }, [refreshState, settleSent]);

  const handleStopRequested = useCallback(() => {
    dropStreamBuffer();
    setStreaming(null);
  }, [dropStreamBuffer]);

  const handleChannelCreated = useCallback(
    (created: ChannelView) => {
      setChannels((prev) => [...prev, created]);
      handleOpenChannel(created.id);
    },
    [handleOpenChannel],
  );

  const handleChannelUpdated = useCallback((updated: ChannelView) => {
    setChannels((prev) => prev.map((c) => (c.id === updated.id ? updated : c)));
  }, []);

  const handleChannelDeleted = useCallback(
    (channelId: number) => {
      if (sentRef.current?.channelId === channelId) {
        sentRef.current = null;
      }
      dropStreamBuffer(channelId);
      chatCacheRef.current.delete(channelId);
      setChannels((prev) => prev.filter((c) => c.id !== channelId));
      setDrafts((prev) => {
        if (!(channelId in prev)) {
          return prev;
        }
        const next = { ...prev };
        delete next[channelId];
        return next;
      });
      setStreaming((prev) => (prev && prev.channelId === channelId ? null : prev));
      if (wideRef.current) {
        handleOpenChannel(MAIN_CHANNEL_ID);
      } else {
        openChannelIdRef.current = null;
        messagesRef.current = [];
        setOpenChannelId(null);
        setMessages([]);
      }
    },
    [dropStreamBuffer, handleOpenChannel],
  );

  const handleOpenMore = useCallback(() => {
    flushStreamBuffer();
    setTab("more");
    void refreshReminders();
  }, [flushStreamBuffer, refreshReminders]);

  const handleOpenWork = useCallback(() => {
    flushStreamBuffer();
    setTab("work");
  }, [flushStreamBuffer]);

  const handleBackToChat = useCallback(() => {
    const nextId = openChannelIdRef.current ?? MAIN_CHANNEL_ID;
    handleOpenChannel(nextId);
  }, [handleOpenChannel]);

  useEffect(() => {
    const enteringWide = !prevWideRef.current && wide;
    prevWideRef.current = wide;
    if (!isReady || !wide) {
      return;
    }
    if (!rightCollapsible) {
      setRightOpen(false);
    }
    if (openChannelIdRef.current === null) {
      const nextChannelId = MAIN_CHANNEL_ID;
      openChannelIdRef.current = nextChannelId;
      setOpenChannelId(nextChannelId);
      const cached = chatCacheRef.current.get(nextChannelId);
      if (cached) {
        setChannelCache(chatCacheRef.current, nextChannelId, cached);
        messagesRef.current = cached;
        setMessages(cached);
        setMessagesLoading(false);
      } else {
        messagesRef.current = [];
        setMessages([]);
        setMessagesLoading(true);
      }
      setMessagesError(null);
      void refreshOpenChat(nextChannelId, false);
    }
    if (tabRef.current === "today" || tabRef.current === "approvals") {
      setTab("chat");
    }
    if (enteringWide) {
      void refreshBriefAndAttention();
      void refreshChannels();
      void refreshApprovals();
      void refreshReminders();
    }
  }, [
    isReady,
    refreshApprovals,
    refreshBriefAndAttention,
    refreshChannels,
    refreshOpenChat,
    refreshReminders,
    rightCollapsible,
    wide,
  ]);

  useEffect(() => {
    if (!isReady || !wide || !focusApprovalsPending) {
      return;
    }
    if (rightCollapsible && !rightOpen) {
      setRightOpen(true);
      return;
    }
    setFocusApprovalsPending(false);
    approvalsRegionRef.current?.focus({ preventScroll: true });
  }, [focusApprovalsPending, isReady, rightCollapsible, rightOpen, wide]);

  useEffect(() => {
    if (!isReady || !wide) {
      return;
    }
    const onKeyDown = (event: KeyboardEvent) => {
      if (document.querySelector('[role="dialog"]')) {
        return;
      }
      if (event.key === "Escape" && rightCollapsible && rightOpen) {
        event.preventDefault();
        setRightOpen(false);
        return;
      }
      if (event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey) {
        if (event.key === "ArrowDown" || event.key === "ArrowUp") {
          const ordered = orderChannels(channelsRef.current);
          if (ordered.length === 0) {
            return;
          }
          const currentId = openChannelIdRef.current ?? MAIN_CHANNEL_ID;
          const idx = Math.max(
            0,
            ordered.findIndex((c) => c.id === currentId),
          );
          const nextIdx =
            event.key === "ArrowDown"
              ? (idx + 1) % ordered.length
              : (idx - 1 + ordered.length) % ordered.length;
          event.preventDefault();
          handleOpenChannel(ordered[nextIdx].id);
          return;
        }
      }
      if ((event.ctrlKey || event.metaKey) && !event.altKey && !event.shiftKey) {
        if (/^[1-9]$/.test(event.key) && isStandalone()) {
          const ordered = orderChannels(channelsRef.current);
          const target = ordered[Number(event.key) - 1];
          if (target) {
            event.preventDefault();
            handleOpenChannel(target.id);
          }
        }
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [handleOpenChannel, isReady, rightCollapsible, rightOpen, wide]);

  const handleChannelRead = useCallback((channelId: number) => {
    setChannels((prev) => prev.map((c) => (c.id === channelId ? { ...c, unread: false } : c)));
  }, []);

  const handleAttentionChanged = useCallback((itemKey: string, urgent: boolean) => {
    setAttention((prev) =>
      prev.map((item) => (item.key === itemKey ? { ...item, labelled: urgent } : item)),
    );
  }, []);

  const handleReminderCompleted = useCallback((id: number) => {
    const nowIso = new Date().toISOString();
    setReminders((prev) =>
      prev.map((item) => (item.id === id ? { ...item, doneAt: nowIso } : item)),
    );
  }, []);

  const handleNotificationsChanged = useCallback((enabled: boolean) => {
    setScreen((prev) =>
      prev.kind === "ready"
        ? { kind: "ready", data: { ...prev.data, notifications: enabled } }
        : prev,
    );
  }, []);

  const updateBar = updateAvailable ? (
    <div className="update-bar glass" role="status">
      <span>Astryn was updated</span>
      <button
        type="button"
        className="bar-note-action"
        onClick={() => window.location.reload()}
      >
        Reload
      </button>
    </div>
  ) : null;

  if (screen.kind === "loading") {
    return (
      <div className="app-shell">
        <main className="state">
          <p className="lead" role="status">
            Connecting…
          </p>
        </main>
        {updateBar}
      </div>
    );
  }

  if (screen.kind === "pair") {
    return (
      <div className="app-shell">
        <Pair onPaired={() => void loadState()} />
        {updateBar}
      </div>
    );
  }

  if (screen.kind === "unreachable") {
    const thisDevice = deviceLabel(detectDevice());
    const unreachableDevice = thisDevice === "this iPhone" ? "this phone" : thisDevice;
    return (
      <div className="app-shell">
        <main className="state">
          <StatusMark kind="off" />
          <h2>Your PC is off, asleep or not on Tailscale</h2>
          <p className="lead">
            Astryn lives on your PC, so there is nothing to show until {unreachableDevice} can reach it.
          </p>
          <ul className="panel">
            <li>
              <div className="set-row">
                <span className="body">Is the PC on and awake?</span>
              </div>
            </li>
            <li>
              <div className="set-row">
                <span className="body">Is Tailscale on, on both?</span>
              </div>
            </li>
            <li>
              <div className="set-row">
                <span className="body">Is Astryn running on the PC?</span>
              </div>
            </li>
          </ul>
          <div className="foot">
            <p className="field-help state-status" role="status">
              {checking ? "Checking…" : "Try again once your PC is reachable."}
            </p>
            <button
              type="button"
              className="btn primary block"
              disabled={checking}
              onClick={() => void loadState()}
            >
              Try again
            </button>
          </div>
        </main>
        {updateBar}
      </div>
    );
  }

  if (screen.kind === "error") {
    return (
      <div className="app-shell">
        <main className="state">
          <StatusMark kind="urgent" />
          <h2>Could not open Astryn</h2>
          <p className="lead" role="alert">
            {screen.message}
          </p>
          <div className="foot">
            <button
              type="button"
              className="btn primary block"
              disabled={checking}
              onClick={() => void loadState()}
            >
              Try again
            </button>
          </div>
        </main>
        {updateBar}
      </div>
    );
  }

  const pendingApprovals = approvalsLoaded
    ? approvals.filter((a) => a.status === "pending").length
    : screen.data.pendingApprovals;
  const hasUnreadChat = channels.some((c) => c.unread);
  const effectiveTab: TabId = tab === "news" && !showNews ? "today" : tab;

  if (wide) {
    const showingMore = tab === "more";
    const showingWork = tab === "work";
    const wideChannelId = openChannelId ?? MAIN_CHANNEL_ID;
    const wideChannel =
      channels.find((c) => c.id === wideChannelId) ??
      channels.find((c) => c.id === MAIN_CHANNEL_ID) ??
      channels[0] ??
      null;
    const rightClasses = rightCollapsible && rightOpen ? "wide-right open" : "wide-right";

    return (
      <div className="app-shell">
        <div className="wide-shell">
          <nav className="wide-left" aria-label="Channels">
            <Channels
              channels={channels}
              compact
              activeChannelId={showingMore || showingWork ? null : wideChannel?.id ?? wideChannelId}
              onOpenChannel={handleOpenChannel}
              onChannelCreated={handleChannelCreated}
              onSignedOut={handleSignedOut}
              footer={
                <>
                <button
                  type="button"
                  className={showingWork ? "wide-foot-link active" : "wide-foot-link"}
                  aria-current={showingWork ? "page" : undefined}
                  onClick={handleOpenWork}
                >
                  <Icon name="work" />
                  <span>Work</span>
                </button>
                <button
                  type="button"
                  className={showingMore ? "wide-foot-link active" : "wide-foot-link"}
                  aria-current={showingMore ? "page" : undefined}
                  onClick={handleOpenMore}
                >
                  <Icon name="more" />
                  <span>Reminders and settings</span>
                </button>
                </>
              }
            />
          </nav>

          <main
            className="wide-mid"
            aria-label={showingWork ? "Work" : showingMore ? "Reminders and settings" : wideChannel?.name ?? "Chat"}
          >
            {showingWork ? (
              <Work wide onSignedOut={handleSignedOut} />
            ) : showingMore ? (
              <More
                reminders={reminders}
                vapidPublicKey={screen.data.vapidPublicKey}
                notificationsEnabled={screen.data.notifications}
                connected={connected}
                wide
                onBackToChat={handleBackToChat}
                onReminderCompleted={handleReminderCompleted}
                onNotificationsChanged={handleNotificationsChanged}
                onSignedOut={handleSignedOut}
              />
            ) : wideChannel ? (
              <Conversation
                channel={wideChannel}
                channels={channels}
                messages={messages}
                loading={messagesLoading}
                loadError={messagesError}
                draft={drafts[wideChannel.id] ?? ""}
                streaming={streaming}
                wide
                showRightToggle={rightCollapsible}
                rightOpen={rightOpen}
                pendingApprovals={pendingApprovals}
                onToggleRight={() => setRightOpen((prev) => !prev)}
                onDraftChange={handleDraftChange}
                onBack={handleBackFromChannel}
                onOpenChannel={handleOpenChannel}
                onChannelUpdated={handleChannelUpdated}
                onChannelDeleted={handleChannelDeleted}
                onChannelRead={handleChannelRead}
                onSending={handleSending}
                onSendFailed={handleSendFailed}
                onMessageSent={handleMessageSent}
                onStopRequested={handleStopRequested}
                onSignedOut={handleSignedOut}
              />
            ) : (
              <div className="wide-loading" role="status">
                Loading conversation…
              </div>
            )}
          </main>

          {rightCollapsible && rightOpen ? (
            <button
              type="button"
              className="wide-right-scrim"
              tabIndex={-1}
              aria-hidden="true"
              onClick={() => setRightOpen(false)}
            />
          ) : null}

          <aside
            ref={approvalsRegionRef}
            className={rightClasses}
            aria-label="Today and approvals"
            tabIndex={-1}
          >
            {rightCollapsible ? (
              <div className="wide-right-close-row">
                <button
                  type="button"
                  className="icon-btn"
                  aria-label="Close"
                  onClick={() => setRightOpen(false)}
                >
                  <Icon name="close" />
                </button>
              </div>
            ) : null}
            <Approvals
              approvals={approvals}
              loading={approvalsLoading}
              loadError={approvalsError}
              embedded
              onReload={refreshApprovals}
              onSignedOut={handleSignedOut}
            />
            <Today
              brief={brief}
              attention={attention}
              pendingApprovals={pendingApprovals}
              connected={connected}
              embedded
              onOpenApprovals={() => approvalsRegionRef.current?.focus({ preventScroll: true })}
              onAttentionChanged={handleAttentionChanged}
              onSignedOut={handleSignedOut}
            />
          </aside>
        </div>
        {updateBar}
        {toast ? (
          <div className="toast glass" role="status">
            {toast}
          </div>
        ) : null}
      </div>
    );
  }

  const activeChannel =
    tab === "chat" && openChannelId !== null
      ? channels.find((c) => c.id === openChannelId) ?? null
      : null;

  if (activeChannel) {
    return (
      <div className="app-shell">
        <Conversation
          channel={activeChannel}
          channels={channels}
          messages={messages}
          loading={messagesLoading}
          loadError={messagesError}
          draft={drafts[activeChannel.id] ?? ""}
          streaming={streaming}
          onDraftChange={handleDraftChange}
          onBack={handleBackFromChannel}
          onOpenChannel={handleOpenChannel}
          onChannelUpdated={handleChannelUpdated}
          onChannelDeleted={handleChannelDeleted}
          onChannelRead={handleChannelRead}
          onSending={handleSending}
          onSendFailed={handleSendFailed}
          onMessageSent={handleMessageSent}
          onStopRequested={handleStopRequested}
          onSignedOut={handleSignedOut}
        />
        {updateBar}
        {toast ? (
          <div className="toast glass" role="status">
            {toast}
          </div>
        ) : null}
      </div>
    );
  }

  return (
    <div className="app-shell">
      <div className="layer">
        {effectiveTab === "today" ? (
          <Today
            brief={brief}
            attention={attention}
            pendingApprovals={pendingApprovals}
            connected={connected}
            onOpenApprovals={() => handleTabSelect("approvals")}
            onAttentionChanged={handleAttentionChanged}
            onSignedOut={handleSignedOut}
          />
        ) : effectiveTab === "work" ? (
          <Work onSignedOut={handleSignedOut} />
        ) : effectiveTab === "news" ? (
          <News
            filter={newsFilter}
            onFilterChange={setNewsFilter}
            newsVersion={newsVersion}
            onSignedOut={handleSignedOut}
            onToast={showToast}
          />
        ) : effectiveTab === "chat" ? (
          <Channels
            channels={channels}
            onOpenChannel={handleOpenChannel}
            onChannelCreated={handleChannelCreated}
            onSignedOut={handleSignedOut}
          />
        ) : effectiveTab === "approvals" ? (
          <Approvals
            approvals={approvals}
            loading={approvalsLoading}
            loadError={approvalsError}
            onReload={refreshApprovals}
            onSignedOut={handleSignedOut}
          />
        ) : (
          <More
            reminders={reminders}
            vapidPublicKey={screen.data.vapidPublicKey}
            notificationsEnabled={screen.data.notifications}
            connected={connected}
            onReminderCompleted={handleReminderCompleted}
            onNotificationsChanged={handleNotificationsChanged}
            onSignedOut={handleSignedOut}
          />
        )}
        <TabBar
          active={effectiveTab}
          onSelect={handleTabSelect}
          pendingApprovals={pendingApprovals}
          hasUnreadChat={hasUnreadChat}
          showNews={showNews}
        />
      </div>
      {updateBar}
      {toast ? (
        <div className="toast glass" role="status">
          {toast}
        </div>
      ) : null}
    </div>
  );
}
