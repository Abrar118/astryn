// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AssistantApproval, ModelServerStatus } from "@/lib/commands";

const isActiveMock = vi.hoisted(() => vi.fn<(id: string) => boolean>());
const commands = vi.hoisted(() => ({
  MAIN_CHANNEL_ID: 1,
  assistantStatus: vi.fn(),
  modelServerStatus: vi.fn(),
  startModelServer: vi.fn(),
  stopModelServer: vi.fn(),
  loadServerModel: vi.fn(),
  unloadServerModel: vi.fn(),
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
  listDoneAssistantReminders: vi.fn(),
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
vi.mock("@/lib/modules", async (orig) => ({
  ...(await orig<typeof import("@/lib/modules")>()),
  useModules: () => ({ isActive: isActiveMock }),
}));
vi.mock("@/lib/commands", () => commands);

import { AssistantPanelProvider, useAssistantPanel } from "@/lib/assistantPanel";
import { AssistantDrawer, ASSISTANT_WIDTH_KEY } from "./AssistantDrawer";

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

const BASE_SERVER: ModelServerStatus = {
  programSet: true,
  modelsSet: true,
  modelsName: "models.ini",
  state: "running",
  error: null,
  autostart: true,
  models: [{ id: "Qwen", state: "loaded" }],
  assistantModel: "Qwen",
};

beforeEach(() => {
  localStorage.clear();
  Object.defineProperty(window, "innerWidth", { writable: true, configurable: true, value: 1400 });
  isActiveMock.mockReturnValue(true);
  commands.assistantStatus.mockResolvedValue({
    enabled: true,
    configured: true,
    router: "ready",
    ourModel: "Qwen",
    ourModelLoaded: true,
    otherModel: null,
  });
  commands.modelServerStatus.mockResolvedValue(BASE_SERVER);
  commands.startModelServer.mockResolvedValue({ ...BASE_SERVER, state: "running" });
  commands.stopModelServer.mockResolvedValue({ ...BASE_SERVER, state: "off", models: [] });
  commands.loadServerModel.mockResolvedValue({ ...BASE_SERVER, models: [{ id: "Qwen", state: "loaded" }] });
  commands.unloadServerModel.mockResolvedValue({ ...BASE_SERVER, models: [{ id: "Qwen", state: "unloaded" }] });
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
  commands.listDoneAssistantReminders.mockResolvedValue([]);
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

  it("resizes from the keyboard, saves to localStorage, and resets on double-click", async () => {
    renderDrawer();
    fireEvent.click(screen.getByRole("button", { name: "Open drawer" }));

    const aside = await screen.findByRole("complementary", { name: "Assistant" });
    const handle = screen.getByRole("separator", { name: "Resize assistant" });
    expect(handle.getAttribute("aria-orientation")).toBe("vertical");
    expect(handle.getAttribute("aria-valuemin")).toBe("320");
    expect(handle.getAttribute("aria-valuemax")).toBe("900");
    expect(handle.getAttribute("aria-valuenow")).toBe("420");
    expect(handle.getAttribute("tabindex")).toBe("0");

    fireEvent.keyDown(handle, { key: "ArrowLeft" });
    expect(handle.getAttribute("aria-valuenow")).toBe("440");
    expect(aside.style.width).toBe("440px");
    expect(localStorage.getItem(ASSISTANT_WIDTH_KEY)).toBe("440");

    fireEvent.keyDown(handle, { key: "ArrowRight" });
    expect(handle.getAttribute("aria-valuenow")).toBe("420");

    fireEvent.keyDown(handle, { key: "Home" });
    expect(handle.getAttribute("aria-valuenow")).toBe("320");
    expect(localStorage.getItem(ASSISTANT_WIDTH_KEY)).toBe("320");

    fireEvent.keyDown(handle, { key: "End" });
    expect(handle.getAttribute("aria-valuenow")).toBe("900");
    expect(localStorage.getItem(ASSISTANT_WIDTH_KEY)).toBe("900");

    fireEvent.doubleClick(handle);
    expect(handle.getAttribute("aria-valuenow")).toBe("420");
    expect(localStorage.getItem(ASSISTANT_WIDTH_KEY)).toBe("420");
  });

  it("restores stored width, ignores invalid values, clamps to window limits, and hides handle below 640px", async () => {
    localStorage.setItem(ASSISTANT_WIDTH_KEY, "600");
    renderDrawer();
    fireEvent.click(screen.getByRole("button", { name: "Open drawer" }));
    let aside = await screen.findByRole("complementary", { name: "Assistant" });
    expect(aside.style.width).toBe("600px");
    cleanup();

    // Invalid stored value falls back to default 420.
    localStorage.setItem(ASSISTANT_WIDTH_KEY, "not-a-number");
    renderDrawer();
    fireEvent.click(screen.getByRole("button", { name: "Open drawer" }));
    aside = await screen.findByRole("complementary", { name: "Assistant" });
    expect(aside.style.width).toBe("420px");
    cleanup();

    // Oversized stored value clamps to min(900, 70% of window).
    Object.defineProperty(window, "innerWidth", { writable: true, configurable: true, value: 1000 });
    localStorage.setItem(ASSISTANT_WIDTH_KEY, "950");
    renderDrawer();
    fireEvent.click(screen.getByRole("button", { name: "Open drawer" }));
    aside = await screen.findByRole("complementary", { name: "Assistant" });
    expect(aside.style.width).toBe("700px");

    // Shrinking the window re-clamps width; below 640px hides the handle.
    Object.defineProperty(window, "innerWidth", { writable: true, configurable: true, value: 800 });
    fireEvent(window, new Event("resize"));
    expect(aside.style.width).toBe("560px");

    Object.defineProperty(window, "innerWidth", { writable: true, configurable: true, value: 500 });
    fireEvent(window, new Event("resize"));
    expect(screen.queryByRole("separator", { name: "Resize assistant" })).toBeNull();
    expect(aside.className).toContain("max-w-full");
  });

  it("saves width when pointer drag ends and removes transition while dragging", async () => {
    renderDrawer();
    fireEvent.click(screen.getByRole("button", { name: "Open drawer" }));
    const aside = await screen.findByRole("complementary", { name: "Assistant" });
    const handle = screen.getByRole("separator", { name: "Resize assistant" });

    fireEvent.pointerDown(handle, { button: 0, pointerId: 1, clientX: 800 });
    expect(aside.className).not.toContain("transition-transform");
    fireEvent.pointerMove(handle, { pointerId: 1, clientX: 700 });
    expect(aside.style.width).toBe("520px");
    expect(localStorage.getItem(ASSISTANT_WIDTH_KEY)).toBeNull();

    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 700 });
    expect(aside.className).toContain("transition-transform");
    expect(localStorage.getItem(ASSISTANT_WIDTH_KEY)).toBe("520");
  });

  it("shows header model status and opens a popover with Start, Stop, Load, and Unload", async () => {
    renderDrawer();
    fireEvent.click(screen.getByRole("button", { name: "Open drawer" }));

    const trigger = await screen.findByRole("button", { name: "Qwen" });
    fireEvent.click(trigger);
    fireEvent.click(await screen.findByRole("button", { name: "Unload" }));
    await waitFor(() => expect(commands.unloadServerModel).toHaveBeenCalledWith("Qwen"));

    fireEvent.click(await screen.findByRole("button", { name: "Model not loaded" }));
    fireEvent.click(await screen.findByRole("button", { name: "Stop" }));
    await waitFor(() => expect(commands.stopModelServer).toHaveBeenCalledTimes(1));

    const offTrigger = await screen.findByRole("button", { name: "Server off" });
    fireEvent.click(offTrigger);
    fireEvent.click(await screen.findByRole("button", { name: "Start" }));
    await waitFor(() => expect(commands.startModelServer).toHaveBeenCalledTimes(1));

    cleanup();
    commands.modelServerStatus.mockResolvedValue({
      ...BASE_SERVER,
      state: "running",
      models: [{ id: "Qwen", state: "unloaded" }],
    });
    renderDrawer();
    fireEvent.click(screen.getByRole("button", { name: "Open drawer" }));
    fireEvent.click(await screen.findByRole("button", { name: "Model not loaded" }));
    fireEvent.click(await screen.findByRole("button", { name: "Load" }));
    await waitFor(() => expect(commands.loadServerModel).toHaveBeenCalledWith("Qwen"));

    cleanup();
    commands.modelServerStatus.mockResolvedValue({
      ...BASE_SERVER,
      state: "starting",
      models: [],
    });
    renderDrawer();
    fireEvent.click(screen.getByRole("button", { name: "Open drawer" }));
    expect(await screen.findByRole("button", { name: "Starting…" })).toBeInTheDocument();
  });
});
