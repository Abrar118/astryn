import { useRef, useState, type FormEvent } from "react";
import { SignedOut, createChannel, type ChannelView } from "./api";
import { formatDhakaListTime } from "./events";
import { Icon, Sheet, StatusMark } from "./ui";

export const MAIN_CHANNEL_ID = 1;

export function channelColorClass(id: number): string {
  return id === MAIN_CHANNEL_ID ? "chan-c-main" : `chan-c-${Math.abs(id) % 5}`;
}

export interface ChannelsProps {
  channels: ChannelView[];
  onOpenChannel: (channelId: number) => void;
  onChannelCreated: (channel: ChannelView) => void;
  onSignedOut: () => void;
}

function orderChannels(channels: ChannelView[]): ChannelView[] {
  const main = channels.filter((c) => c.id === MAIN_CHANNEL_ID);
  const others = channels.filter((c) => c.id !== MAIN_CHANNEL_ID);
  return [...main, ...others];
}

export function Channels({
  channels,
  onOpenChannel,
  onChannelCreated,
  onSignedOut,
}: ChannelsProps) {
  const [newOpen, setNewOpen] = useState(false);
  const [name, setName] = useState("");
  const [purpose, setPurpose] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const nameRef = useRef<HTMLInputElement>(null);

  const ordered = orderChannels(channels);

  const openNew = () => {
    setName("");
    setPurpose("");
    setError(null);
    setNewOpen(true);
  };

  const closeNew = () => {
    if (busy) {
      return;
    }
    setNewOpen(false);
    setError(null);
  };

  const submitCreate = async () => {
    const trimmedName = name.trim();
    if (!trimmedName || busy) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const created = await createChannel({ name: trimmedName, purpose: purpose.trim() });
      setNewOpen(false);
      setName("");
      setPurpose("");
      onChannelCreated(created);
    } catch (err) {
      if (err instanceof SignedOut) {
        setNewOpen(false);
        onSignedOut();
        return;
      }
      setError(
        err instanceof Error && err.message ? err.message : "Could not create this channel.",
      );
    } finally {
      setBusy(false);
    }
  };

  const handleCreate = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    void submitCreate();
  };

  return (
    <>
      <header className="topbar head">
        <h2>Chat</h2>
        <button type="button" className="new-btn" onClick={openNew}>
          <Icon name="plus" />
          New channel
        </button>
      </header>
      <main className="scroll" tabIndex={0} aria-label="Channels">
        <div className="face">
          <ul className="chans">
            {ordered.map((channel) => {
              const isMain = channel.id === MAIN_CHANNEL_ID;
              const lastLine = !channel.lastMessage
                ? "No messages yet"
                : `${channel.lastRole === "user" ? "You: " : ""}${channel.lastMessage}`;
              const timeLabel = channel.lastAt ? formatDhakaListTime(channel.lastAt) : "";

              return (
                <li key={channel.id}>
                  <button
                    type="button"
                    className={channel.unread ? "chan unread" : "chan"}
                    onClick={() => onOpenChannel(channel.id)}
                  >
                    <span
                      className={
                        isMain
                          ? `tile main ${channelColorClass(channel.id)}`
                          : `tile ${channelColorClass(channel.id)}`
                      }
                    >
                      {isMain ? <Icon name="main" /> : <i aria-hidden="true" />}
                    </span>
                    <span className="body">
                      <span className="top">
                        <span className="name">{channel.name}</span>
                        {timeLabel ? (
                          <time dateTime={channel.lastAt ?? undefined}>{timeLabel}</time>
                        ) : null}
                      </span>
                      <span className="bottom">
                        <span className="last">{lastLine}</span>
                        {channel.unread ? (
                          <>
                            <span className="new" aria-hidden="true" />
                            <span className="sr">unread</span>
                          </>
                        ) : null}
                      </span>
                    </span>
                  </button>
                </li>
              );
            })}
          </ul>
          <p className="list-note">
            Channels keep topics apart. Memory, approvals and tools are the same in all of them.
          </p>
        </div>
      </main>

      <Sheet
        open={newOpen}
        onClose={closeNew}
        title="New channel"
        initialFocusRef={nameRef}
        footer={
          <button
            type="button"
            className="btn primary block"
            disabled={!name.trim() || busy}
            onClick={() => void submitCreate()}
          >
            {busy ? "Creating…" : "Create channel"}
          </button>
        }
      >
        <form id="new-channel-form" onSubmit={handleCreate} noValidate>
          <div className="solid">
            <label className="form-label" htmlFor="new-channel-name">
              Name
            </label>
            <input
              ref={nameRef}
              id="new-channel-name"
              className="field"
              type="text"
              maxLength={40}
              autoComplete="off"
              placeholder="For example, Travel"
              value={name}
              onChange={(event) => {
                setName(event.target.value);
                if (error) {
                  setError(null);
                }
              }}
            />

            <label className="form-label form-gap" htmlFor="new-channel-purpose">
              What is it for? <span>Optional</span>
            </label>
            <textarea
              id="new-channel-purpose"
              className="field"
              maxLength={1000}
              placeholder="For example, trip plans and bookings"
              value={purpose}
              onChange={(event) => {
                setPurpose(event.target.value);
                if (error) {
                  setError(null);
                }
              }}
            />
            <p className="form-help">Astryn reads this to steer its answers in this channel.</p>

            {error ? (
              <p className="err" role="alert">
                <StatusMark kind="urgent" />
                <span>{error}</span>
              </p>
            ) : null}
          </div>
        </form>
      </Sheet>
    </>
  );
}
