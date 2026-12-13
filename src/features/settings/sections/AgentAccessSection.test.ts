import { describe, expect, it } from "vitest";
import { agentConfig } from "./AgentAccessSection";

describe("agentConfig", () => {
  const status = { command: "/Applications/Astryn.app/Contents/MacOS/astryn", args: ["--mcp"] };

  it("launches the app in MCP mode and carries no secret", () => {
    const { json, cli } = agentConfig(status);
    expect(JSON.parse(json)).toEqual({ mcpServers: { astryn: { command: status.command, args: ["--mcp"] } } });
    expect(cli).toBe(`claude mcp add astryn -- "${status.command}" --mcp`);
    expect(json + cli).not.toMatch(/token|key|secret/i);
  });

  it("quotes a path with spaces", () => {
    expect(agentConfig({ command: "/My Apps/astryn", args: ["--mcp"] }).cli).toContain('"/My Apps/astryn"');
  });
});
