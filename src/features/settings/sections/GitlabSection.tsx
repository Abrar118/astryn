import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import { Button } from "@/components/ui/button";
import { ConnectionReadout, SettingsPanel, SettingsZone, connectionLamp } from "../SettingsPanel";
import { errorText, setGitlabHost, type GitlabStatus } from "@/lib/commands";
import { clearGitlabQueries, useGitlabStatus } from "@/lib/gitlabQueries";
import { SectionHeader } from "../SectionHeader";

const SELECT =
  "h-8 min-w-0 cursor-pointer rounded-lg border border-input bg-transparent px-2 text-sm text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-60";

/** What the readout says and what to do next, per what glab reports. */
function describe(status: GitlabStatus | undefined): { text: string; detail?: string } {
  if (!status) return { text: "Checking…" };
  switch (status.state) {
    case "connected":
      return { text: `Connected as ${status.login}`, detail: status.host ?? "glab's default host" };
    case "unverified":
      return { text: "glab found — couldn't reach GitLab", detail: "Check your connection, then check again." };
    case "not_configured":
      return status.problem === "glab_missing"
        ? { text: "glab not found", detail: "Install the GitLab CLI: brew install glab" }
        : { text: "glab isn't logged in", detail: "Run glab auth login in a terminal, then check again." };
  }
}

export function GitlabSection() {
  const qc = useQueryClient();
  const { data: status, isFetching, refetch } = useGitlabStatus();
  const [switching, setSwitching] = useState(false);
  const { text, detail } = describe(status);

  const chooseHost = async (value: string) => {
    setSwitching(true);
    try {
      await setGitlabHost(value || null);
      clearGitlabQueries(qc);
      gooeyToast.success(value ? `Using ${value}` : "Using glab's default host");
    } catch (err) {
      clearGitlabQueries(qc);
      gooeyToast.error("Could not change the host", { description: errorText(err) });
    } finally {
      setSwitching(false);
    }
  };

  // The picker only matters when glab knows several hosts (or one is already pinned).
  const hosts = status ? [...new Set([...status.hosts, ...(status.host ? [status.host] : [])])] : [];
  const showHosts = !!status && (status.hosts.length > 1 || status.host !== null);

  return (
    <>
      <SectionHeader
        title="GitLab"
        description="Powers GitLab merge requests through the glab CLI. Astryn stores no GitLab token; glab keeps your login."
      />
      <SettingsPanel label="GitLab connection">
        <ConnectionReadout
          lamp={connectionLamp(status?.state)}
          text={text}
          detail={detail}
          actions={
            <Button type="button" variant="outline" size="sm" disabled={isFetching || switching} onClick={() => void refetch()}>
              Check again
            </Button>
          }
        />
        {showHosts && (
          <SettingsZone title="Host" hint="Which GitLab host glab should talk to. Changing it resets the cached merge requests.">
            <select
              aria-label="GitLab host"
              className={SELECT}
              value={status?.host ?? ""}
              disabled={switching}
              onChange={(e) => void chooseHost(e.target.value)}
            >
              <option value="">glab's default host</option>
              {hosts.map((h) => (
                <option key={h} value={h}>
                  {h}
                </option>
              ))}
            </select>
          </SettingsZone>
        )}
      </SettingsPanel>
    </>
  );
}
