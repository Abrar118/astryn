import { useEffect, useRef, useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { openUrl } from "@tauri-apps/plugin-opener";
import { gooeyToast } from "goey-toast";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { IndicatorLamp } from "@/components/IndicatorLamp";
import { ConnectionReadout, SettingsPanel, SettingsZone } from "../SettingsPanel";
import {
  cancelGithubSignIn,
  clearGithubToken,
  errorText,
  getGithubClientId,
  getGithubStatus,
  pollGithubSignIn,
  setGithubToken,
  startGithubSignIn,
  testGithubConnection,
  type GitHubDeviceCode,
} from "@/lib/commands";
import { clearGithubQueries } from "@/lib/queries";
import { SectionHeader } from "../SectionHeader";

const NEW_OAUTH_APP_URL = "https://github.com/settings/applications/new";

/** Sanitized poll errors worth retrying: the pending sign-in is still alive in Rust. */
const TRANSIENT_POLL_ERRORS = new Set([
  "Could not reach the service. Check your connection.",
  "Rate limit reached. Try again shortly.",
]);

export function GithubSection() {
  const qc = useQueryClient();
  const [clientIdInput, setClientIdInput] = useState("");
  const [editingClientId, setEditingClientId] = useState(false);
  const [starting, setStarting] = useState(false);
  const [pending, setPending] = useState<GitHubDeviceCode | null>(null);
  const [ghInput, setGhInput] = useState("");
  const [ghSaving, setGhSaving] = useState(false);

  const invalidateGhStatus = () => qc.invalidateQueries({ queryKey: ["github-status"] });
  const invalidateClientId = () => qc.invalidateQueries({ queryKey: ["github-client-id"] });
  const { data: ghStatus } = useQuery({ queryKey: ["github-status"], queryFn: getGithubStatus });
  const { data: savedClientId } = useQuery({
    queryKey: ["github-client-id"],
    queryFn: getGithubClientId,
  });

  // Poll the token endpoint (through Rust) at the interval GitHub asks for.
  useEffect(() => {
    if (!pending) return;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const schedule = (seconds: number) => {
      timer = setTimeout(async () => {
        try {
          const r = await pollGithubSignIn();
          if (cancelled) return;
          if (r.state === "connected") {
            setPending(null);
            setEditingClientId(false);
            setClientIdInput("");
            clearGithubQueries(qc);
            gooeyToast.success(`Connected as ${r.login}`);
            void invalidateGhStatus();
            void invalidateClientId();
          } else {
            schedule(r.interval);
          }
        } catch (err) {
          if (cancelled) return;
          // Network blips and rate limits leave the sign-in pending; expiry and
          // refusals return terminal errors from Rust.
          if (TRANSIENT_POLL_ERRORS.has(errorText(err))) {
            schedule(pending.interval);
            return;
          }
          setPending(null);
          gooeyToast.error("GitHub sign-in failed", { description: errorText(err) });
        }
      }, Math.max(1, seconds) * 1000);
    };
    schedule(pending.interval);
    return () => {
      cancelled = true;
      if (timer) clearTimeout(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pending]);

  // Leaving the section mid-sign-in abandons it, so drop the pending code in Rust too.
  const pendingRef = useRef(pending);
  pendingRef.current = pending;
  useEffect(
    () => () => {
      if (pendingRef.current) cancelGithubSignIn().catch(() => {});
    },
    [],
  );

  const ghTestMut = useMutation({
    mutationFn: () => testGithubConnection(),
    onSuccess: (s) => {
      if (s.state === "connected") gooeyToast.success(`Connected as ${s.login}`);
      void invalidateGhStatus();
    },
    onError: (err) => gooeyToast.error("GitHub connection failed", { description: errorText(err) }),
  });

  const ghClearMut = useMutation({
    mutationFn: () => clearGithubToken(),
    onSuccess: () => {
      setPending(null);
      clearGithubQueries(qc);
      gooeyToast.success("GitHub token cleared");
      void invalidateGhStatus();
    },
    onError: (err) => {
      clearGithubQueries(qc);
      gooeyToast.error("Could not clear the token", { description: errorText(err) });
    },
  });

  const ghBusy = starting || ghSaving || ghTestMut.isPending || ghClearMut.isPending;

  const handleStart = async (clientId: string | null) => {
    if (ghBusy) return;
    const trimmed = clientId === null ? null : clientId.trim();
    if (clientId !== null && !trimmed) return;
    setStarting(true);
    try {
      const code = await startGithubSignIn(trimmed);
      setPending(code);
      setEditingClientId(false);
      void invalidateClientId();
    } catch (err) {
      gooeyToast.error("Couldn't start GitHub sign-in", { description: errorText(err) });
    } finally {
      setStarting(false);
    }
  };

  const handleFormStart = async (e: FormEvent) => {
    e.preventDefault();
    await handleStart(clientIdInput);
  };

  const handleCancel = async () => {
    setPending(null);
    try {
      await cancelGithubSignIn();
    } catch {
      /* nothing pending is fine */
    }
  };

  const copyCode = async (code: string) => {
    try {
      await navigator.clipboard.writeText(code);
      gooeyToast.success("Code copied");
    } catch {
      gooeyToast.error("Couldn't copy the code");
    }
  };

  const handleGhSave = async (e: FormEvent) => {
    e.preventDefault();
    if (ghBusy) return;
    const token = ghInput.trim();
    if (!token) return;
    setGhInput(""); // clear the secret from component state immediately
    setGhSaving(true);
    try {
      await setGithubToken(token);
      setPending(null);
      clearGithubQueries(qc);
      gooeyToast.success("GitHub token saved");
      void invalidateGhStatus();
    } catch (err) {
      clearGithubQueries(qc);
      gooeyToast.error("Could not save the token", { description: errorText(err) });
    } finally {
      setGhSaving(false);
    }
  };

  const hasSavedClientId = Boolean(savedClientId) && !editingClientId;

  return (
    <>
      <SectionHeader
        title="GitHub"
        description="Powers pull requests, contributions and the documentation viewer."
      />
      <SettingsPanel label="GitHub connection">
        <ConnectionReadout
          state={ghStatus?.state}
          text={
            ghStatus === undefined
              ? "Checking…"
              : ghStatus.state === "connected"
                ? `Connected as ${ghStatus.login}`
                : ghStatus.state === "unverified"
                  ? "Token saved — not verified"
                  : "Not connected"
          }
          actions={
            <>
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={ghBusy}
                onClick={() => ghTestMut.mutate()}
              >
                Test connection
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                disabled={ghBusy}
                onClick={() => ghClearMut.mutate()}
              >
                Clear token
              </Button>
            </>
          }
        />

        <SettingsZone
          title="Connect GitHub"
          hint={
            <>
              Connect asks for <code>repo</code> scope.
            </>
          }
        >
          {pending ? (
            <div className="flex flex-col gap-3">
              <p role="status" aria-live="polite" className="flex items-center gap-2 text-[13px] text-foreground">
                <IndicatorLamp tone="neutral" />
                Enter this code on GitHub. Astryn finishes by itself.
              </p>
              <code
                aria-label={`GitHub verification code: ${pending.userCode}`}
                className="w-fit rounded-lg bg-muted px-3 py-1.5 font-mono text-2xl tracking-widest text-foreground select-all"
              >
                {pending.userCode}
              </code>
              <div className="flex flex-wrap gap-2">
                <Button type="button" onClick={() => void openUrl(pending.verificationUri)}>
                  Open GitHub
                </Button>
                <Button type="button" variant="outline" onClick={() => void copyCode(pending.userCode)}>
                  Copy code
                </Button>
                <Button type="button" variant="ghost" onClick={() => void handleCancel()}>
                  Cancel
                </Button>
              </div>
            </div>
          ) : savedClientId === undefined ? (
            <p role="status" className="text-[13px] text-muted-foreground">
              Checking…
            </p>
          ) : hasSavedClientId ? (
            <div className="flex flex-wrap items-center gap-2">
              <Button type="button" disabled={ghBusy} onClick={() => void handleStart(null)}>
                Connect GitHub
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                disabled={ghBusy}
                onClick={() => {
                  setEditingClientId(true);
                  setClientIdInput("");
                }}
              >
                Use another client ID
              </Button>
            </div>
          ) : (
            <form className="flex flex-col gap-3" onSubmit={handleFormStart}>
              <div className="flex flex-col gap-2">
                <Label htmlFor="github-client-id">Client ID</Label>
                <div className="flex gap-2">
                  <Input
                    id="github-client-id"
                    autoComplete="off"
                    spellCheck={false}
                    placeholder="Ov23li…"
                    value={clientIdInput}
                    onChange={(e) => setClientIdInput(e.currentTarget.value)}
                    disabled={ghBusy}
                  />
                  <Button type="submit" disabled={ghBusy || !clientIdInput.trim()}>
                    Connect GitHub
                  </Button>
                </div>
              </div>
              <p className="text-[12px] text-muted-foreground">
                1. On GitHub, open Settings, Developer settings, OAuth Apps, New OAuth App. 2. Use
                any name, and http://localhost for both addresses. Tick Enable Device Flow. 3. Copy
                the Client ID here. It is not a secret.
              </p>
              <div className="flex flex-wrap gap-2">
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={() => void openUrl(NEW_OAUTH_APP_URL)}
                >
                  New GitHub OAuth App
                </Button>
                {savedClientId && (
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    disabled={ghBusy}
                    onClick={() => {
                      setEditingClientId(false);
                      setClientIdInput("");
                    }}
                  >
                    Cancel
                  </Button>
                )}
              </div>
            </form>
          )}
        </SettingsZone>

        <div className="dash-zone px-4 py-3">
          <details>
            <summary className="w-fit cursor-pointer list-none rounded-sm text-[12px] text-muted-foreground underline decoration-muted-foreground underline-offset-4 outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring [&::-webkit-details-marker]:hidden">
              Use a token instead
            </summary>
            <form className="mt-3 flex flex-col gap-2" onSubmit={handleGhSave}>
              <Label htmlFor="github-token">GitHub personal access token (classic)</Label>
              <div className="flex gap-2">
                <Input
                  id="github-token"
                  type="password"
                  autoComplete="off"
                  placeholder="ghp_…"
                  value={ghInput}
                  onChange={(e) => setGhInput(e.currentTarget.value)}
                  disabled={ghBusy}
                />
                <Button type="submit" disabled={ghBusy}>
                  Save GitHub token
                </Button>
              </div>
              <p className="text-[12px] text-muted-foreground">
                Needs <code>repo</code> scope. Add <code>read:org</code> only if org/team membership
                is required. Classic tokens grant broad repo access; for SSO orgs, authorize the
                token.
              </p>
            </form>
          </details>
        </div>
      </SettingsPanel>
    </>
  );
}
