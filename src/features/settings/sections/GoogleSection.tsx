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
  setGoogleAccountService,
  setGoogleCalendars,
  setGoogleClient,
  syncGoogleCalendar,
  type AccountSyncResult,
  type GoogleAccountStatus,
  type GoogleCalendarInfo,
  type ModuleId,
} from "@/lib/commands";
import { GOOGLE_MODULES, MODULES, useModules } from "@/lib/modules";
import {
  accountsForService,
  formatAccountFailures,
  invalidateGoogleTaskReads,
  useGoogleCalendars,
  useGoogleStatus,
} from "@/lib/googleQueries";
import { connectionLamp, ConnectionReadout, SettingsPanel, SettingsZone, Switch } from "../SettingsPanel";
import { SectionHeader } from "../SectionHeader";
import { GoogleDrivePanel } from "./GoogleDrivePanel";

const SINGLE_ACCOUNT_SERVICES = new Set<ModuleId>(["google-chat", "google-tasks"]);

function accountLabel(a: GoogleAccountStatus): string {
  return a.email ?? "Signed in — email unknown";
}

/** Pick which calendars from each Calendar-assigned account appear on Calendar and This Week. */
function CalendarPicker({ accounts }: { accounts: GoogleAccountStatus[] }) {
  const qc = useQueryClient();
  const { data } = useGoogleCalendars();
  const [busy, setBusy] = useState(false);
  const calendars = data?.calendars ?? [];

  const reportSync = (failed: AccountSyncResult[]) => {
    if (failed.length > 0) {
      gooeyToast.error("Google Calendar sync failed", {
        description: formatAccountFailures(failed),
      });
    }
  };

  const refresh = async () => {
    setBusy(true);
    try {
      const r = await syncGoogleCalendar();
      reportSync(r.accounts.filter((a) => !a.ok));
      void qc.invalidateQueries({ queryKey: ["google-calendars"] });
      void qc.invalidateQueries({ queryKey: ["google-events"] });
    } catch (err) {
      gooeyToast.error("Google Calendar sync failed", { description: errorText(err) });
    } finally {
      setBusy(false);
    }
  };

  const toggle = async (accountId: string, calId: string, on: boolean) => {
    const accountCals = calendars.filter((c) => c.accountId === accountId);
    const ids = accountCals.filter((c) => (c.id === calId ? on : c.selected)).map((c) => c.id);
    setBusy(true);
    try {
      await setGoogleCalendars(accountId, ids);
      const r = await syncGoogleCalendar();
      reportSync(r.accounts.filter((a) => !a.ok));
    } catch (err) {
      gooeyToast.error("Couldn't update calendars", { description: errorText(err) });
    } finally {
      void qc.invalidateQueries({ queryKey: ["google-calendars"] });
      void qc.invalidateQueries({ queryKey: ["google-events"] });
      setBusy(false);
    }
  };

  // Group calendars by account in account order (plus any cached account id).
  const groups: { accountId: string; label: string; items: GoogleCalendarInfo[] }[] = [];
  const seen = new Set<string>();
  for (const a of accounts) {
    seen.add(a.id);
    const items = calendars.filter((c) => c.accountId === a.id);
    groups.push({ accountId: a.id, label: accountLabel(a), items });
  }
  for (const c of calendars) {
    if (seen.has(c.accountId)) continue;
    seen.add(c.accountId);
    groups.push({
      accountId: c.accountId,
      label: c.accountEmail ?? c.accountId,
      items: calendars.filter((x) => x.accountId === c.accountId),
    });
  }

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
        <div className="flex flex-col gap-3">
          {groups.map((g) => (
            <div key={g.accountId} className="flex flex-col gap-1">
              <p className="text-[12px] font-medium text-muted-foreground">{g.label}</p>
              {g.items.length === 0 ? (
                <p className="pl-1 text-[12px] text-muted-foreground">No calendars synced yet.</p>
              ) : (
                <ul className="flex flex-col gap-1" aria-label={`Google calendars for ${g.label}`}>
                  {g.items.map((c) => (
                    <li key={`${c.accountId}:${c.id}`}>
                      <label className="flex items-center gap-2.5 rounded-md px-1 py-1 text-[13px] text-foreground">
                        <input
                          type="checkbox"
                          checked={c.selected}
                          disabled={busy}
                          onChange={(e) => void toggle(c.accountId, c.id, e.target.checked)}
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
            </div>
          ))}
        </div>
      )}
    </SettingsZone>
  );
}

/**
 * Google accounts: shared OAuth desktop client, a list of signed-in accounts
 * with per-service switches, reconnect and sign-out, an "Add account" flow,
 * per-account calendar selection, and the Drive folder picker.
 */
export function GoogleSection() {
  const qc = useQueryClient();
  const { data: status } = useGoogleStatus();
  const { isActive } = useModules();
  const [clientId, setClientId] = useState("");
  const [secret, setSecret] = useState("");
  const [saving, setSaving] = useState(false);
  const [signingIn, setSigningIn] = useState(false);
  const [updatingAccount, setUpdatingAccount] = useState<string | null>(null);
  const [confirmSignOut, setConfirmSignOut] = useState<string | null>(null);
  const [pickedOverrides, setPickedOverrides] = useState<Partial<Record<ModuleId, boolean>>>({});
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
    for (const key of [
      "docs-sources",
      "docs-status",
      "docs-tree",
      "doc-content",
      "docs-sync",
      "docs-search",
      "docs-index-status",
      "gdrive-doc-link",
      "google-drive-folders",
      "google-chat-catchup",
      "google-chat-sync",
      "gmail-inbox",
      "gmail-sync",
    ]) {
      void qc.invalidateQueries({ queryKey: [key] });
    }
  };

  const accounts = status?.accounts ?? [];
  const enabledGoogle = GOOGLE_MODULES.filter((m) => isActive(m));
  const calendarAccounts = accountsForService(status, "google-calendar");
  const driveAccounts = accountsForService(status, "google-drive");
  const configured = !!status?.clientId && status.hasClientSecret;
  const busy = saving || signingIn || updatingAccount !== null;

  const currentOwner = (m: ModuleId): GoogleAccountStatus | undefined =>
    accounts.find((a) => a.services.includes(m));

  // Effective service selection for "Add account": multi-account services default on;
  // single-account services (Chat, Tasks) default on only when no account serves them yet.
  const isPickedForNew = (m: ModuleId): boolean => {
    const override = pickedOverrides[m];
    if (override !== undefined) return override;
    if (SINGLE_ACCOUNT_SERVICES.has(m)) return !currentOwner(m);
    return true;
  };
  const selectedNewServices = enabledGoogle.filter(isPickedForNew);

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

  const startSignIn = async (services: ModuleId[], reconnectId?: string | null) => {
    cancelled.current = false;
    setSigningIn(true);
    try {
      await googleSignIn(services, reconnectId ?? null);
      gooeyToast.success(reconnectId ? "Google account reconnected" : "Google account added");
      if (!reconnectId) setPickedOverrides({});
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

  const toggleService = async (account: GoogleAccountStatus, module: ModuleId, on: boolean) => {
    setUpdatingAccount(account.id);
    try {
      await setGoogleAccountService(account.id, module, on);
    } catch (err) {
      gooeyToast.error("Couldn't update account services", { description: errorText(err) });
    } finally {
      setUpdatingAccount(null);
      refresh();
    }
  };

  const signOut = async (account: GoogleAccountStatus) => {
    setUpdatingAccount(account.id);
    try {
      await googleSignOut(account.id);
      setConfirmSignOut(null);
      gooeyToast.success(`Signed out ${accountLabel(account)}`);
    } catch (err) {
      gooeyToast.error("Could not sign out", { description: errorText(err) });
    } finally {
      setUpdatingAccount(null);
      refresh();
    }
  };

  return (
    <>
      <SectionHeader
        title="Google"
        description="Connect one or more Google accounts and choose which account serves each Google module."
      />
      <SettingsPanel label="Google accounts">
        {status === undefined ? (
          <ConnectionReadout text="Checking…" />
        ) : accounts.length === 0 ? (
          <ConnectionReadout state="not_configured" text="Not signed in" />
        ) : (
          <ul aria-label="Google accounts" className="divide-y divide-border/70">
            {accounts.map((account) => {
              const label = accountLabel(account);
              const needsReconnect = account.reconnect.length > 0 || account.state === "not_configured";
              const lamp = needsReconnect ? "warning" : connectionLamp(account.state);
              const confirming = confirmSignOut === account.id;
              return (
                <li key={account.id} className="dash-zone flex flex-col gap-3 px-4 py-4">
                  <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
                    <IndicatorLamp tone={lamp} />
                    <div className="min-w-0 flex-1">
                      <p className="truncate text-[14px] font-medium text-foreground">{label}</p>
                      {account.reconnect.length > 0 && (
                        <p className="text-[12px] text-muted-foreground">
                          Needs permission for {account.reconnect.map((m) => MODULES[m].name).join(", ")}.
                        </p>
                      )}
                    </div>
                    <div className="flex flex-wrap items-center gap-1.5">
                      {needsReconnect && (
                        <Button
                          type="button"
                          size="sm"
                          disabled={busy || !configured}
                          aria-label={`Reconnect ${label}`}
                          onClick={() => void startSignIn(account.services, account.id)}
                        >
                          Reconnect
                        </Button>
                      )}
                      {confirming ? (
                        <div className="flex items-center gap-1">
                          <Button
                            type="button"
                            variant="ghost"
                            size="sm"
                            disabled={busy}
                            onClick={() => setConfirmSignOut(null)}
                          >
                            Cancel
                          </Button>
                          <Button
                            type="button"
                            variant="destructive"
                            size="sm"
                            disabled={busy}
                            aria-label={`Confirm sign out ${label}`}
                            onClick={() => void signOut(account)}
                          >
                            Sign out
                          </Button>
                        </div>
                      ) : (
                        <Button
                          type="button"
                          variant="ghost"
                          size="sm"
                          disabled={busy}
                          aria-label={`Sign out ${label}`}
                          onClick={() => setConfirmSignOut(account.id)}
                        >
                          Sign out
                        </Button>
                      )}
                    </div>
                  </div>

                  {enabledGoogle.length > 0 && (
                    <ul
                      aria-label={`Services for ${label}`}
                      className="grid gap-1.5 pl-5 sm:grid-cols-2"
                    >
                      {enabledGoogle.map((m) => {
                        const on = account.services.includes(m);
                        const single = SINGLE_ACCOUNT_SERVICES.has(m);
                        const other = single && !on ? currentOwner(m) : undefined;
                        return (
                          <li key={m} className="flex items-center justify-between gap-3 rounded-md py-1">
                            <div className="min-w-0">
                              <span className="text-[13px] text-foreground">{MODULES[m].name}</span>
                              {single && (
                                <span className="ml-1.5 text-[12px] text-muted-foreground">
                                  {other ? `one account · moves from ${accountLabel(other)}` : "one account"}
                                </span>
                              )}
                            </div>
                            <Switch
                              label={`${MODULES[m].name} for ${label}`}
                              checked={on}
                              disabled={busy}
                              onChange={(checked) => void toggleService(account, m, checked)}
                            />
                          </li>
                        );
                      })}
                    </ul>
                  )}
                </li>
              );
            })}
          </ul>
        )}

        <SettingsZone
          title="Add account"
          hint="Choose the services this account will serve. Only those permissions are requested from Google."
        >
          {enabledGoogle.length > 0 && (
            <fieldset className="flex flex-col gap-1.5">
              <legend className="sr-only">Services for new account</legend>
              <div className="grid gap-1.5 sm:grid-cols-2">
                {enabledGoogle.map((m) => {
                  const single = SINGLE_ACCOUNT_SERVICES.has(m);
                  const other = single ? currentOwner(m) : undefined;
                  return (
                    <label
                      key={m}
                      className="flex items-center gap-2.5 rounded-md px-1 py-1 text-[13px] text-foreground"
                    >
                      <input
                        type="checkbox"
                        checked={isPickedForNew(m)}
                        disabled={busy}
                        onChange={(e) =>
                          setPickedOverrides((prev) => ({ ...prev, [m]: e.target.checked }))
                        }
                      />
                      <span className="truncate">{MODULES[m].name}</span>
                      {single && (
                        <span className="text-[12px] text-muted-foreground">
                          {other ? "one account · replaces current" : "one account"}
                        </span>
                      )}
                    </label>
                  );
                })}
              </div>
            </fieldset>
          )}
          <div className="flex flex-wrap items-center gap-2">
            {signingIn ? (
              <Button type="button" variant="ghost" onClick={() => void cancel()}>
                Cancel sign-in
              </Button>
            ) : (
              <Button
                type="button"
                disabled={busy || !configured || (enabledGoogle.length > 0 && selectedNewServices.length === 0)}
                onClick={() => void startSignIn(selectedNewServices, null)}
              >
                Add account
              </Button>
            )}
          </div>
          {signingIn && (
            <p role="status" className="text-[12px] text-muted-foreground">
              Waiting for you to finish in the browser…
            </p>
          )}
        </SettingsZone>

        {isActive("google-calendar") && calendarAccounts.length > 0 && (
          <CalendarPicker accounts={calendarAccounts} />
        )}
        {isActive("google-drive") && driveAccounts.length > 0 && (
          <GoogleDrivePanel accounts={driveAccounts} />
        )}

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
            <Button
              type="submit"
              variant="outline"
              disabled={busy || !clientId.trim() || (!secret.trim() && !status?.hasClientSecret)}
            >
              Save client
            </Button>
          </div>
          {accounts.length > 0 && (
            <p className="text-[12px] text-muted-foreground sm:col-span-2">
              Changing the client ID signs out all connected Google accounts.
            </p>
          )}
        </form>

        <SettingsZone title="Set up your Google client">
          <ol className="list-decimal space-y-1 pl-5 text-[13px] text-muted-foreground">
            <li>In Google Cloud console, create or pick a project.</li>
            <li>APIs &amp; Services, Library: enable the API of each Google module you turn on (Gmail, Calendar, Drive, Chat, Tasks).</li>
            <li>OAuth consent screen: choose External (adding each Google account as a test user) or Internal for one Workspace organization, and add the scopes your modules use.</li>
            <li>Credentials, Create credentials, OAuth client ID: application type Desktop app. Paste its client ID and secret above.</li>
            <li>
              For Google Chat, also configure the Chat app: in the Chat API Configuration tab, turn off “Interactive
              features” (or, if Google requires it, choose an HTTP endpoint with a placeholder https URL such as
              https://example.com) and limit visibility to yourself.
            </li>
            <li>Choose Add account; the browser opens and returns to Astryn on this computer only.</li>
          </ol>
        </SettingsZone>
      </SettingsPanel>
    </>
  );
}
