import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import { Button } from "@/components/ui/button";
import {
  errorText,
  getMcpStatus,
  regenerateMcpToken,
  setMcpAccess,
  type McpStatus,
} from "@/lib/commands";
import { SectionHeader } from "../SectionHeader";
import { ConnectionReadout, SettingsPanel, SettingsZone, Switch } from "../SettingsPanel";

const STATUS_KEY = ["mcp-status"];

/** The MCP config an agent needs. No secret: the launcher reads the access token from the keychain. */
export function agentConfig(s: Pick<McpStatus, "command" | "args">): { json: string; cli: string } {
  const json = JSON.stringify({ mcpServers: { astryn: { command: s.command, args: s.args } } }, null, 2);
  const cli = `claude mcp add astryn -- ${JSON.stringify(s.command)} ${s.args.join(" ")}`;
  return { json, cli };
}

function Snippet({ label, text }: { label: string; text: string }) {
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      gooeyToast.success("Copied");
    } catch {
      gooeyToast.error("Couldn't copy to the clipboard");
    }
  };
  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex items-center justify-between gap-2">
        <span className="text-[12px] lowercase text-muted-foreground">{label}</span>
        <Button variant="ghost" size="sm" onClick={() => void copy()}>
          Copy
        </Button>
      </div>
      <pre className="overflow-x-auto rounded-lg border border-input bg-transparent p-3 font-mono text-[12px] text-foreground">
        {text}
      </pre>
    </div>
  );
}

export function AgentAccessSection() {
  const qc = useQueryClient();
  const { data: status } = useQuery({ queryKey: STATUS_KEY, queryFn: getMcpStatus });
  const [busy, setBusy] = useState(false);

  // Direct async calls, not mutations: nothing here is worth caching, and a failed toggle just reverts.
  const apply = async (change: Partial<Pick<McpStatus, "enabled" | "readWrite" | "chat" | "mail">>) => {
    if (!status) return;
    const { enabled, readWrite, chat, mail } = { ...status, ...change };
    setBusy(true);
    try {
      qc.setQueryData(STATUS_KEY, await setMcpAccess({ enabled, readWrite, chat, mail }));
    } catch (e) {
      gooeyToast.error("Couldn't change agent access", { description: errorText(e) });
      void qc.invalidateQueries({ queryKey: STATUS_KEY });
    } finally {
      setBusy(false);
    }
  };
  const resetToken = async () => {
    setBusy(true);
    try {
      qc.setQueryData(STATUS_KEY, await regenerateMcpToken());
      gooeyToast.success("Access token reset", { description: "Connected agents pick up the new one on their next call." });
    } catch (e) {
      gooeyToast.error("Couldn't reset the token", { description: errorText(e) });
    } finally {
      setBusy(false);
    }
  };

  if (!status) return null;
  const config = agentConfig(status);
  const readout = !status.enabled
    ? { lamp: "off" as const, text: "Agent access is off" }
    : status.listening
      ? { lamp: "success" as const, text: "Agent access is on", detail: `Listening on this computer only (port ${status.port})` }
      : { lamp: "warning" as const, text: "Agent access is on but not listening", detail: `Port ${status.port} may be in use by another program` };

  return (
    <div className="flex flex-col gap-4">
      <SectionHeader
        title="Agent access"
        description="Let a coding agent such as Claude Code work with your tasks, Jira tickets, merge requests, calendar and reports."
      />
      <SettingsPanel label="Agent access">
        <ConnectionReadout {...readout} />
        <SettingsZone
          title="Allow agents"
          hint="Agents connect through a small launcher that talks to this app. They can only reach the tools below, and only while Astryn is running."
          aside={<Switch label="Allow agents to connect" checked={status.enabled} disabled={busy} onChange={(on) => void apply({ enabled: on })} />}
        />
        <SettingsZone
          title="Allow changes"
          hint="Off: agents can read tasks, Jira tickets, merge requests and pipelines, the calendar and reports, and refresh from your providers. On: they can also create, edit, comment on and delete local tasks."
          aside={<Switch label="Allow agents to make changes" checked={status.readWrite} disabled={busy || !status.enabled} onChange={(on) => void apply({ readWrite: on })} />}
        />
        <SettingsZone
          title="Allow Google Chat mentions"
          hint="On: agents can read unread Chat messages that mention you. These are other people's words and leave this computer with whatever AI service the agent uses, so check that your company is fine with it."
          aside={<Switch label="Allow agents to read Google Chat mentions" checked={status.chat} disabled={busy || !status.enabled} onChange={(on) => void apply({ chat: on })} />}
        />
        <SettingsZone
          title="Allow mail"
          hint="On: agents can read your cached Gmail messages, including their text. Mail leaves this computer with whatever AI service the agent uses."
          aside={<Switch label="Allow agents to read mail" checked={status.mail} disabled={busy || !status.enabled} onChange={(on) => void apply({ mail: on })} />}
        />
        <SettingsZone title="Connect an agent" hint="Add Astryn as an MCP server. The config below holds no credentials.">
          <Snippet label="Claude Code" text={config.cli} />
          <Snippet label="Other agents (MCP config)" text={config.json} />
        </SettingsZone>
        <SettingsZone
          title="Your credentials stay private"
          hint="Linear, GitHub, Jira, Google and AI keys never reach an agent: its tools only return tasks, tickets, merge requests, calendar items, report text and, if you allow it, Chat mentions or mail. The access token for this connection lives in your system keychain, not in the config above."
          aside={
            <Button variant="outline" size="sm" onClick={() => void resetToken()} disabled={busy || !status.enabled}>
              Reset access token
            </Button>
          }
        />
      </SettingsPanel>
    </div>
  );
}
