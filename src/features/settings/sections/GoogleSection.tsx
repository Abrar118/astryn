import { useEffect, useRef, useState, type FormEvent } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { IndicatorLamp } from "@/components/IndicatorLamp";
import {
  cancelGoogleSignIn,
  errorText,
  googleSignIn,
  googleSignOut,
  setGoogleCalendars,
  setGoogleClient,
  syncGoogleCalendar,
} from "@/lib/commands";
import { MODULES, useModules } from "@/lib/modules";
import { invalidateGoogleTaskReads, useGoogleCalendars, useGoogleStatus } from "@/lib/googleQueries";
import { ConnectionReadout, SettingsPanel, SettingsZone } from "../SettingsPanel";
import { SectionHeader } from "../SectionHeader";
import { GoogleDrivePanel } from "./GoogleDrivePanel";

/** A scope URL as a short readable name ("calendar.readonly"). */
const scopeName = (s: string) => s.replace("https://www.googleapis.com/auth/", "");

/** Pick which of the account's calendars appear on Calendar and This Week. */
function CalendarPicker() {
  const qc = useQueryClient();
  const { data } = useGoogleCalendars();
  const [busy, setBusy] = useState(false);
  const calendars = data?.calendars ?? [];

  const refresh = async () => {
    setBusy(true);
    try {
      await syncGoogleCalendar();
      void qc.invalidateQueries({ queryKey: ["google-calendars"] });
      void qc.invalidateQueries({ queryKey: ["google-events"] });
    } catch (err) {
      gooeyToast.error("Google Calendar sync failed", { description: errorText(err) });
    } finally {
      setBusy(false);
    }
  };

  const toggle = async (id: string, on: boolean) => {
    const ids = calendars.filter((c) => (c.id === id ? on : c.selected)).map((c) => c.id);
    setBusy(true);
    try {
      await setGoogleCalendars(ids);
      await syncGoogleCalendar();
    } catch (err) {
      gooeyToast.error("Couldn't update calendars", { description: errorText(err) });
    } finally {
      void qc.invalidateQueries({ queryKey: ["google-calendars"] });
      void qc.invalidateQueries({ queryKey: ["google-events"] });
      setBusy(false);
    }
  };

  return (
    <SettingsZone
      title="Calendars"
      hint="Events from the calendars you tick appear on Calendar and This Week. Your primary calendar starts selected."
      aside={
        <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => void refresh()}>
          {busy ? "Syncing…" : "Sync now"}
        </Button>
      }
    >
      {calendars.length === 0 ? (
        <p className="text-[13px] text-muted-foreground">No calendars yet. Sync to load your calendar list.</p>
      ) : (
        <ul className="flex flex-col gap-1" aria-label="Google calendars">
          {calendars.map((c) => (
            <li key={c.id}>
              <label className="flex items-center gap-2.5 rounded-md px-1 py-1 text-[13px] text-foreground">
                <input
                  type="checkbox"
                  checked={c.selected}
                  disabled={busy}
                  onChange={(e) => void toggle(c.id, e.target.checked)}
                />
                <span
                  aria-hidden
                  className="size-2.5 shrink-0 rounded-full"
                  style={{ backgroundColor: c.color ?? "var(--muted-foreground)" }}
                />
                <span className="truncate">{c.name}</span>
                {c.isPrimary && <span className="text-[12px] text-muted-foreground">primary</span>}
              </label>
            </li>
          ))}
        </ul>
      )}
    </SettingsZone>
  );
}

/**
 * The Google account every Google module shares: the user's own OAuth client
 * (client ID here, secret in the keychain), browser sign-in with PKCE, and
 * which modules still need a permission. Tokens never reach the webview.
 */
export function GoogleSection() {
  const qc = useQueryClient();
  const { data: status } = useGoogleStatus();
  const { isActive } = useModules();
  const [clientId, setClientId] = useState("");
  const [secret, setSecret] = useState("");
  const [saving, setSaving] = useState(false);
  const [signingIn, setSigningIn] = useState(false);
  const [signingOut, setSigningOut] = useState(false);
  const cancelled = useRef(false);

  // Start from the saved client ID (the secret is never read back).
  const savedId = status?.clientId ?? "";
  useEffect(() => setClientId(savedId), [savedId]);

  // Leaving the section mid-sign-in abandons it, so free the loopback port in Rust too.
  const signingInRef = useRef(false);
  signingInRef.current = signingIn;
  useEffect(
    () => () => {
      if (signingInRef.current) cancelGoogleSignIn().catch(() => {});
    },
    [],
  );

  const refresh = () => {
    void qc.invalidateQueries({ queryKey: ["google-status"] });
    void qc.invalidateQueries({ queryKey: ["google-calendars"] });
    void qc.invalidateQueries({ queryKey: ["google-events"] });
    void qc.invalidateQueries({ queryKey: ["google-calendar-sync"] });
    void qc.invalidateQueries({ queryKey: ["google-tasks-sync"] });
    invalidateGoogleTaskReads(qc);
    // Signing out or switching account wipes cached Drive documents, Chat and Gmail.
    for (const key of ["docs-sources", "docs-tree", "doc-content", "docs-sync", "docs-search", "docs-index-status", "gdrive-doc-link", "google-chat-catchup", "google-chat-sync", "gmail-inbox", "gmail-sync"]) {
      void qc.invalidateQueries({ queryKey: [key] });
    }
  };

  const signedIn = status?.state === "connected" || status?.state === "unverified";
  const configured = !!status?.clientId && status.hasClientSecret;
  const busy = saving || signingIn || signingOut;

  const save = async (e: FormEvent) => {
    e.preventDefault();
    const id = clientId.trim();
    if (busy || !id) return;
    const typed = secret;
    setSecret(""); // the secret leaves the input immediately
    setSaving(true);
    try {
      await setGoogleClient(id, typed);
      gooeyToast.success("Google client saved");
      refresh();
    } catch (err) {
      gooeyToast.error("Couldn't save the Google client", { description: errorText(err) });
    } finally {
      setSaving(false);
    }
  };

  const signIn = async () => {
    cancelled.current = false;
    setSigningIn(true);
    try {
      await googleSignIn();
      gooeyToast.success("Signed in to Google");
    } catch (err) {
      if (!cancelled.current) gooeyToast.error("Google sign-in failed", { description: errorText(err) });
    } finally {
      setSigningIn(false);
      refresh();
    }
  };

  const cancel = async () => {
    cancelled.current = true;
    try {
      await cancelGoogleSignIn();
    } catch {
      /* nothing pending is fine */
    }
  };

  const signOut = async () => {
    setSigningOut(true);
    try {
      await googleSignOut();
      gooeyToast.success("Signed out of Google");
    } catch (err) {
      gooeyToast.error("Could not sign out", { description: errorText(err) });
    } finally {
      setSigningOut(false);
      refresh();
    }
  };

  return (
    <>
      <SectionHeader title="Google" description="One Google account for every Google module, using your own OAuth client." />
      <SettingsPanel label="Google account">
        <ConnectionReadout
          state={status?.state}
          text={
            status === undefined
              ? "Checking…"
              : status.state === "connected"
                ? `Signed in as ${status.email}`
                : status.state === "unverified"
                  ? "Signed in — email unknown"
                  : "Not signed in"
          }
          actions={
            signedIn && !signingIn ? (
              <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={() => void signOut()}>
                Sign out
              </Button>
            ) : undefined
          }
        />

        {signedIn && status && (
          <SettingsZone title="Permissions granted" hint="Sign in again after turning on another Google module to grant it.">
            {status.scopes.length > 0 ? (
              <ul className="flex flex-wrap gap-1.5" aria-label="Granted scopes">
                {status.scopes.map((s) => (
                  <li key={s} className="rounded-md border border-border bg-muted px-2 py-0.5 font-mono text-[12px] text-foreground">
                    {scopeName(s)}
                  </li>
                ))}
              </ul>
            ) : (
              <p className="text-[13px] text-muted-foreground">None reported.</p>
            )}
            {status.reconnect.map((m) => (
              <div key={m} className="flex flex-wrap items-center gap-3">
                <p className="flex items-center gap-2 text-[13px] text-foreground">
                  <IndicatorLamp tone="warning" />
                  {MODULES[m].name} needs a permission you haven’t granted.
                </p>
                <Button type="button" size="sm" disabled={busy} onClick={() => void signIn()}>
                  Reconnect to grant {MODULES[m].name}
                </Button>
              </div>
            ))}
          </SettingsZone>
        )}

        {isActive("google-calendar") && signedIn && <CalendarPicker />}
        {isActive("google-drive") && signedIn && <GoogleDrivePanel />}

        <form className="dash-zone grid gap-x-3 gap-y-3 px-4 py-4 sm:grid-cols-2" onSubmit={save}>
          <div className="flex flex-col gap-2">
            <Label htmlFor="google-client-id">OAuth client ID</Label>
            <Input
              id="google-client-id"
              autoComplete="off"
              spellCheck={false}
              placeholder="1234567890-abc.apps.googleusercontent.com"
              value={clientId}
              onChange={(e) => setClientId(e.currentTarget.value)}
              disabled={busy}
            />
          </div>
          <div className="flex flex-col gap-2">
            <Label htmlFor="google-client-secret">Client secret</Label>
            <Input
              id="google-client-secret"
              type="password"
              autoComplete="off"
              spellCheck={false}
              placeholder={status?.hasClientSecret ? "Saved in the keychain" : "GOCSPX-…"}
              value={secret}
              onChange={(e) => setSecret(e.currentTarget.value)}
              disabled={busy}
            />
          </div>
          <div className="flex flex-wrap gap-2 sm:col-span-2">
            <Button type="submit" variant="outline" disabled={busy || !clientId.trim() || (!secret.trim() && !status?.hasClientSecret)}>
              Save client
            </Button>
            {signingIn ? (
              <Button type="button" variant="ghost" onClick={() => void cancel()}>
                Cancel sign-in
              </Button>
            ) : (
              <Button type="button" disabled={busy || !configured} onClick={() => void signIn()}>
                {signedIn ? "Sign in again" : "Sign in with Google"}
              </Button>
            )}
          </div>
          {signingIn && (
            <p role="status" className="text-[12px] text-muted-foreground sm:col-span-2">
              Waiting for you to finish in the browser…
            </p>
          )}
          {signedIn && (
            <p className="text-[12px] text-muted-foreground sm:col-span-2">
              Changing the client ID signs you out. Signing in with another account replaces the cached Google data.
            </p>
          )}
        </form>

        <SettingsZone title="Set up your Google client">
          <ol className="list-decimal space-y-1 pl-5 text-[13px] text-muted-foreground">
            <li>In Google Cloud console, create or pick a project in your Workspace organization.</li>
            <li>APIs &amp; Services, Library: enable the Google Calendar API, the Google Drive API for Drive (and the API of each other Google module you turn on).</li>
            <li>OAuth consent screen: choose the Internal user type and add the scopes your modules use.</li>
            <li>Credentials, Create credentials, OAuth client ID: application type Desktop app. Paste its client ID and secret above.</li>
            <li>
              For Google Chat, also configure the Chat app: in the Chat API Configuration tab, turn off “Interactive
              features” (or, if Google requires it, choose an HTTP endpoint with a placeholder https URL such as
              https://example.com) and limit visibility to yourself.
            </li>
            <li>Choose Sign in with Google; the browser opens and returns to Astryn on this computer only.</li>
          </ol>
        </SettingsZone>
      </SettingsPanel>
    </>
  );
}
