// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AssistantApproval } from "@/lib/commands";

const isActiveMock = vi.hoisted(() => vi.fn<(id: string) => boolean>());
const commands = vi.hoisted(() => ({
  MAIN_CHANNEL_ID: 1,
  assistantStatus: vi.fn(),
  assistantHistory: vi.fn(),
  assistantSend: vi.fn(),
  assistantCancel: vi.fn(),
  listAssistantChannels: vi.fn(),
  createAssistantChannel: vi.fn(),
  updateAssistantChannel: vi.fn(),
  deleteAssistantChannel: vi.fn(),
  markAssistantChannelRead: vi.fn(),
  listAssistantApprovals: vi.fn(),
  approveAssistantAction: vi.fn(),
  rejectAssistantAction: vi.fn(),
  listAssistantReminders: vi.fn(),
  addAssistantReminder: vi.fn(),
  completeAssistantReminder: vi.fn(),
  deleteAssistantReminder: vi.fn(),
  listAssistantSessions: vi.fn(),
  errorText: (err: unknown) => (typeof err === "string" ? err : err instanceof Error ? err.message : "Error"),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  Channel: class MockChannel<T> {
    onmessage: ((msg: T) => void) | undefined;
    constructor(onmessage?: (msg: T) => void) {
      this.onmessage = onmessage;
    }
  },
}));
vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: vi.fn(() => Promise.resolve(undefined)),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => undefined)),
}));
vi.mock("goey-toast", () => ({
  gooeyToast: { error: vi.fn(), success: vi.fn() },
}));
vi.mock("@/lib/modules", () => ({
  useModules: () => ({ isActive: isActiveMock }),
}));
vi.mock("@/lib/commands", () => commands);

import { AssistantPanelProvider, useAssistantPanel } from "@/lib/assistantPanel";
import { AssistantDrawer } from "./AssistantDrawer";

const ASK_PROMPT = "Show my week and suggest a plan.";

function Opener() {
  const { setOpen, ask } = useAssistantPanel();
  return (
    <>
      <button type="button" onClick={() => setOpen(true)}>
        Open drawer
      </button>
      <button type="button" onClick={() => ask(ASK_PROMPT)}>
        Ask week
      </button>
    </>
  );
}

function LazyDrawerHost() {
  const { open } = useAssistantPanel();
  return open ? <AssistantDrawer /> : null;
}

function makeApproval(id: number): AssistantApproval {
  return {
    id,
    kind: "delete_local_task",
    payload: JSON.stringify({ id: `t${id}` }),
    summary: `Delete local task t${id}`,
    status: "pending",
    result: null,
    createdAt: "2026-12-30T10:00:00Z",
    decidedAt: null,
    digest: `digest-${id}`,
  };
}

function renderDrawer() {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={qc}>
      <AssistantPanelProvider>
        <Opener />
        <AssistantDrawer />
      </AssistantPanelProvider>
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
  commands.assistantHistory.mockResolvedValue([]);
  commands.listAssistantChannels.mockResolvedValue([
    {
      id: 1,
      name: "Main",
      purpose: "",
      lastMessage: null,
      lastRole: null,
      lastAt: null,
      unread: false,
    },
  ]);
  commands.markAssistantChannelRead.mockResolvedValue(undefined);
  commands.listAssistantApprovals.mockResolvedValue([makeApproval(1), makeApproval(2)]);
  commands.listAssistantReminders.mockResolvedValue([]);
  commands.listAssistantSessions.mockResolvedValue([]);
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("AssistantDrawer", () => {
  it("focuses the message box on opening, shows pending approval count, and returns focus on Escape", async () => {
    renderDrawer();
    const opener = screen.getByRole("button", { name: "Open drawer" });
    opener.focus();
    fireEvent.click(opener);

    const textarea = await screen.findByRole("textbox", { name: "Message" });
    await waitFor(() => {
      expect(document.activeElement).toBe(textarea);
    });

    expect(await screen.findByRole("tab", { name: /Approvals.*\(2\)/ })).toBeInTheDocument();

    // Pressing Escape when focus is outside does not close the drawer.
    opener.focus();
    fireEvent.keyDown(opener, { key: "Escape" });
    expect(screen.getByRole("complementary", { name: "Assistant" })).toBeInTheDocument();

    // Pressing Escape when focus is inside closes it and returns focus to the opener.
    textarea.focus();
    fireEvent.keyDown(textarea, { key: "Escape" });
    expect(screen.queryByRole("complementary", { name: "Assistant" })).toBeNull();
    expect(document.activeElement).toBe(opener);
  });

  it("switches between Chat, Approvals, Reminders, and Sessions tabs", async () => {
    renderDrawer();
    const opener = screen.getByRole("button", { name: "Open drawer" });
    fireEvent.click(opener);

    const approvalsTab = await screen.findByRole("tab", { name: /^Approvals/ });
    fireEvent.click(approvalsTab);
    expect(await screen.findByText("Delete local task t1")).toBeInTheDocument();

    const remindersTab = screen.getByRole("tab", { name: "Reminders" });
    fireEvent.click(remindersTab);
    expect(await screen.findByText("No reminders set.")).toBeInTheDocument();

    const sessionsTab = screen.getByRole("tab", { name: "Sessions" });
    fireEvent.click(sessionsTab);
    expect(await screen.findByText("No coding sessions started yet.")).toBeInTheDocument();
  });

  it("keeps the drawer non-modal with no backdrop and responsive side-by-side classes", async () => {
    renderDrawer();
    fireEvent.click(screen.getByRole("button", { name: "Open drawer" }));

    const aside = await screen.findByRole("complementary", { name: "Assistant" });
    expect(aside.getAttribute("aria-modal")).toBeNull();
    expect(aside.className).toContain("w-[420px]");
    expect(aside.className).toContain("min-[1100px]:relative");
    expect(aside.className).toContain("motion-reduce:transition-none");
  });

  it("opens on ask() when first loaded, fills the Main draft, focuses the message box, and never sends", async () => {
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={qc}>
        <AssistantPanelProvider>
          <Opener />
          <LazyDrawerHost />
        </AssistantPanelProvider>
      </QueryClientProvider>,
    );

    expect(screen.queryByRole("complementary", { name: "Assistant" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Ask week" }));

    const textarea = (await screen.findByRole("textbox", { name: "Message" })) as HTMLTextAreaElement;
    await waitFor(() => {
      expect(textarea.value).toBe(ASK_PROMPT);
      expect(document.activeElement).toBe(textarea);
    });
    expect(commands.assistantSend).not.toHaveBeenCalled();
  });

  it("switches from another tab and channel to Chat/Main on ask(), fills Main draft, keeps Work draft, and never sends", async () => {
    commands.listAssistantChannels.mockResolvedValue([
      {
        id: 1,
        name: "Main",
        purpose: "",
        lastMessage: null,
        lastRole: null,
        lastAt: null,
        unread: false,
      },
      {
        id: 2,
        name: "Work",
        purpose: "",
        lastMessage: null,
        lastRole: null,
        lastAt: null,
        unread: false,
      },
    ]);

    renderDrawer();
    fireEvent.click(screen.getByRole("button", { name: "Open drawer" }));

    fireEvent.click(await screen.findByRole("button", { name: "Main" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Work" }));
    const textarea = (await screen.findByRole("textbox", { name: "Message" })) as HTMLTextAreaElement;
    fireEvent.change(textarea, { target: { value: "Work draft" } });

    fireEvent.click(screen.getByRole("tab", { name: /^Approvals/ }));
    expect(await screen.findByText("Delete local task t1")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Ask week" }));

    const chatTextarea = (await screen.findByRole("textbox", { name: "Message" })) as HTMLTextAreaElement;
    await waitFor(() => {
      expect(chatTextarea.value).toBe(ASK_PROMPT);
      expect(document.activeElement).toBe(chatTextarea);
    });
    expect(screen.getByRole("button", { name: "Main" })).toBeInTheDocument();
    expect(commands.assistantSend).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Main" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Work" }));
    await waitFor(() => {
      expect(chatTextarea.value).toBe("Work draft");
    });
  });

  it("keeps an existing Main draft on ask() and consumes the seed once", async () => {
    renderDrawer();
    fireEvent.click(screen.getByRole("button", { name: "Open drawer" }));

    const textarea = (await screen.findByRole("textbox", { name: "Message" })) as HTMLTextAreaElement;
    fireEvent.change(textarea, { target: { value: "Existing draft" } });

    fireEvent.click(screen.getByRole("button", { name: "Ask week" }));
    await waitFor(() => {
      expect(textarea.value).toBe("Existing draft");
      expect(document.activeElement).toBe(textarea);
    });
    expect(commands.assistantSend).not.toHaveBeenCalled();

    fireEvent.change(textarea, { target: { value: "" } });
    fireEvent.click(screen.getByRole("tab", { name: /^Approvals/ }));
    fireEvent.click(screen.getByRole("tab", { name: "Chat" }));
    await waitFor(() => {
      expect(textarea.value).toBe("");
    });
  });
});
