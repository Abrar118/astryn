// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AssistantApproval } from "@/lib/commands";

const commands = vi.hoisted(() => ({
  assistantStatus: vi.fn(),
  listAssistantApprovals: vi.fn(),
  approveAssistantAction: vi.fn(),
  rejectAssistantAction: vi.fn(),
  errorText: (err: unknown) => String(err),
}));

vi.mock("@/lib/modules", () => ({
  useModules: () => ({ isActive: () => true }),
}));
vi.mock("@/lib/commands", () => commands);

import { ChatApprovals } from "./ChatApprovals";

const row = (id: number, status: string): AssistantApproval => ({
  id,
  kind: "set_reminder",
  payload: JSON.stringify({ text: `call ${id}` }),
  summary: `Set reminder "call ${id}"`,
  status,
  result: null,
  createdAt: "2026-12-30T10:00:00Z",
  decidedAt: null,
  digest: `d${id}`,
});

beforeEach(() => {
  commands.assistantStatus.mockResolvedValue({ enabled: true });
  commands.listAssistantApprovals.mockResolvedValue([row(1, "pending"), row(2, "done"), row(3, "pending")]);
  commands.approveAssistantAction.mockResolvedValue({ ...row(1, "done"), result: "Set reminder #1." });
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("ChatApprovals", () => {
  it("shows only this answer's waiting cards and approves with the digest", async () => {
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={client}>
        <ChatApprovals ids={[1, 2]} />
      </QueryClientProvider>,
    );

    await screen.findByRole("article", { name: 'Set reminder "call 1"' });
    expect(screen.queryByRole("article", { name: 'Set reminder "call 2"' })).toBeNull();
    expect(screen.queryByRole("article", { name: 'Set reminder "call 3"' })).toBeNull();
    expect(screen.queryByRole("button", { name: "Not now" })).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Approve" }));

    await waitFor(() => expect(commands.approveAssistantAction).toHaveBeenCalledWith(1, "d1"));
    // Decided here, so it stays to show the result.
    await screen.findByText("Set reminder #1.");
  });
});
