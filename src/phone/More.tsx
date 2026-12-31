import { useRef, useState } from "react";
import { isStandalone } from "./Pair";
import {
  SignedOut,
  clearPush,
  completeReminder,
  logoutPhone,
  savePush,
  type ReminderRow,
} from "./api";
import { formatDhakaDateTime } from "./events";
import { Icon, Sheet, StatusMark } from "./ui";

export interface MoreProps {
  reminders: ReminderRow[];
  vapidPublicKey: string | null;
  notificationsEnabled: boolean;
  connected: boolean;
  onReminderCompleted: (id: number) => void;
  onNotificationsChanged: (enabled: boolean) => void;
  onSignedOut: () => void;
}

type NotificationState = "home-screen" | "unsupported" | "blocked" | "on" | "off";

function readPermission(): NotificationPermission | null {
  if (typeof Notification === "undefined") {
    return null;
  }
  return Notification.permission;
}

function urlBase64ToUint8Array(base64Url: string): Uint8Array<ArrayBuffer> {
  const padding = "=".repeat((4 - (base64Url.length % 4)) % 4);
  const base64 = (base64Url + padding).replace(/-/g, "+").replace(/_/g, "/");
  const raw = atob(base64);
  const buffer = new ArrayBuffer(raw.length);
  const bytes = new Uint8Array(buffer);
  for (let i = 0; i < raw.length; i += 1) {
    bytes[i] = raw.charCodeAt(i);
  }
  return bytes;
}

function notificationStatusCopy(state: NotificationState, hasKey: boolean): string {
  switch (state) {
    case "home-screen":
      return "Add to Home Screen first";
    case "blocked":
      return "Blocked. Allow notifications for Astryn in Settings.";
    case "on":
      return "On. Reminders and requests for your OK.";
    case "unsupported":
      return hasKey
        ? "Off. Notifications aren't available in this browser."
        : "Off. Notifications aren't set up on your PC.";
    case "off":
      return "Off. You'll only see things when you open the app.";
  }
}

export function More({
  reminders,
  vapidPublicKey,
  notificationsEnabled,
  connected,
  onReminderCompleted,
  onNotificationsChanged,
  onSignedOut,
}: MoreProps) {
  const [busyReminders, setBusyReminders] = useState<Set<number>>(() => new Set());
  const [reminderError, setReminderError] = useState<string | null>(null);

  const [permission, setPermission] = useState<NotificationPermission | null>(() =>
    readPermission(),
  );
  const [notifBusy, setNotifBusy] = useState(false);
  const [notifError, setNotifError] = useState<string | null>(null);

  const [signOutOpen, setSignOutOpen] = useState(false);
  const [signingOut, setSigningOut] = useState(false);
  const [signOutError, setSignOutError] = useState<string | null>(null);
  const cancelSignOutRef = useRef<HTMLButtonElement>(null);

  const standalone = isStandalone();
  const hasPushSupport =
    typeof Notification !== "undefined" &&
    "serviceWorker" in navigator &&
    Boolean(vapidPublicKey);

  const notifState: NotificationState = !standalone
    ? "home-screen"
    : !hasPushSupport
      ? "unsupported"
      : permission === "denied"
        ? "blocked"
        : notificationsEnabled && permission === "granted"
          ? "on"
          : "off";

  const canToggleNotif =
    !notifBusy && (notifState === "on" || notifState === "off");

  const handleReminderToggle = async (reminder: ReminderRow) => {
    if (reminder.doneAt || busyReminders.has(reminder.id)) {
      return;
    }
    setReminderError(null);
    setBusyReminders((prev) => {
      const next = new Set(prev);
      next.add(reminder.id);
      return next;
    });
    try {
      await completeReminder(reminder.id);
      onReminderCompleted(reminder.id);
    } catch (err) {
      if (err instanceof SignedOut) {
        onSignedOut();
        return;
      }
      setReminderError(
        err instanceof Error && err.message ? err.message : "Could not update that reminder.",
      );
    } finally {
      setBusyReminders((prev) => {
        const next = new Set(prev);
        next.delete(reminder.id);
        return next;
      });
    }
  };

  const handleNotifToggle = async (enable: boolean) => {
    if (notifBusy) {
      return;
    }
    setNotifError(null);
    setNotifBusy(true);
    try {
      if (!enable) {
        await clearPush();
        onNotificationsChanged(false);
        try {
          if ("serviceWorker" in navigator) {
            const reg = await navigator.serviceWorker.ready;
            const sub = await reg.pushManager?.getSubscription();
            await sub?.unsubscribe();
          }
        } catch {
          // Best effort local unsubscribe.
        }
        return;
      }

      if (!standalone) {
        return;
      }
      if (!hasPushSupport || !vapidPublicKey) {
        return;
      }

      const nextPermission = await Notification.requestPermission();
      setPermission(nextPermission);
      if (nextPermission !== "granted") {
        return;
      }

      const reg = await navigator.serviceWorker.ready;
      const subscription = await reg.pushManager.subscribe({
        userVisibleOnly: true,
        applicationServerKey: urlBase64ToUint8Array(vapidPublicKey),
      });
      await savePush(subscription.endpoint);
      onNotificationsChanged(true);
    } catch (err) {
      if (err instanceof SignedOut) {
        onSignedOut();
        return;
      }
      setNotifError(
        err instanceof Error && err.message ? err.message : "Could not update notifications.",
      );
    } finally {
      setNotifBusy(false);
    }
  };

  const handleSignOut = async () => {
    if (signingOut) {
      return;
    }
    setSigningOut(true);
    setSignOutError(null);
    try {
      await logoutPhone();
      setSignOutOpen(false);
      onSignedOut();
    } catch (err) {
      if (err instanceof SignedOut) {
        setSignOutOpen(false);
        onSignedOut();
        return;
      }
      setSignOutError(
        err instanceof Error && err.message ? err.message : "Could not sign out right now.",
      );
    } finally {
      setSigningOut(false);
    }
  };

  return (
    <>
      <header className="topbar head">
        <h2>More</h2>
      </header>
      <main className="scroll" tabIndex={0} aria-label="More">
        <div className="face">
          <div>
            <div className="set-group">
              <h3>Reminders</h3>
              {reminderError ? (
                <p className="err more-err" role="alert">
                  <StatusMark kind="urgent" />
                  <span>{reminderError}</span>
                </p>
              ) : null}
              {reminders.length === 0 ? (
                <p className="placeholder-note">No reminders.</p>
              ) : (
                <ul className="panel">
                  {reminders.map((reminder) => {
                    const done = Boolean(reminder.doneAt);
                    const busy = busyReminders.has(reminder.id);
                    const when = formatDhakaDateTime(reminder.dueAt);
                    return (
                      <li key={reminder.id}>
                        <label className="set-row">
                          <input
                            type="checkbox"
                            className="check"
                            checked={done}
                            disabled={done || busy}
                            onChange={() => void handleReminderToggle(reminder)}
                          />
                          <span className={done ? "body done-text" : "body"}>
                            {reminder.text}
                            {when ? <span className="mono">{when}</span> : null}
                          </span>
                        </label>
                      </li>
                    );
                  })}
                </ul>
              )}
            </div>

            <div className="set-group">
              <h3>Notifications</h3>
              <ul className="panel">
                <li>
                  <label className="set-row">
                    <span className="body">
                      Notifications on this iPhone
                      <span>{notificationStatusCopy(notifState, Boolean(vapidPublicKey))}</span>
                    </span>
                    <input
                      type="checkbox"
                      role="switch"
                      className="switch"
                      aria-label="Notifications on this iPhone"
                      checked={notifState === "on"}
                      disabled={!canToggleNotif}
                      onChange={(event) => void handleNotifToggle(event.target.checked)}
                    />
                  </label>
                </li>
              </ul>
              {notifError ? (
                <p className="err more-err" role="alert">
                  <StatusMark kind="urgent" />
                  <span>{notifError}</span>
                </p>
              ) : null}
            </div>

            <div className="set-group">
              <h3>Connection</h3>
              <ul className="panel">
                <li>
                  <div className="set-row">
                    {connected ? (
                      <span className="dot" aria-hidden="true" />
                    ) : (
                      <StatusMark kind="off" />
                    )}
                    <span className="body">
                      Your PC
                      <span>{connected ? "Connected over Tailscale" : "Reconnecting…"}</span>
                    </span>
                  </div>
                </li>
                <li>
                  <button
                    type="button"
                    className="set-row"
                    onClick={() => {
                      setSignOutError(null);
                      setSignOutOpen(true);
                    }}
                  >
                    <span className="body">
                      Sign out
                      <span>Unpairs this iPhone</span>
                    </span>
                    <Icon name="out" />
                  </button>
                </li>
              </ul>
            </div>
          </div>
        </div>
      </main>

      <Sheet
        open={signOutOpen}
        onClose={() => {
          if (!signingOut) {
            setSignOutOpen(false);
          }
        }}
        title="Sign out of this iPhone?"
        initialFocusRef={cancelSignOutRef}
        footer={
          <>
            <button
              type="button"
              className="btn danger block"
              disabled={signingOut}
              onClick={() => void handleSignOut()}
            >
              <Icon name="out" />
              {signingOut ? "Signing out…" : "Sign out"}
            </button>
            <button
              ref={cancelSignOutRef}
              type="button"
              className="btn outline block"
              disabled={signingOut}
              onClick={() => setSignOutOpen(false)}
            >
              Cancel
            </button>
          </>
        }
      >
        <div className="solid">
          <p>
            You&apos;ll need a new 8-digit code from your PC to use Astryn here again. Nothing on
            the PC is deleted.
          </p>
          {signOutError ? (
            <p className="err" role="alert">
              <StatusMark kind="urgent" />
              <span>{signOutError}</span>
            </p>
          ) : null}
        </div>
      </Sheet>
    </>
  );
}
