import { useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ConnectionReadout, SettingsPanel, SettingsZone } from "../SettingsPanel";
import {
  clearJiraCredentials,
  errorText,
  getJiraBoards,
  getJiraStatus,
  setJiraBoard,
  setJiraCredentials,
  setJiraProjects,
  testJiraConnection,
} from "@/lib/commands";
import { clearJiraQueries, useJiraProjects } from "@/lib/jiraQueries";
import { SectionHeader } from "../SectionHeader";

/** Pick which Jira projects sync: the account's projects as checkboxes, saved as a set of keys. */
function ProjectPicker({ saved }: { saved: string[] }) {
  const qc = useQueryClient();
  const [asked, setAsked] = useState(false);
  const [picked, setPicked] = useState<string[] | null>(null);
  const [saving, setSaving] = useState(false);
  const { data: projects, isFetching, isError, error } = useJiraProjects(asked);
  const selected = picked ?? saved;

  const toggle = (key: string) =>
    setPicked((selected.includes(key) ? selected.filter((k) => k !== key) : [...selected, key]));

  const save = async () => {
    setSaving(true);
    try {
      await setJiraProjects(selected);
      clearJiraQueries(qc);
      setPicked(null);
      await qc.invalidateQueries({ queryKey: ["jira-status"] });
      gooeyToast.success(selected.length ? "Jira projects saved" : "No Jira projects selected");
    } catch (err) {
      gooeyToast.error("Could not save the projects", { description: errorText(err) });
    } finally {
      setSaving(false);
    }
  };

  return (
    <SettingsZone
      title="Projects to sync"
      hint="Only the projects you pick are synced. Changing the selection re-syncs from scratch."
    >
      {saved.length > 0 && (
        <p className="text-[13px] text-foreground">
          Syncing <span className="font-mono">{saved.join(", ")}</span>
        </p>
      )}
      {!asked ? (
        <div>
          <Button type="button" variant="outline" size="sm" onClick={() => setAsked(true)}>
            Choose projects
          </Button>
        </div>
      ) : isFetching && !projects ? (
        <p className="text-[13px] text-muted-foreground">Loading projects…</p>
      ) : isError ? (
        <div className="flex items-center gap-3">
          <p className="text-[13px] text-destructive">Couldn't load projects: {errorText(error)}</p>
          <Button type="button" variant="outline" size="sm" onClick={() => void qc.invalidateQueries({ queryKey: ["jira-projects"] })}>
            Retry
          </Button>
        </div>
      ) : (
        <>
          <ul aria-label="Jira projects" className="flex max-h-64 flex-col gap-0.5 overflow-y-auto">
            {(projects ?? []).map((p) => (
              <li key={p.id}>
                <label className="flex cursor-pointer items-center gap-2 rounded-md px-1 py-1 text-sm hover:bg-accent/50">
                  <input
                    type="checkbox"
                    checked={selected.includes(p.key)}
                    onChange={() => toggle(p.key)}
                    className="size-4 accent-[var(--primary)]"
                  />
                  <span className="font-mono text-[12px] text-muted-foreground">{p.key}</span>
                  <span className="truncate">{p.name}</span>
                </label>
              </li>
            ))}
            {projects?.length === 0 && <li className="text-[13px] text-muted-foreground">No projects visible to this account.</li>}
          </ul>
          <div>
            <Button type="button" size="sm" disabled={saving || picked === null} onClick={() => void save()}>
              Save projects
            </Button>
          </div>
        </>
      )}
    </SettingsZone>
  );
}

/** For spaces with more than one board: the one Astryn shows and creates tickets on. */
function BoardPicker({ projectKeys }: { projectKeys: string[] }) {
  const qc = useQueryClient();
  const queryKey = ["jira-boards", projectKeys.join(",")];
  const { data } = useQuery({ queryKey, queryFn: getJiraBoards, enabled: projectKeys.length > 0 });
  const choose = useMutation({
    mutationFn: (v: { key: string; board: string | null }) => setJiraBoard(v.key, v.board),
    onSuccess: () => qc.invalidateQueries({ queryKey }),
    onError: (err) => gooeyToast.error("Could not save the board", { description: errorText(err) }),
  });
  const several = (data ?? []).filter((space) => space.boards.length > 1);
  if (several.length === 0) return null;

  return (
    <SettingsZone title="Boards" hint="Pick the board for each space that has more than one.">
      {several.map((space) => (
        <label key={space.projectKey} className="flex items-center justify-between gap-3">
          <span className="font-mono text-[12px] text-muted-foreground">{space.projectKey}</span>
          <select
            aria-label={`Board for ${space.projectKey}`}
            value={space.chosen ?? ""}
            disabled={choose.isPending}
            onChange={(e) =>
              choose.mutate({ key: space.projectKey, board: e.currentTarget.value || null })
            }
            className="dash-control rounded-md bg-foreground/[0.06] px-2 py-1 text-[12px] text-foreground"
          >
            <option value="">Not picked</option>
            {space.boards.map((board) => (
              <option key={board.id} value={board.id}>
                {board.name}
              </option>
            ))}
          </select>
        </label>
      ))}
    </SettingsZone>
  );
}

export function JiraSection() {
  const qc = useQueryClient();
  const [site, setSite] = useState<string | null>(null);
  const [email, setEmail] = useState<string | null>(null);
  const [token, setToken] = useState("");
  const [saving, setSaving] = useState(false);
  const invalidateStatus = () => qc.invalidateQueries({ queryKey: ["jira-status"] });
  const { data: status } = useQuery({ queryKey: ["jira-status"], queryFn: getJiraStatus });

  const testMut = useMutation({
    mutationFn: () => testJiraConnection(),
    onSuccess: (s) => {
      if (s.state === "connected") gooeyToast.success(`Connected as ${s.name}`);
      invalidateStatus();
    },
    onError: (err) => gooeyToast.error("Jira connection failed", { description: errorText(err) }),
  });

  const clearMut = useMutation({
    mutationFn: () => clearJiraCredentials(),
    onSuccess: () => {
      clearJiraQueries(qc);
      setSite(null);
      setEmail(null);
      gooeyToast.success("Jira credentials cleared");
      invalidateStatus();
    },
    onError: (err) => {
      clearJiraQueries(qc);
      gooeyToast.error("Could not clear the credentials", { description: errorText(err) });
    },
  });

  const busy = saving || testMut.isPending || clearMut.isPending;
  const siteValue = site ?? status?.site ?? "";
  const emailValue = email ?? status?.email ?? "";

  // A direct async call, not a mutation: mutation `variables` would cache the token.
  const handleSave = async (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    const secret = token.trim();
    if (!siteValue.trim() || !emailValue.trim() || !secret) return;
    setToken(""); // clear the secret from component state immediately
    setSaving(true);
    try {
      await setJiraCredentials(siteValue.trim(), emailValue.trim(), secret);
      setSite(null);
      setEmail(null);
      clearJiraQueries(qc);
      gooeyToast.success("Jira credentials saved");
      invalidateStatus();
    } catch (err) {
      clearJiraQueries(qc);
      gooeyToast.error("Could not save the credentials", { description: errorText(err) });
    } finally {
      setSaving(false);
    }
  };

  return (
    <>
      <SectionHeader title="Jira" description="Shows Jira Cloud tickets. The assistant changes one only after your OK." />
      <SettingsPanel label="Jira connection">
        <ConnectionReadout
          state={status?.state}
          text={
            status === undefined
              ? "Checking…"
              : status.state === "connected"
                ? `Connected as ${status.name}`
                : status.state === "unverified"
                  ? "Credentials saved — not verified"
                  : "Not connected"
          }
          actions={
            <>
              <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => testMut.mutate()}>
                Test connection
              </Button>
              <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={() => clearMut.mutate()}>
                Clear credentials
              </Button>
            </>
          }
        />
        <form className="dash-zone grid gap-x-3 gap-y-3 px-4 py-4 sm:grid-cols-2" onSubmit={handleSave}>
          <div className="flex flex-col gap-2 sm:col-span-2">
            <Label htmlFor="jira-site">Jira site</Label>
            <Input
              id="jira-site"
              type="text"
              autoComplete="off"
              placeholder="https://your-team.atlassian.net"
              value={siteValue}
              onChange={(e) => setSite(e.currentTarget.value)}
              disabled={busy}
            />
          </div>
          <div className="flex flex-col gap-2">
            <Label htmlFor="jira-email">Atlassian account email</Label>
            <Input
              id="jira-email"
              type="text"
              autoComplete="off"
              placeholder="you@company.com"
              value={emailValue}
              onChange={(e) => setEmail(e.currentTarget.value)}
              disabled={busy}
            />
          </div>
          <div className="flex flex-col gap-2">
            <Label htmlFor="jira-token">API token</Label>
            <Input
              id="jira-token"
              type="password"
              autoComplete="off"
              placeholder="ATATT…"
              value={token}
              onChange={(e) => setToken(e.currentTarget.value)}
              disabled={busy}
            />
          </div>
          <p className="text-[12px] text-muted-foreground sm:col-span-2">
            Create a classic API token at id.atlassian.com (Security, API tokens). It acts as your account, so
            Astryn writes only what you approve: comments, status moves and new tickets.
          </p>
          <div className="sm:col-span-2">
            <Button type="submit" disabled={busy}>Save Jira credentials</Button>
          </div>
        </form>
        {status && status.state !== "not_configured" && <ProjectPicker saved={status.projectKeys} />}
        {status?.state === "connected" && <BoardPicker projectKeys={status.projectKeys} />}
      </SettingsPanel>
    </>
  );
}
