import { useState, type FormEvent } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { openUrl } from "@tauri-apps/plugin-opener";
import { gooeyToast } from "goey-toast";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ConnectionReadout, SettingsPanel } from "../SettingsPanel";
import {
  clearGitlabConnection,
  errorText,
  setGitlabConnection,
  type GitlabStatus,
} from "@/lib/commands";
import { clearGitlabQueries, useGitlabStatus } from "@/lib/gitlabQueries";
import { SectionHeader } from "../SectionHeader";

/** Trim, lowercase, strip a leading `https://` and one trailing `/`, then check `host[:port]`. */
export function normalizeGitlabHost(raw: string): string | null {
  const trimmed = raw.trim().toLowerCase();
  if (!trimmed) return "gitlab.com";
  const withoutScheme = trimmed.startsWith("https://")
    ? trimmed.slice("https://".length)
    : trimmed;
  const host = withoutScheme.endsWith("/") ? withoutScheme.slice(0, -1) : withoutScheme;
  const colon = host.lastIndexOf(":");
  const name = colon >= 0 ? host.slice(0, colon) : host;
  const port = colon >= 0 ? host.slice(colon + 1) : null;
  const alnum = (c: string) => /^[a-z0-9]$/i.test(c);
  const nameOk =
    name.length > 0 &&
    name.length <= 253 &&
    alnum(name[0]!) &&
    alnum(name[name.length - 1]!) &&
    /^[a-z0-9.-]+$/i.test(name);
  const portOk =
    port === null || (port.length > 0 && port.length <= 5 && /^[0-9]+$/.test(port));
  return nameOk && portOk ? host : null;
}

function describe(status: GitlabStatus | undefined): { text: string; detail?: string } {
  if (!status) return { text: "Checking…" };
  switch (status.state) {
    case "connected":
      return { text: `Connected as ${status.login}`, detail: status.host };
    case "unverified":
      return { text: "Token saved — couldn't reach GitLab", detail: status.host };
    case "rejected":
      return {
        text: "GitLab rejected the token. Save a new one below.",
        detail: status.host,
      };
    case "not_configured":
      return { text: "Not connected", detail: status.host };
  }
}

export function GitlabSection() {
  const qc = useQueryClient();
  const { data: status, isFetching, refetch } = useGitlabStatus();
  const [hostInput, setHostInput] = useState<string | null>(null);
  const [token, setToken] = useState("");
  const [saving, setSaving] = useState(false);

  const clearMut = useMutation({
    mutationFn: () => clearGitlabConnection(),
    onSuccess: () => {
      clearGitlabQueries(qc);
      setHostInput(null);
      qc.setQueryData<GitlabStatus>(["gitlab-status"], {
        state: "not_configured",
        host: "gitlab.com",
      });
      void qc.invalidateQueries({ queryKey: ["gitlab-status"] });
      gooeyToast.success("GitLab token cleared");
    },
    onError: (err) => {
      clearGitlabQueries(qc);
      gooeyToast.error("Could not clear the token", { description: errorText(err) });
    },
  });

  const busy = saving || clearMut.isPending;
  const addressValue = hostInput ?? status?.host ?? "";
  const normalizedHost = normalizeGitlabHost(addressValue);
  const tokenUrl = normalizedHost
    ? `https://${normalizedHost}/-/user_settings/personal_access_tokens`
    : null;
  const { text, detail } = describe(status);

  // A direct async call, not a mutation: mutation `variables` would cache the token.
  const handleSave = async (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    const secret = token.trim();
    if (!secret) return;
    const host = addressValue.trim() || null;
    setToken(""); // clear the secret from component state immediately
    setSaving(true);
    try {
      const next = await setGitlabConnection(host, secret);
      setHostInput(null);
      clearGitlabQueries(qc);
      qc.setQueryData<GitlabStatus>(["gitlab-status"], next);
      gooeyToast.success(
        next.state === "connected" ? `Connected as ${next.login}` : "GitLab token saved",
      );
    } catch (err) {
      gooeyToast.error("Could not save GitLab connection", { description: errorText(err) });
    } finally {
      setSaving(false);
    }
  };

  return (
    <>
      <SectionHeader
        title="GitLab"
        description="Powers GitLab merge requests. Your access token is stored in your system keychain."
      />
      <SettingsPanel label="GitLab connection">
        <ConnectionReadout
          state={status?.state ?? "not_configured"}
          text={text}
          detail={detail}
          actions={
            <>
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy || isFetching}
                onClick={() => void refetch()}
              >
                Check again
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                disabled={busy}
                onClick={() => clearMut.mutate()}
              >
                Clear token
              </Button>
            </>
          }
        />
        <form
          className="dash-zone grid gap-x-3 gap-y-3 px-4 py-4 sm:grid-cols-2"
          onSubmit={handleSave}
        >
          <div className="flex flex-col gap-2">
            <Label htmlFor="gitlab-host">GitLab address</Label>
            <Input
              id="gitlab-host"
              type="text"
              autoComplete="off"
              placeholder="gitlab.com"
              value={addressValue}
              onChange={(e) => setHostInput(e.currentTarget.value)}
              disabled={busy}
            />
          </div>
          <div className="flex flex-col gap-2">
            <Label htmlFor="gitlab-token">Access token</Label>
            <Input
              id="gitlab-token"
              type="password"
              autoComplete="off"
              placeholder="glpat-…"
              value={token}
              onChange={(e) => setToken(e.currentTarget.value)}
              disabled={busy}
            />
          </div>
          <p className="text-[12px] text-muted-foreground sm:col-span-2">
            Create a token on GitLab under Preferences, Access tokens. Choose{" "}
            <code>read_api</code> to read merge requests, or <code>api</code> if the assistant may
            also open them.
          </p>
          <div className="flex flex-wrap items-center gap-2 sm:col-span-2">
            <Button type="submit" disabled={busy}>
              Save
            </Button>
            <Button
              type="button"
              variant="outline"
              disabled={!tokenUrl}
              onClick={() => {
                if (tokenUrl) void openUrl(tokenUrl);
              }}
            >
              Create a token
            </Button>
          </div>
        </form>
      </SettingsPanel>
    </>
  );
}
