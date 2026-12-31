// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AssistantSession } from "@/lib/commands";

const isActiveMock = vi.hoisted(() => vi.fn<(id: string) => boolean>());
const commands = vi.hoisted(() => ({
  listAssistantSessions: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => undefined)),
}));
vi.mock("@/lib/modules", () => ({
  useModules: () => ({ isActive: isActiveMock }),
}));
vi.mock("@/lib/commands", () => commands);

import { SessionsTab } from "./SessionsTab";

function renderSessions() {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={qc}>
      <SessionsTab />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  isActiveMock.mockReturnValue(true);
  commands.listAssistantSessions.mockResolvedValue([]);
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("SessionsTab", () => {
  it("shows empty state when no coding sessions exist", async () => {
    renderSessions();
    expect(await screen.findByText("No coding sessions started yet.")).toBeInTheDocument();
  });

  it("renders session project, tool, status, branch, changed files, exit code, and refreshes", async () => {
    const rows: AssistantSession[] = [
      {
        id: 2,
        projectId: 1,
        projectName: "astryn",
        tool: "claude",
        status: "running",
        exitCode: null,
        startedAt: "2026-12-30T10:00:00Z",
        endedAt: null,
        branch: "feat/sessions",
        changedFiles: 3,
      },
      {
        id: 1,
        projectId: 2,
        projectName: "docs",
        tool: "antigravity",
        status: "ended",
        exitCode: 1,
        startedAt: "2026-12-30T09:00:00Z",
        endedAt: "2026-12-30T09:10:00Z",
        branch: "main",
        changedFiles: 1,
      },
    ];
    commands.listAssistantSessions.mockResolvedValue(rows);

    renderSessions();

    const list = await screen.findByRole("list", { name: "Sessions" });
    const items = within(list).getAllByRole("listitem");
    expect(items).toHaveLength(2);

    expect(items[0]).toHaveTextContent("astryn");
    expect(items[0]).toHaveTextContent("Claude Code");
    expect(items[0]).toHaveTextContent("running");
    expect(items[0]).toHaveTextContent("feat/sessions");
    expect(items[0]).toHaveTextContent("3 changed files");

    expect(items[1]).toHaveTextContent("docs");
    expect(items[1]).toHaveTextContent("Antigravity");
    expect(items[1]).toHaveTextContent("Stopped with an error");
    expect(items[1]).toHaveTextContent("main");
    expect(items[1]).toHaveTextContent("1 changed file");

    fireEvent.click(screen.getByRole("button", { name: "Refresh sessions" }));
    await waitFor(() => {
      expect(commands.listAssistantSessions).toHaveBeenCalledTimes(2);
    });
  });
});
