// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AssistantApproval } from "@/lib/commands";

const isActiveMock = vi.hoisted(() => vi.fn<(id: string) => boolean>());
const commands = vi.hoisted(() => ({
  assistantStatus: vi.fn(),
  listAssistantApprovals: vi.fn(),
  approveAssistantAction: vi.fn(),
  rejectAssistantAction: vi.fn(),
  errorText: (err: unknown) => (typeof err === "string" ? err : err instanceof Error ? err.message : "Error"),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => undefined)),
}));
vi.mock("@/lib/modules", () => ({
  useModules: () => ({ isActive: isActiveMock }),
}));
vi.mock("@/lib/commands", () => commands);

import { ApprovalsTab } from "./ApprovalsTab";

function renderApprovals() {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={qc}>
      <ApprovalsTab />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  isActiveMock.mockReturnValue(true);
  commands.assistantStatus.mockResolvedValue({
    enabled: true,
    configured: true,
    router: "ready",
    ourModel: "Qwen",
    ourModelLoaded: true,
    otherModel: null,
  });
  commands.listAssistantApprovals.mockResolvedValue([]);
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("ApprovalsTab", () => {
  it("shows every payload field including nested objects, null as cleared, and long text with Show all", async () => {
    const longDesc = "Line of text ".repeat(30);
    const pending: AssistantApproval = {
      id: 1,
      kind: "update_local_task",
      payload: JSON.stringify({
        id: "t-42",
        patch: {
          title: "Updated title",
          dueDate: null,
          description: longDesc,
          meta: { priority: 2 },
        },
      }),
      summary: "Update local task t-42",
      status: "pending",
      result: null,
      createdAt: "2026-12-30T10:00:00Z",
      decidedAt: null,
      digest: "sha256-abc",
    };
    commands.listAssistantApprovals.mockResolvedValue([pending]);

    renderApprovals();

    const card = await screen.findByRole("article", { name: "Update local task t-42" });
    expect(within(card).getByText("id")).toBeInTheDocument();
    expect(within(card).getByText("t-42")).toBeInTheDocument();
    expect(within(card).getByText("patch")).toBeInTheDocument();
    expect(within(card).getByText("title")).toBeInTheDocument();
    expect(within(card).getByText("Updated title")).toBeInTheDocument();
    expect(within(card).getByText("dueDate")).toBeInTheDocument();
    expect(within(card).getByText("cleared")).toBeInTheDocument();
    expect(within(card).getByText("meta")).toBeInTheDocument();
    expect(within(card).getByText("priority")).toBeInTheDocument();
    expect(within(card).getByText("2")).toBeInTheDocument();
    expect(within(card).getByRole("button", { name: "Show all" })).toBeInTheDocument();
    expect(within(card).getByText((t) => t.startsWith("Line of text"))).toBeInTheDocument();
    // Never autofocus Approve and never offer approve all.
    expect(document.activeElement).not.toBe(within(card).getByRole("button", { name: "Approve" }));
    expect(screen.queryByRole("button", { name: /approve all/i })).toBeNull();
  });

  it("lists the oldest waiting request first and shows hidden direction characters", async () => {
    const row = (id: number, title: string): AssistantApproval => ({
      id,
      kind: "create_local_task",
      payload: JSON.stringify({ title }),
      summary: `Request ${id}`,
      status: "pending",
      result: null,
      createdAt: "2026-12-30T10:00:00Z",
      decidedAt: null,
      digest: `d${id}`,
    });
    commands.listAssistantApprovals.mockResolvedValue([row(9, "new"), row(4, "pay\u202Eeno")]);
    renderApprovals();
    await screen.findByRole("article", { name: "Request 4" });
    expect(screen.getAllByRole("article").map((el) => el.getAttribute("aria-label"))).toEqual(["Request 4", "Request 9"]);
    expect(screen.getByText("pay\uFFFDeno")).toBeInTheDocument();
  });

  it("double clicking Approve sends only one request with the displayed digest and disables both buttons", async () => {
    const pending: AssistantApproval = {
      id: 7,
      kind: "delete_local_task",
      payload: JSON.stringify({ id: "t-7" }),
      summary: "Delete local task t-7",
      status: "pending",
      result: null,
      createdAt: "2026-12-30T10:00:00Z",
      decidedAt: null,
      digest: "digest-on-screen-7",
    };
    let resolveApprove: ((v: Omit<AssistantApproval, "digest">) => void) | null = null;
    commands.listAssistantApprovals.mockResolvedValue([pending]);
    commands.approveAssistantAction.mockImplementation(
      () =>
        new Promise<Omit<AssistantApproval, "digest">>((resolve) => {
          resolveApprove = resolve;
        }),
    );

    renderApprovals();

    const approveBtn = await screen.findByRole("button", { name: "Approve" });
    const rejectBtn = screen.getByRole("button", { name: "Reject" });

    fireEvent.click(approveBtn);
    fireEvent.click(approveBtn);

    expect(commands.approveAssistantAction).toHaveBeenCalledTimes(1);
    expect(commands.approveAssistantAction).toHaveBeenCalledWith(7, "digest-on-screen-7");
    expect(approveBtn).toBeDisabled();
    expect(rejectBtn).toBeDisabled();

    await act(async () => {
      resolveApprove?.({
        id: 7,
        kind: "delete_local_task",
        payload: pending.payload,
        summary: pending.summary,
        status: "done",
        result: "Deleted t-7.",
        createdAt: pending.createdAt,
        decidedAt: "2026-12-30T10:01:00Z",
      });
    });

    await waitFor(() => {
      expect(screen.getByText("Deleted t-7.")).toBeInTheDocument();
    });
  });

  it("folds decided rows, limits them to 20, and shows failed restart note verbatim", async () => {
    const decided: AssistantApproval[] = Array.from({ length: 22 }, (_, i) => ({
      id: 100 - i,
      kind: "delete_local_task",
      payload: JSON.stringify({ id: `t-${i}` }),
      summary: `Decided item ${i}`,
      status: i === 0 ? "failed" : "done",
      result: i === 0 ? "The app restarted before this finished." : "ok",
      createdAt: "2026-12-30T09:00:00Z",
      decidedAt: "2026-12-30T09:05:00Z",
      digest: `d-${i}`,
    }));
    commands.listAssistantApprovals.mockResolvedValue(decided);

    renderApprovals();

    const toggle = await screen.findByRole("button", { name: "Decided (20)" });
    expect(screen.queryByText("Decided item 0")).toBeNull();

    fireEvent.click(toggle);
    expect(await screen.findByText("Decided item 0")).toBeInTheDocument();
    expect(screen.getByText("The app restarted before this finished.")).toBeInTheDocument();
    expect(screen.getByText("failed")).toBeInTheDocument();
    expect(screen.queryByText("Decided item 20")).toBeNull();
  });

  it("renders readable diff with hidden chars replaced for save_knowledge_page and falls back when malformed", async () => {
    const changed: AssistantApproval = {
      id: 1,
      kind: "save_knowledge_page",
      payload: JSON.stringify({
        path: "notes/plan\u202E.md",
        before: ["old", "1", "2", "3", "4", "5", "6", "7", "end"].join("\n"),
        content: ["new\u200Bline", "1", "2", "3", "4", "5", "6", "7", "end"].join("\n"),
      }),
      summary: "Update knowledge page plan",
      status: "pending",
      result: null,
      createdAt: "2026-12-30T10:00:00Z",
      decidedAt: null,
      digest: "d-page-1",
    };
    const malformed: AssistantApproval = {
      id: 2,
      kind: "save_knowledge_page",
      payload: JSON.stringify({ path: "notes/bad.md", content: "hi" }),
      summary: "Malformed page change",
      status: "pending",
      result: null,
      createdAt: "2026-12-30T10:01:00Z",
      decidedAt: null,
      digest: "d-page-2",
    };
    commands.listAssistantApprovals.mockResolvedValue([changed, malformed]);

    renderApprovals();

    const card = await screen.findByRole("article", { name: "Update knowledge page plan" });
    expect(within(card).getByText("notes/plan\uFFFD.md")).toBeInTheDocument();
    expect(card).toHaveTextContent("- old");
    expect(card).toHaveTextContent("+ new\uFFFDline");
    expect(within(card).getByText("… 6 unchanged lines")).toBeInTheDocument();
    expect(within(card).queryByText("before")).toBeNull();
    expect(within(card).queryByText("content")).toBeNull();

    const fallback = screen.getByRole("article", { name: "Malformed page change" });
    expect(within(fallback).getByText("path")).toBeInTheDocument();
    expect(within(fallback).getByText("notes/bad.md")).toBeInTheDocument();
    expect(within(fallback).getByText("content")).toBeInTheDocument();
  });

  it("renders readable diff for save_skill just like save_knowledge_page", async () => {
    const skillChange: AssistantApproval = {
      id: 3,
      kind: "save_skill",
      payload: JSON.stringify({
        path: "plan-my-day/SKILL.md",
        before: "---\nname: plan-my-day\n---\n\nOld step.\n",
        content: "---\nname: plan-my-day\n---\n\nNew step.\n",
      }),
      summary: 'Change skill "plan-my-day". The assistant will follow it as your instructions.',
      status: "pending",
      result: null,
      createdAt: "2026-12-30T10:02:00Z",
      decidedAt: null,
      digest: "d-skill-3",
    };
    commands.listAssistantApprovals.mockResolvedValue([skillChange]);

    renderApprovals();

    const card = await screen.findByRole("article", { name: skillChange.summary });
    expect(within(card).getByText("plan-my-day/SKILL.md")).toBeInTheDocument();
    expect(card).toHaveTextContent("- Old step.");
    expect(card).toHaveTextContent("+ New step.");
    expect(within(card).queryByText("before")).toBeNull();
    expect(within(card).queryByText("content")).toBeNull();
  });
});
