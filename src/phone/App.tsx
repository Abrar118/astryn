import { useCallback, useEffect, useRef, useState } from "react";
import { Approvals } from "./Approvals";
import { Channels } from "./Channels";
import { Conversation, type ActiveStream } from "./Conversation";
import { More } from "./More";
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
import { useKeyboardInset } from "./keyboard";
import { StatusMark, TabBar, type TabId } from "./ui";

const VALID_TABS: readonly TabId[] = ["today", "chat", "approvals", "more"];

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
  const [screen, setScreen] = useState<ScreenState>({ kind: "loading" });
  const [tab, setTab] = useState<TabId>(() => parseInitialTab());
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

  const tabRef = useRef<TabId>(tab);
  tabRef.current = tab;
  const openChannelIdRef = useRef<number | null>(openChannelId);
  openChannelIdRef.current = openChannelId;
  const chatReqSeqRef = useRef(0);
  const messagesRef = useRef<MessageRow[]>(messages);
  messagesRef.current = messages;
  /** The question being answered. The PC saves it only together with its answer. */
  const sentRef = useRef<SentQuestion | null>(null);
  const toastTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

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
  }, []);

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
      setMessagesLoading(true);
      setMessagesError(null);
      try {
        const rows = await getChat(channelId);
        if (chatReqSeqRef.current !== seq || openChannelIdRef.current !== channelId) {
          return;
        }
        setMessages(rows);
        if (
          markReadIfVisible &&
          tabRef.current === "chat" &&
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
    [refreshOpenChat, restoreSent, showToast],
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
      setStreaming((prev) =>
        prev && prev.channelId === openChannelIdRef.current ? null : prev,
      );
      void refreshOpenChat(openChannelIdRef.current, true);
    }
    if (tabRef.current === "today") {
      void refreshBriefAndAttention();
    } else if (tabRef.current === "more") {
      void refreshReminders();
    }
  }, [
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

  useEffect(() => {
    if (!isReady) {
      return;
    }
    return connectPhoneEvents({
      onConnectionChange: (isOnline) => {
        setConnected(isOnline);
      },
      onChatText: (channelId, delta) => {
        setStreaming((prev) =>
          prev && prev.channelId === channelId
            ? { channelId, text: prev.text + delta }
            : { channelId, text: delta },
        );
      },
      onChatDone: (channelId) => {
        const sent = sentRef.current;
        if (sent?.accepted) {
          // Only one answer runs at a time, so ours is over too, even if this was another phone's.
          void settleSent(false);
        } else if (sent?.channelId === channelId) {
          sent.early = "done";
        }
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
      onResync: () => {
        reloadAll();
      },
      onReopen: () => {
        reloadAll();
      },
    });
  }, [
    isReady,
    refreshApprovals,
    refreshBriefAndAttention,
    refreshChannels,
    refreshOpenChat,
    refreshState,
    reloadAll,
    restoreSent,
    settleSent,
    showToast,
  ]);

  const handleOpenChannel = useCallback(
    (channelId: number) => {
      setTab("chat");
      setOpenChannelId(channelId);
      setMessages([]);
      setMessagesError(null);
      void refreshOpenChat(channelId, false);
    },
    [refreshOpenChat],
  );

  const handleTabSelect = useCallback(
    (nextTab: TabId) => {
      setTab(nextTab);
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
      setMessages((prev) => [
        ...prev,
        { id: -Date.now(), role: "user", content: text, createdAt: nowIso },
      ]);
    }
    setStreaming((prev) => (prev && prev.channelId === channelId ? prev : { channelId, text: "" }));
    if (sent.early === "reload") {
      void refreshState().then((data) => (data ? settleSent(data.chatBusy === true) : undefined));
    }
  }, [refreshState, settleSent]);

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

  const handleChannelDeleted = useCallback((channelId: number) => {
    if (sentRef.current?.channelId === channelId) {
      sentRef.current = null;
    }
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
    setOpenChannelId(null);
    setMessages([]);
  }, []);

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

  if (screen.kind === "loading") {
    return (
      <div className="app-shell">
        <main className="state">
          <p className="lead" role="status">
            Connecting…
          </p>
        </main>
      </div>
    );
  }

  if (screen.kind === "pair") {
    return (
      <div className="app-shell">
        <Pair onPaired={() => void loadState()} />
      </div>
    );
  }

  if (screen.kind === "unreachable") {
    return (
      <div className="app-shell">
        <main className="state">
          <StatusMark kind="off" />
          <h2>Your PC is off, asleep or not on Tailscale</h2>
          <p className="lead">
            Astryn lives on your PC, so there is nothing to show until this phone can reach it.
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
      </div>
    );
  }

  const pendingApprovals = approvalsLoaded
    ? approvals.filter((a) => a.status === "pending").length
    : screen.data.pendingApprovals;
  const hasUnreadChat = channels.some((c) => c.unread);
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
          onBack={() => {
            setOpenChannelId(null);
            void refreshChannels();
          }}
          onOpenChannel={handleOpenChannel}
          onChannelUpdated={handleChannelUpdated}
          onChannelDeleted={handleChannelDeleted}
          onChannelRead={handleChannelRead}
          onSending={handleSending}
          onSendFailed={handleSendFailed}
          onMessageSent={handleMessageSent}
          onStopRequested={() => setStreaming(null)}
          onSignedOut={handleSignedOut}
        />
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
        {tab === "today" ? (
          <Today
            brief={brief}
            attention={attention}
            pendingApprovals={pendingApprovals}
            connected={connected}
            onOpenApprovals={() => handleTabSelect("approvals")}
            onAttentionChanged={handleAttentionChanged}
            onSignedOut={handleSignedOut}
          />
        ) : tab === "chat" ? (
          <Channels
            channels={channels}
            onOpenChannel={handleOpenChannel}
            onChannelCreated={handleChannelCreated}
            onSignedOut={handleSignedOut}
          />
        ) : tab === "approvals" ? (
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
          active={tab}
          onSelect={handleTabSelect}
          pendingApprovals={pendingApprovals}
          hasUnreadChat={hasUnreadChat}
        />
      </div>
      {toast ? (
        <div className="toast glass" role="status">
          {toast}
        </div>
      ) : null}
    </div>
  );
}
