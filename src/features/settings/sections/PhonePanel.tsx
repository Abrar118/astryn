import { useEffect, useRef, useState, type FormEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { gooeyToast } from "goey-toast";
import type { Lamp } from "@/components/IndicatorLamp";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import {
  cancelPhonePairing,
  errorText,
  getPhoneStatus,
  listPhones,
  removeAllPhones,
  removePhone,
  setPhoneAccess,
  startPhonePairing,
  type PhoneStatus,
} from "@/lib/commands";
import { useModules } from "@/lib/modules";
import { ConnectionReadout, SettingsPanel, SettingsZone, Switch } from "../SettingsPanel";

export const PHONE_QUERY_KEY = ["assistant", "phone"] as const;
const PHONE_DEVICES_KEY = ["assistant", "phone", "devices"] as const;
const PHONE_CHANGED_EVENT = "phone-changed";
const DEFAULT_SERVE_COMMAND = "tailscale serve --bg 47822";
const REMOVE_CONFIRM_MS = 4000;

const FIELD_CLASS =
  "w-full rounded-lg border-0 bg-muted px-2.5 py-2 text-[13px] text-foreground outline-none ring-0 placeholder:text-muted-foreground focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50";

type ActivePairing = {
  code: string;
  expiresAt: number;
};

function phoneReadout(status: PhoneStatus): { lamp: Lamp; text: string; detail?: string } {
  if (status.problem === "assistant_off") {
    return {
      lamp: "warning",
      text: "The assistant is off",
      detail: "Turn on the assistant above to allow your phone and other computers.",
    };
  }
  if (status.problem === "no_host") {
    return {
      lamp: "warning",
      text: "Add your PC's Tailscale name",
      detail: "Save a name ending in .ts.net to start phone and computer access.",
    };
  }
  if (status.problem === "port_in_use") {
    return {
      lamp: "danger",
      text: "Port 47822 is already in use",
      detail: "Close the program using port 47822, then turn access off and on.",
    };
  }
  if (!status.enabled) {
    return {
      lamp: "off",
      text: "Phone and computer access is off",
    };
  }
  if (status.running) {
    return {
      lamp: "success",
      text: "Ready for your phone and other computers",
      detail: status.url ?? (status.host ? `https://${status.host}` : undefined),
    };
  }
  return {
    lamp: "neutral",
    text: "Phone and computer access isn't running",
  };
}

function formatPairingCode(code: string): string {
  const digits = code.replace(/\s+/g, "");
  if (digits.length === 8) {
    return `${digits.slice(0, 4)} ${digits.slice(4)}`;
  }
  return code;
}

function formatCountdown(totalSeconds: number): string {
  const clamped = Math.max(0, totalSeconds);
  const mins = Math.floor(clamped / 60);
  const secs = clamped % 60;
  return `${mins}:${String(secs).padStart(2, "0")}`;
}

function formatLastUsed(timestamp: string): string {
  const date = new Date(timestamp);
  if (Number.isNaN(date.getTime())) return timestamp;
  return new Intl.DateTimeFormat("en-GB", {
    timeZone: "Asia/Dhaka",
    dateStyle: "medium",
    timeStyle: "short",
  }).format(date);
}

export function PhonePanel() {
  const qc = useQueryClient();
  const llmOn = useModules().isActive("llm");

  const { data: status } = useQuery({
    queryKey: PHONE_QUERY_KEY,
    queryFn: getPhoneStatus,
    enabled: llmOn,
  });
  const { data: phones = [] } = useQuery({
    queryKey: PHONE_DEVICES_KEY,
    queryFn: listPhones,
    enabled: llmOn,
  });

  const [draftHost, setDraftHost] = useState<string | null>(null);
  const [hostError, setHostError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const [pairing, setPairing] = useState<ActivePairing | null>(null);
  const [secondsLeft, setSecondsLeft] = useState(0);

  const [confirmRemoveId, setConfirmRemoveId] = useState<number | null>(null);
  const [confirmRemoveAll, setConfirmRemoveAll] = useState(false);
  const removeTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const removeAllTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const activePairing = status?.running ? pairing : null;

  useEffect(() => {
    if (!llmOn) return;
    let disposed = false;
    // Caught: outside a real Tauri webview (tests, plain `vite`) listen() rejects.
    const stop = listen(PHONE_CHANGED_EVENT, () => {
      if (disposed) return;
      setPairing(null);
      setSecondsLeft(0);
      void qc.invalidateQueries({ queryKey: PHONE_QUERY_KEY });
    }).catch(() => undefined);
    return () => {
      disposed = true;
      void stop.then((unlisten) => unlisten?.());
    };
  }, [llmOn, qc]);

  useEffect(() => {
    if (!activePairing) return;
    const tick = () => {
      const remaining = Math.max(0, Math.ceil((activePairing.expiresAt - Date.now()) / 1000));
      if (remaining <= 0) {
        setPairing(null);
        setSecondsLeft(0);
        return;
      }
      setSecondsLeft(remaining);
    };
    const interval = setInterval(tick, 1000);
    const timeout = setTimeout(() => {
      setPairing(null);
      setSecondsLeft(0);
    }, Math.max(0, activePairing.expiresAt - Date.now()));
    return () => {
      clearInterval(interval);
      clearTimeout(timeout);
    };
  }, [activePairing]);

  useEffect(() => {
    return () => {
      if (removeTimerRef.current !== null) clearTimeout(removeTimerRef.current);
      if (removeAllTimerRef.current !== null) clearTimeout(removeAllTimerRef.current);
    };
  }, []);

  if (!llmOn || !status) return null;

  const readout = phoneReadout(status);
  const hostValue = draftHost ?? status.host;
  const hasSavedHost = status.host.trim().length > 0;
  const command = status.command || DEFAULT_SERVE_COMMAND;

  const clearRemoveTimer = () => {
    if (removeTimerRef.current !== null) {
      clearTimeout(removeTimerRef.current);
      removeTimerRef.current = null;
    }
  };

  const clearRemoveAllTimer = () => {
    if (removeAllTimerRef.current !== null) {
      clearTimeout(removeAllTimerRef.current);
      removeAllTimerRef.current = null;
    }
  };

  const handleSaveHost = async (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    const trimmed = hostValue.trim();
    if (status.enabled && trimmed === "") {
      setHostError("Enter your PC's Tailscale name.");
      return;
    }
    setHostError(null);
    setBusy(true);
    try {
      const previousHost = status.host;
      const saved = await setPhoneAccess(status.enabled, trimmed);
      qc.setQueryData(PHONE_QUERY_KEY, saved);
      setDraftHost(null);
      if (saved.host !== previousHost) {
        setPairing(null);
        setSecondsLeft(0);
        void qc.invalidateQueries({ queryKey: PHONE_DEVICES_KEY });
      }
      gooeyToast.success("Tailscale name saved");
    } catch (err) {
      const msg = errorText(err);
      setHostError(msg);
      gooeyToast.error("Couldn't save the Tailscale name", { description: msg });
    } finally {
      setBusy(false);
    }
  };

  const handleToggleEnabled = async (on: boolean) => {
    if (busy) return;
    if (on && !hasSavedHost) return;
    setBusy(true);
    try {
      const saved = await setPhoneAccess(on, status.host);
      qc.setQueryData(PHONE_QUERY_KEY, saved);
      if (!on) {
        setPairing(null);
        setSecondsLeft(0);
      }
    } catch (err) {
      gooeyToast.error("Couldn't update phone and computer access", { description: errorText(err) });
      void qc.invalidateQueries({ queryKey: PHONE_QUERY_KEY });
    } finally {
      setBusy(false);
    }
  };

  const handleCopyCommand = async () => {
    try {
      await navigator.clipboard.writeText(command);
      gooeyToast.success("Copied");
    } catch {
      gooeyToast.error("Couldn't copy to the clipboard");
    }
  };

  const handleStartPairing = async () => {
    if (busy || !status.running) return;
    setBusy(true);
    try {
      const next = await startPhonePairing();
      const secs = Math.max(0, Math.round(next.expiresInSeconds));
      if (secs === 0) {
        setPairing(null);
        setSecondsLeft(0);
        return;
      }
      // Keep the pairing code in component memory only — never clipboard, toast, or storage.
      setPairing({
        code: next.code,
        expiresAt: Date.now() + secs * 1000,
      });
      setSecondsLeft(secs);
    } catch (err) {
      gooeyToast.error("Couldn't start pairing", { description: errorText(err) });
    } finally {
      setBusy(false);
    }
  };

  const handleCancelPairing = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await cancelPhonePairing();
      setPairing(null);
      setSecondsLeft(0);
    } catch (err) {
      gooeyToast.error("Couldn't cancel pairing", { description: errorText(err) });
      void qc.invalidateQueries({ queryKey: PHONE_QUERY_KEY });
    } finally {
      setBusy(false);
    }
  };

  const handleRemovePhone = async (id: number) => {
    if (busy) return;
    if (confirmRemoveId !== id) {
      clearRemoveAllTimer();
      setConfirmRemoveAll(false);
      setConfirmRemoveId(id);
      clearRemoveTimer();
      removeTimerRef.current = setTimeout(() => {
        setConfirmRemoveId(null);
        removeTimerRef.current = null;
      }, REMOVE_CONFIRM_MS);
      return;
    }
    clearRemoveTimer();
    setConfirmRemoveId(null);
    setBusy(true);
    try {
      await removePhone(id);
      await qc.invalidateQueries({ queryKey: PHONE_DEVICES_KEY });
    } catch (err) {
      gooeyToast.error("Couldn't remove the device", { description: errorText(err) });
    } finally {
      setBusy(false);
    }
  };

  const handleRemoveAll = async () => {
    if (busy) return;
    if (!confirmRemoveAll) {
      clearRemoveTimer();
      setConfirmRemoveId(null);
      setConfirmRemoveAll(true);
      clearRemoveAllTimer();
      removeAllTimerRef.current = setTimeout(() => {
        setConfirmRemoveAll(false);
        removeAllTimerRef.current = null;
      }, REMOVE_CONFIRM_MS);
      return;
    }
    clearRemoveAllTimer();
    setConfirmRemoveAll(false);
    setBusy(true);
    try {
      await removeAllPhones();
      await qc.invalidateQueries({ queryKey: PHONE_DEVICES_KEY });
    } catch (err) {
      gooeyToast.error("Couldn't remove paired devices", { description: errorText(err) });
    } finally {
      setBusy(false);
    }
  };

  return (
    <SettingsPanel label="Phone and other computers">
      <ConnectionReadout {...readout} />

      <form noValidate onSubmit={(e) => void handleSaveHost(e)} className="dash-zone flex flex-col gap-2 px-4 py-4">
        <Label htmlFor="phone-tailscale-host">Tailscale name</Label>
        <div className="flex items-center gap-2">
          <input
            id="phone-tailscale-host"
            type="text"
            autoComplete="off"
            spellCheck={false}
            placeholder="my-pc.tail1234.ts.net"
            value={hostValue}
            disabled={busy}
            aria-describedby="phone-tailscale-host-hint"
            onChange={(e) => {
              setDraftHost(e.currentTarget.value);
              if (hostError) setHostError(null);
            }}
            className={FIELD_CLASS}
          />
          <Button type="submit" size="sm" disabled={busy}>
            Save
          </Button>
        </div>
        <p id="phone-tailscale-host-hint" className="text-[12px] text-muted-foreground">
          The full name from the Tailscale app, for example my-pc.tail1234.ts.net. Changing this name signs out all paired phones and computers.
        </p>
        {hostError && (
          <p role="alert" className="text-[12px] text-destructive">
            {hostError}
          </p>
        )}
      </form>

      <SettingsZone
        title="Allow phone and other computers"
        hint="Lets your paired phone or another computer reach the assistant over your private Tailscale network."
        aside={
          <Switch
            label="Allow phone and other computers"
            checked={status.enabled}
            // Turning access off must always remain possible, even without a saved name.
            disabled={busy || (!hasSavedHost && !status.enabled)}
            onChange={(on) => void handleToggleEnabled(on)}
          />
        }
      />

      <SettingsZone
        title="Tailscale Serve command"
        hint="Run this once on your PC so your phone and other computers can connect over HTTPS. Never use tailscale funnel."
      >
        <div className="flex items-center gap-2 rounded-lg bg-muted px-3 py-2">
          <code className="min-w-0 flex-1 overflow-x-auto font-mono text-[12px] text-foreground">
            {command}
          </code>
          <Button type="button" variant="ghost" size="sm" onClick={() => void handleCopyCommand()}>
            Copy
          </Button>
        </div>
      </SettingsZone>

      <SettingsZone
        title="Pair a phone or computer"
        hint="Generate a one-time code to sign in from your phone or another computer. It expires after 5 minutes."
        aside={
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={busy || !status.running}
            onClick={() => void handleStartPairing()}
          >
            Pair a phone or computer
          </Button>
        }
      >
        {activePairing && (
          <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg bg-muted px-3.5 py-2.5">
            <div className="flex flex-col gap-0.5">
              <p
                aria-label="Pairing code"
                className="font-mono text-[20px] font-semibold tracking-[0.14em] tabular-nums text-foreground"
              >
                {formatPairingCode(activePairing.code)}
              </p>
              <p className="text-[12px] tabular-nums text-muted-foreground">
                Expires in {formatCountdown(secondsLeft)}
              </p>
            </div>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              disabled={busy}
              onClick={() => void handleCancelPairing()}
            >
              Cancel
            </Button>
          </div>
        )}
      </SettingsZone>

      <SettingsZone
        title="Phones and computers"
        aside={
          phones.length > 0 ? (
            <Button
              type="button"
              variant={confirmRemoveAll ? "destructive" : "outline"}
              size="sm"
              disabled={busy}
              onClick={() => void handleRemoveAll()}
            >
              {confirmRemoveAll ? "Remove all?" : "Remove all"}
            </Button>
          ) : undefined
        }
      >
        {phones.length === 0 ? (
          <p className="text-[13px] text-muted-foreground">No paired phones or computers yet.</p>
        ) : (
          <ul className="flex flex-col gap-1.5">
            {phones.map((phone) => {
              const confirming = confirmRemoveId === phone.id;
              return (
                <li key={phone.id} className="-mx-2 flex items-center gap-3 rounded-lg px-2 py-1.5 transition-colors hover:bg-foreground/[0.04]">
                  <div className="min-w-0 flex-1">
                    <p className="truncate text-[13px] font-medium text-foreground">{phone.name}</p>
                    <p className="text-[12px] text-muted-foreground">
                      Last used {formatLastUsed(phone.lastUsedAt)} ·{" "}
                      {phone.notifications ? "Notifications on" : "Notifications off"}
                    </p>
                  </div>
                  <Button
                    type="button"
                    variant={confirming ? "destructive" : "ghost"}
                    size="sm"
                    disabled={busy}
                    aria-label={confirming ? `Remove ${phone.name}?` : `Remove ${phone.name}`}
                    onClick={() => void handleRemovePhone(phone.id)}
                  >
                    {confirming ? "Remove?" : "Remove"}
                  </Button>
                </li>
              );
            })}
          </ul>
        )}
      </SettingsZone>

      <SettingsZone>
        <p className="text-[13px] text-muted-foreground">Your PC must be on and awake.</p>
      </SettingsZone>
    </SettingsPanel>
  );
}
