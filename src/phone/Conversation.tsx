import {
  Fragment,
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
  type KeyboardEvent,
} from "react";
import {
  ActivitySteps,
  contextLine,
  ContextRing,
  noLookup,
  type ContextUse,
  latestContext,
  type ActivityStep,
  type LiveActivity,
} from "../lib/chatActivity";
import {
  Conflict,
  SignedOut,
  cancelChat,
  deleteChannel,
  markChannelRead,
  sendChat,
  updateChannel,
  type ChannelView,
  type MessageRow,
} from "./api";
import { ChatText } from "./ChatText";
import { MAIN_CHANNEL_ID, channelColorClass } from "./Channels";
import { dhakaDayKey, formatDhakaDayLabel } from "./events";
import { Icon, Sheet, StatusMark } from "./ui";

export const MAX_MESSAGE_CHARS = 8_000;

export interface ActiveStream {
  channelId: number;
  text: string;
  activity?: LiveActivity;
}

const NO_STEPS: ActivityStep[] = [];

export interface ConversationProps {
  channel: ChannelView;
  channels: ChannelView[];
  messages: MessageRow[];
  loading: boolean;
  loadError: string | null;
  draft: string;
  streaming: ActiveStream | null;
  wide?: boolean;
  showRightToggle?: boolean;
  rightOpen?: boolean;
  pendingApprovals?: number;
  onToggleRight?: () => void;
  onDraftChange: (channelId: number, value: string) => void;
  onBack: () => void;
  onOpenChannel: (channelId: number) => void;
  onChannelUpdated: (channel: ChannelView) => void;
  onChannelDeleted: (channelId: number) => void;
  onChannelRead: (channelId: number) => void;
  onSending?: (channelId: number, text: string) => void;
  onSendFailed?: () => void;
  onMessageSent: (channelId: number, text: string) => void;
  onStopRequested: () => void;
  onSignedOut: () => void;
}

type SheetKind = "menu" | "edit" | "delete" | null;

function busyMessage(err: Conflict, otherChannelName: string | null): string {
  if (err.text === "Busy.") {
    return otherChannelName
      ? `Busy. Astryn is answering in ${otherChannelName}.`
      : "Busy. Astryn is already answering another message.";
  }
  return err.text || "Busy.";
}

export const MessageList = memo(function MessageList({
  messages,
}: {
  messages: MessageRow[];
}) {
  let prevDay = "";
  return (
    <>
      {messages.map((msg) => {
        const day = dhakaDayKey(msg.createdAt);
        const showDay = Boolean(day && day !== prevDay);
        if (day) {
          prevDay = day;
        }
        const isUser = msg.role === "user";
        return (
          <Fragment key={msg.id}>
            {showDay ? <div className="daymark">{formatDhakaDayLabel(msg.createdAt)}</div> : null}
            {isUser ? (
              <div className="msg me">
                <span className="sr">You: </span>
                {msg.content}
              </div>
            ) : (
              <div className="msg it">
                <span className="sr">Astryn: </span>
                <ActivitySteps steps={msg.activity ?? NO_STEPS} live={false} />
                <ChatText content={msg.content} />
                {noLookup(msg) ? <span className="no-lookup">No lookup made</span> : null}
              </div>
            )}
          </Fragment>
        );
      })}
    </>
  );
});

export const StreamingMessage = memo(function StreamingMessage({
  text,
  steps,
}: {
  text: string;
  steps: ActivityStep[];
}) {
  return (
    <div className="msg it">
      <span className="sr">Astryn: </span>
      <ActivitySteps steps={steps} live />
      <ChatText content={text} />
      <span className="cursor" aria-hidden="true" />
    </div>
  );
});

export interface ComposerProps {
  channelId: number;
  channelName: string;
  draft: string;
  streamingHere: boolean;
  otherStreamActive: boolean;
  otherStreamChannel: ChannelView | null;
  sending: boolean;
  firstLoad: boolean;
  sendError: string | null;
  context: ContextUse | null;
  wide?: boolean;
  onDraftChange: (channelId: number, value: string) => void;
  onClearSendError: () => void;
  onSend: (event: FormEvent<HTMLFormElement>) => void;
  onEnterSend?: () => void;
  onStop: () => void;
  onOpenChannel: (channelId: number) => void;
}

export const Composer = memo(function Composer({
  channelId,
  channelName,
  draft,
  streamingHere,
  otherStreamActive,
  otherStreamChannel,
  sending,
  firstLoad,
  sendError,
  context,
  wide = false,
  onDraftChange,
  onClearSendError,
  onSend,
  onEnterSend,
  onStop,
  onOpenChannel,
}: ComposerProps) {
  const hasText = draft.trim().length > 0;
  const overLimit = draft.length > MAX_MESSAGE_CHARS;
  const showCount = draft.length >= 7_000;
  const composerRef = useRef<HTMLTextAreaElement>(null);

  // The box is as tall as its text, up to the CSS limit. Guessing lines from the
  // letter count let the text scroll inside the box and jump while typing.
  useLayoutEffect(() => {
    const el = composerRef.current;
    if (el) {
      el.style.height = "auto";
      if (el.scrollHeight > 0) {
        el.style.height = `${el.scrollHeight}px`;
      }
    }
  }, [channelId, draft]);


  const handleKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (!wide || event.key !== "Enter" || event.shiftKey) {
      return;
    }
    if (event.nativeEvent.isComposing || event.keyCode === 229) {
      return;
    }
    event.preventDefault();
    onEnterSend?.();
  };

  return (
    <div className="botbar">
      {sendError ? (
        <div className="bar-note glass err-note" role="alert">
          <span className="bar-note-text">
            <StatusMark kind="urgent" />
            <span>{sendError}</span>
          </span>
        </div>
      ) : otherStreamActive ? (
        <div className="bar-note glass" role="status">
          <span className="bar-note-text">
            <StatusMark kind="wait" />
            <span>
              {otherStreamChannel
                ? `Astryn is answering in ${otherStreamChannel.name}. Wait for it to finish.`
                : "Astryn is answering in another channel. Wait for it to finish."}
            </span>
          </span>
          {otherStreamChannel ? (
            <button
              type="button"
              className="bar-note-action"
              onClick={() => onOpenChannel(otherStreamChannel.id)}
            >
              Open
            </button>
          ) : null}
        </div>
      ) : null}

      {showCount ? (
        <p className={overLimit ? "composer-count over" : "composer-count"}>
          {draft.length.toLocaleString()} / 8,000
        </p>
      ) : null}

      <form className="bar glass" onSubmit={onSend} noValidate>
        <label className="sr" htmlFor="composer">
          Message in {channelName}
        </label>
        <textarea
          id="composer"
          className="composer"
          ref={composerRef}
          rows={1}
          maxLength={MAX_MESSAGE_CHARS}
          placeholder="Message"
          enterKeyHint={wide ? "send" : "enter"}
          value={draft}
          onKeyDown={handleKeyDown}
          onChange={(event) => {
            onDraftChange(channelId, event.target.value);
            if (sendError) {
              onClearSendError();
            }
          }}
        />
        {streamingHere ? (
          <button
            type="button"
            className="send on"
            aria-label="Stop the answer"
            onClick={onStop}
          >
            <Icon name="stop" />
          </button>
        ) : (
          <button
            type="submit"
            className={hasText ? "send on" : "send"}
            aria-label="Send"
            disabled={!hasText || sending || firstLoad}
          >
            <Icon name="send" />
          </button>
        )}
      </form>
      {context ? (
        <p className="context-line">
          <ContextRing context={context} />
          {contextLine(context)}
        </p>
      ) : null}
    </div>
  );
});

export function Conversation({
  channel,
  channels,
  messages,
  loading,
  loadError,
  draft,
  streaming,
  wide = false,
  showRightToggle = false,
  rightOpen = false,
  pendingApprovals = 0,
  onToggleRight,
  onDraftChange,
  onBack,
  onOpenChannel,
  onChannelUpdated,
  onChannelDeleted,
  onChannelRead,
  onSending,
  onSendFailed,
  onMessageSent,
  onStopRequested,
  onSignedOut,
}: ConversationProps) {
  const isMain = channel.id === MAIN_CHANNEL_ID;
  const streamingHere = streaming !== null && streaming.channelId === channel.id;
  const streamingText = streamingHere ? streaming.text : "";
  const streamingSteps = (streamingHere ? streaming.activity?.steps : null) ?? NO_STEPS;
  const context =
    (streamingHere ? streaming.activity?.context : null) ?? latestContext(messages);
  const contextText = contextLine(context);
  const otherStreamChannelId =
    streaming !== null && streaming.channelId !== channel.id ? streaming.channelId : null;
  const otherStreamChannel = useMemo(
    () =>
      otherStreamChannelId !== null
        ? channels.find((c) => c.id === otherStreamChannelId) ?? null
        : null,
    [channels, otherStreamChannelId],
  );
  const otherStreamActive = otherStreamChannelId !== null;
  const otherStreamChannelName = otherStreamChannel?.name ?? null;

  const [sheet, setSheet] = useState<SheetKind>(null);
  const [editName, setEditName] = useState(channel.name);
  const [editPurpose, setEditPurpose] = useState(channel.purpose);
  const [sheetError, setSheetError] = useState<string | null>(null);
  const [sheetBusy, setSheetBusy] = useState(false);

  const [sending, setSending] = useState(false);
  const firstLoad = loading && messages.length === 0;
  const [sendError, setSendError] = useState<string | null>(null);

  const scrollRef = useRef<HTMLDivElement>(null);
  const threadRef = useRef<HTMLDivElement>(null);
  const editNameRef = useRef<HTMLInputElement>(null);
  const editPurposeRef = useRef<HTMLTextAreaElement>(null);
  const cancelDeleteRef = useRef<HTMLButtonElement>(null);
  const nearBottomRef = useRef(true);
  const onChannelReadRef = useRef(onChannelRead);
  onChannelReadRef.current = onChannelRead;
  const onSignedOutRef = useRef(onSignedOut);
  onSignedOutRef.current = onSignedOut;

  // Reset per-channel transient errors when switching channels.
  useEffect(() => {
    setSendError(null);
    setSheet(null);
    setSheetError(null);
    nearBottomRef.current = true;
  }, [channel.id]);

  // Mark channel read whenever it is open and visible.
  useEffect(() => {
    const channelId = channel.id;
    let active = true;

    const markIfVisible = () => {
      if (document.visibilityState !== "visible") {
        return;
      }
      void markChannelRead(channelId)
        .then(() => {
          if (active) {
            onChannelReadRef.current(channelId);
          }
        })
        .catch((err) => {
          if (active && err instanceof SignedOut) {
            onSignedOutRef.current();
          }
        });
    };

    markIfVisible();
    document.addEventListener("visibilitychange", markIfVisible);
    return () => {
      active = false;
      document.removeEventListener("visibilitychange", markIfVisible);
    };
  }, [channel.id]);

  // Auto-scroll to the bottom on open, new messages, or streaming updates near bottom.
  useEffect(() => {
    const el = scrollRef.current;
    if (!el) {
      return;
    }
    if (nearBottomRef.current) {
      el.scrollTop = el.scrollHeight;
    }
  }, [channel.id, messages.length, streamingText, streamingSteps]);

  // Keep pinned to the bottom when the text reflows, for example after resizing the window.
  useEffect(() => {
    const scrollEl = scrollRef.current;
    const threadEl = threadRef.current;
    if (!scrollEl || !threadEl || typeof ResizeObserver === "undefined") {
      return;
    }
    const observer = new ResizeObserver(() => {
      if (nearBottomRef.current) {
        scrollEl.scrollTop = scrollEl.scrollHeight;
      }
    });
    observer.observe(threadEl);
    return () => {
      observer.disconnect();
    };
  }, [channel.id]);

  const handleScroll = () => {
    const el = scrollRef.current;
    if (!el) {
      return;
    }
    nearBottomRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 90;
  };

  const openEdit = () => {
    setEditName(channel.name);
    setEditPurpose(channel.purpose);
    setSheetError(null);
    setSheet("edit");
  };

  const openDelete = () => {
    setSheetError(null);
    setSheet("delete");
  };

  const closeSheet = () => {
    if (sheetBusy) {
      return;
    }
    setSheet(null);
    setSheetError(null);
  };

  const submitSaveEdit = async () => {
    const nextName = isMain ? channel.name : editName.trim();
    if (!nextName || sheetBusy) {
      return;
    }
    setSheetBusy(true);
    setSheetError(null);
    try {
      const updated = await updateChannel(channel.id, {
        name: nextName,
        purpose: editPurpose.trim(),
      });
      onChannelUpdated(updated);
      setSheet(null);
    } catch (err) {
      if (err instanceof SignedOut) {
        setSheet(null);
        onSignedOut();
        return;
      }
      setSheetError(
        err instanceof Error && err.message ? err.message : "Could not save changes.",
      );
    } finally {
      setSheetBusy(false);
    }
  };

  const handleSaveEdit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    void submitSaveEdit();
  };

  const handleConfirmDelete = async () => {
    if (isMain || sheetBusy) {
      return;
    }
    setSheetBusy(true);
    setSheetError(null);
    try {
      await deleteChannel(channel.id);
      setSheet(null);
      onChannelDeleted(channel.id);
    } catch (err) {
      if (err instanceof SignedOut) {
        setSheet(null);
        onSignedOut();
        return;
      }
      setSheetError(
        err instanceof Error && err.message ? err.message : "Could not delete this channel.",
      );
    } finally {
      setSheetBusy(false);
    }
  };

  const handleClearSendError = useCallback(() => {
    setSendError(null);
  }, []);

  const submitMessage = useCallback(async () => {
    if (streamingHere || sending || firstLoad) {
      return;
    }
    const trimmed = draft.trim();
    if (!trimmed) {
      return;
    }
    if (draft.length > MAX_MESSAGE_CHARS) {
      setSendError("Message must be 1 to 8,000 characters.");
      return;
    }

    setSending(true);
    setSendError(null);
    nearBottomRef.current = true;
    try {
      onSending?.(channel.id, trimmed);
      await sendChat(trimmed, channel.id);
      onMessageSent(channel.id, trimmed);
    } catch (err) {
      onSendFailed?.();
      if (err instanceof SignedOut) {
        onSignedOut();
        return;
      }
      if (err instanceof Conflict) {
        setSendError(busyMessage(err, otherStreamChannelName));
        return;
      }
      setSendError(
        err instanceof Error && err.message ? err.message : "Could not send your message.",
      );
    } finally {
      setSending(false);
    }
  }, [
    channel.id,
    draft,
    firstLoad,
    onMessageSent,
    onSendFailed,
    onSending,
    onSignedOut,
    otherStreamChannelName,
    sending,
    streamingHere,
  ]);

  const handleSend = useCallback(
    (event: FormEvent<HTMLFormElement>) => {
      event.preventDefault();
      void submitMessage();
    },
    [submitMessage],
  );

  const handleEnterSend = useCallback(() => {
    void submitMessage();
  }, [submitMessage]);

  const handleStop = useCallback(async () => {
    try {
      await cancelChat();
      onStopRequested();
    } catch (err) {
      if (err instanceof SignedOut) {
        onSignedOut();
        return;
      }
      setSendError(
        err instanceof Error && err.message ? err.message : "Could not stop the answer.",
      );
    }
  }, [onSignedOut, onStopRequested]);

  const showCount = draft.length >= 7_000;
  const hasNote = Boolean(sendError || otherStreamActive || showCount);

  const layerClass = [
    "layer",
    "in-channel",
    hasNote ? "has-note" : "",
    contextText ? "has-context" : "",
    wide ? "wide-conv" : "",
  ]
    .filter(Boolean)
    .join(" ");

  return (
    <div className={layerClass}>
      <header className="topbar chan-head">
        {!wide ? (
          <button type="button" className="icon-btn" aria-label="Back to channels" onClick={onBack}>
            <Icon name="back" />
          </button>
        ) : null}
        <div className={`title ${channelColorClass(channel.id)}`}>
          <h2>
            <i aria-hidden="true" />
            <span>{channel.name}</span>
          </h2>
          <p>{channel.purpose || "No purpose set"}</p>
        </div>
        {wide && showRightToggle ? (
          <button
            type="button"
            className="wide-today-btn"
            aria-expanded={rightOpen}
            onClick={onToggleRight}
          >
            <span>Today</span>
            {pendingApprovals > 0 ? (
              <span className="wide-today-count">
                {pendingApprovals}
                <span className="sr"> waiting</span>
              </span>
            ) : null}
          </button>
        ) : null}
        <button
          type="button"
          className="icon-btn"
          aria-label="Channel options"
          onClick={() => {
            setSheetError(null);
            setSheet("menu");
          }}
        >
          <Icon name="more" />
        </button>
      </header>

      <div
        ref={scrollRef}
        className="scroll"
        tabIndex={0}
        role="log"
        aria-label={`Conversation in ${channel.name}`}
        onScroll={handleScroll}
      >
        <div
          ref={threadRef}
          className="thread"
          onClickCapture={(event) => {
            // Opening a step of an old answer must not jump to the bottom.
            if (!streamingHere && (event.target as Element).closest(".activity")) {
              nearBottomRef.current = false;
            }
          }}
        >
          {loading && messages.length === 0 && !streamingHere ? (
            <p className="hello" role="status">
              Loading conversation…
            </p>
          ) : null}

          {loadError && messages.length === 0 ? (
            <p className="hello" role="alert">
              {loadError}
            </p>
          ) : null}

          {!loading && !loadError && messages.length === 0 && !streamingHere ? (
            <p className="hello">
              <b>{channel.name}</b>
              {channel.purpose ? `Astryn will keep to this: ${channel.purpose}` : "Say what you need."}
            </p>
          ) : null}

          <MessageList messages={messages} />

          {streamingHere ? <StreamingMessage text={streamingText} steps={streamingSteps} /> : null}
        </div>
      </div>

      <Composer
        channelId={channel.id}
        channelName={channel.name}
        draft={draft}
        streamingHere={streamingHere}
        otherStreamActive={otherStreamActive}
        otherStreamChannel={otherStreamChannel}
        sending={sending}
        firstLoad={firstLoad}
        sendError={sendError}
        context={context}
        wide={wide}
        onDraftChange={onDraftChange}
        onClearSendError={handleClearSendError}
        onSend={handleSend}
        onEnterSend={handleEnterSend}
        onStop={handleStop}
        onOpenChannel={onOpenChannel}
      />

      <Sheet
        open={sheet === "menu"}
        onClose={closeSheet}
        title={channel.name}
        bodyClassName="sheet-body-menu"
      >
        <div className="menu">
          <ul>
            <li>
              <button type="button" onClick={openEdit}>
                <Icon name="edit" />
                Edit
              </button>
            </li>
            {!isMain ? (
              <li>
                <button type="button" className="del" onClick={openDelete}>
                  <Icon name="trash" />
                  Delete channel
                </button>
              </li>
            ) : null}
          </ul>
        </div>
      </Sheet>

      <Sheet
        open={sheet === "edit"}
        onClose={closeSheet}
        title={isMain ? "Purpose of Main" : "Edit channel"}
        initialFocusRef={isMain ? editPurposeRef : editNameRef}
        footer={
          <>
            <button
              type="button"
              className="btn primary block"
              disabled={(!isMain && !editName.trim()) || sheetBusy}
              onClick={() => void submitSaveEdit()}
            >
              {sheetBusy ? "Saving…" : "Save"}
            </button>
            <button
              type="button"
              className="btn outline block"
              disabled={sheetBusy}
              onClick={closeSheet}
            >
              Cancel
            </button>
          </>
        }
      >
        <form id="edit-channel-form" onSubmit={handleSaveEdit} noValidate>
          <div className="solid">
            <label className="form-label" htmlFor="edit-channel-name">
              Name
            </label>
            {isMain ? (
              <p id="edit-channel-name" className="field-static">
                {channel.name}
              </p>
            ) : (
              <input
                ref={editNameRef}
                id="edit-channel-name"
                className="field"
                type="text"
                maxLength={40}
                autoComplete="off"
                value={editName}
                onChange={(event) => {
                  setEditName(event.target.value);
                  if (sheetError) {
                    setSheetError(null);
                  }
                }}
              />
            )}

            <label className="form-label form-gap" htmlFor="edit-channel-purpose">
              What is it for? <span>Optional</span>
            </label>
            <textarea
              ref={editPurposeRef}
              id="edit-channel-purpose"
              className="field"
              maxLength={1000}
              placeholder="For example, trip plans and bookings"
              value={editPurpose}
              onChange={(event) => {
                setEditPurpose(event.target.value);
                if (sheetError) {
                  setSheetError(null);
                }
              }}
            />
            <p className="form-help">Astryn reads this to steer its answers in this channel.</p>

            {sheetError ? (
              <p className="err" role="alert">
                <StatusMark kind="urgent" />
                <span>{sheetError}</span>
              </p>
            ) : null}
          </div>
        </form>
      </Sheet>

      {!isMain ? (
        <Sheet
          open={sheet === "delete"}
          onClose={closeSheet}
          title={`Delete “${channel.name}”?`}
          initialFocusRef={cancelDeleteRef}
          footer={
            <>
              <button
                type="button"
                className="btn danger block"
                disabled={sheetBusy}
                onClick={() => void handleConfirmDelete()}
              >
                <Icon name="trash" />
                {sheetBusy ? "Deleting…" : `Delete ${channel.name}`}
              </button>
              <button
                ref={cancelDeleteRef}
                type="button"
                className="btn outline block"
                disabled={sheetBusy}
                onClick={closeSheet}
              >
                Cancel
              </button>
            </>
          }
        >
          <div className="solid">
            <p>
              The “{channel.name}” conversation is removed. Approvals, reminders and what Astryn
              remembers stay.
            </p>
            {sheetError ? (
              <p className="err" role="alert">
                <StatusMark kind="urgent" />
                <span>{sheetError}</span>
              </p>
            ) : null}
          </div>
        </Sheet>
      ) : null}
    </div>
  );
}
