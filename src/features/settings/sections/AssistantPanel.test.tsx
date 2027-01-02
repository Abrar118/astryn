// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AssistantSettings, AssistantStatus, ModelServerStatus } from "@/lib/commands";

const isActiveMock = vi.hoisted(() => vi.fn<(id: string) => boolean>());
const toastError = vi.hoisted(() => vi.fn());
const toastSuccess = vi.hoisted(() => vi.fn());
const commands = vi.hoisted(() => ({
  assistantStatus: vi.fn(),
  modelServerStatus: vi.fn(),
  startModelServer: vi.fn(),
  getAssistantSettings: vi.fn(),
  setAssistantSettings: vi.fn(),
  listAttention: vi.fn(),
  getAssistantBrief: vi.fn(),
  listAssistantApprovals: vi.fn(),
  listAssistantReminders: vi.fn(),
  listAssistantMemories: vi.fn(),
  getKnowledgeStatus: vi.fn(),
  chooseKnowledgeFolder: vi.fn(),
  clearKnowledgeFolder: vi.fn(),
  assistantHistory: vi.fn(),
  getLabelStats: vi.fn(),
  deleteAssistantMemory: vi.fn(),
  assistantClearHistory: vi.fn(),
  errorText: String,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => undefined)),
}));
vi.mock("@/lib/modules", () => ({
  useModules: () => ({ isActive: isActiveMock }),
}));
vi.mock("goey-toast", () => ({
  gooeyToast: { error: toastError, success: toastSuccess },
}));
vi.mock("@/lib/commands", () => commands);

import { ASSISTANT_KEYS } from "@/lib/assistantQueries";
import { AssistantPanel } from "./AssistantPanel";

const baseStatus: AssistantStatus = {
  enabled: true,
  configured: true,
  router: "ready",
  ourModel: "qwen4-35b-a3b",
  ourModelLoaded: true,
  otherModel: null,
};

const baseSettings: AssistantSettings = {
  enabled: true,
  briefTimes: [],
  idleMinutes: 5,
  calendarWrite: false,
  gmailWrite: false, chatWrite: false,
  checkMinutes: 0,
};

function renderPanel() {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={qc}>
      <AssistantPanel />
    </QueryClientProvider>,
  );
}

const baseServerStatus: ModelServerStatus = {
  programSet: false,
  modelsSet: false,
  modelsName: null,
  state: "off",
  error: null,
  autostart: true,
  models: [],
  assistantModel: "qwen4-35b-a3b",
};

beforeEach(() => {
  isActiveMock.mockReturnValue(true);
  commands.assistantStatus.mockResolvedValue(baseStatus);
  commands.modelServerStatus.mockResolvedValue(baseServerStatus);
  commands.startModelServer.mockResolvedValue({ ...baseServerStatus, programSet: true, modelsSet: true, state: "running" });
  commands.getAssistantSettings.mockResolvedValue(baseSettings);
  commands.setAssistantSettings.mockImplementation((settings: AssistantSettings) =>
    Promise.resolve(settings),
  );
  commands.listAssistantMemories.mockResolvedValue([]);
  commands.getKnowledgeStatus.mockResolvedValue({
    dataDir: null,
    available: false,
    pages: 0,
    skills: [],
  });
  commands.chooseKnowledgeFolder.mockResolvedValue(null);
  commands.clearKnowledgeFolder.mockResolvedValue(undefined);
  commands.getLabelStats.mockResolvedValue({
    labelled: 0,
    missedUrgent: 0,
    falseAlarms: 0,
    unscored: 0,
  });
  commands.deleteAssistantMemory.mockResolvedValue(undefined);
  commands.assistantClearHistory.mockResolvedValue(undefined);
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.clearAllMocks();
});

describe("AssistantPanel", () => {
  it("renders nothing and calls no assistant command while the llm module is off", async () => {
    isActiveMock.mockReturnValue(false);
    const { container } = renderPanel();

    await Promise.resolve();
    expect(container.firstChild).toBeNull();
    expect(commands.assistantStatus).not.toHaveBeenCalled();
    expect(commands.getAssistantSettings).not.toHaveBeenCalled();
    expect(commands.getKnowledgeStatus).not.toHaveBeenCalled();
    expect(commands.listAssistantMemories).not.toHaveBeenCalled();
    expect(commands.getLabelStats).not.toHaveBeenCalled();
  });

  it.each<[string, AssistantStatus, string, string | undefined]>([
    [
      "not llama.cpp",
      { ...baseStatus, configured: false, enabled: false, router: "off" },
      "Set up the model on this computer to use the assistant",
      undefined,
    ],
    [
      "disabled",
      { ...baseStatus, enabled: false, router: "off" },
      "The assistant is off",
      undefined,
    ],
    [
      "down",
      { ...baseStatus, router: "down", ourModelLoaded: false },
      "The model server isn't running",
      "Choose llama-server in Model server above",
    ],
    [
      "unauthorized",
      { ...baseStatus, router: "unauthorized", ourModelLoaded: false },
      "The model server rejected the key",
      undefined,
    ],
    [
      "ready and loaded",
      { ...baseStatus, router: "ready", ourModel: "qwen4-35b-a3b", ourModelLoaded: true },
      "Ready",
      "qwen4-35b-a3b",
    ],
    [
      "ready, not loaded",
      { ...baseStatus, router: "ready", ourModel: "qwen4-35b-a3b", ourModelLoaded: false },
      "Ready, model not loaded",
      "qwen4-35b-a3b",
    ],
    [
      "other model",
      {
        ...baseStatus,
        router: "ready",
        ourModel: "qwen4-35b-a3b",
        ourModelLoaded: false,
        otherModel: "other-model",
      },
      "Another model is loaded",
      "other-model",
    ],
  ])("shows the readout for %s", async (_name, status, expectedText, expectedDetail) => {
    commands.assistantStatus.mockResolvedValue(status);
    renderPanel();

    const readout = await screen.findByRole("status");
    expect(readout).toHaveTextContent(expectedText);
    if (expectedDetail) {
      expect(screen.getByText(expectedDetail)).toBeInTheDocument();
    }
    const toggle = screen.getByRole("switch", { name: "Turn on the assistant" });
    if (!status.configured) {
      expect(toggle).toBeDisabled();
    }
  });

  it("shows a Start button when the model server is down and set up", async () => {
    commands.assistantStatus.mockResolvedValue({ ...baseStatus, router: "down", ourModelLoaded: false });
    commands.modelServerStatus.mockResolvedValue({
      ...baseServerStatus,
      programSet: true,
      modelsSet: true,
      modelsName: "models.ini",
    });
    renderPanel();

    const startBtn = await screen.findByRole("button", { name: "Start" });
    expect(screen.queryByText("Choose llama-server in Model server above")).toBeNull();
    fireEvent.click(startBtn);
    await waitFor(() => {
      expect(commands.startModelServer).toHaveBeenCalledTimes(1);
    });
  });

  it("calls setAssistantSettings once with the other values unchanged when turned on", async () => {
    const initial: AssistantSettings = {
      enabled: false,
      briefTimes: ["08:30", "17:00"],
      idleMinutes: 15,
      calendarWrite: false,
      gmailWrite: false, chatWrite: false,
      checkMinutes: 0,
    };
    commands.assistantStatus.mockResolvedValue({ ...baseStatus, enabled: false, router: "off" });
    commands.getAssistantSettings.mockResolvedValue(initial);
    commands.setAssistantSettings.mockResolvedValue({ ...initial, enabled: true });

    renderPanel();

    const toggle = await screen.findByRole("switch", { name: "Turn on the assistant" });
    expect(toggle).not.toBeChecked();
    fireEvent.click(toggle);

    await waitFor(() => {
      expect(commands.setAssistantSettings).toHaveBeenCalledTimes(1);
    });
    expect(commands.setAssistantSettings).toHaveBeenCalledWith({
      enabled: true,
      briefTimes: ["08:30", "17:00"],
      idleMinutes: 15,
      calendarWrite: false,
      gmailWrite: false, chatWrite: false,
      checkMinutes: 0,
    });
  });

  it("toggles May create calendar events and keeps other settings unchanged", async () => {
    const initial: AssistantSettings = {
      enabled: true,
      briefTimes: ["08:30"],
      idleMinutes: 10,
      calendarWrite: false,
      gmailWrite: false, chatWrite: false,
      checkMinutes: 0,
    };
    commands.getAssistantSettings.mockResolvedValue(initial);
    commands.setAssistantSettings.mockResolvedValue({ ...initial, calendarWrite: true });

    renderPanel();

    const toggle = await screen.findByRole("switch", { name: "May create calendar events" });
    expect(toggle).not.toBeChecked();
    expect(
      screen.getByText("Asks you each time. Calendar accounts must be reconnected once."),
    ).toBeInTheDocument();
    fireEvent.click(toggle);

    await waitFor(() => {
      expect(commands.setAssistantSettings).toHaveBeenCalledWith({
        enabled: true,
        briefTimes: ["08:30"],
        idleMinutes: 10,
        calendarWrite: true,
        gmailWrite: false, chatWrite: false,
        checkMinutes: 0,
      });
    });
  });

  it("can still be turned off after the provider changed", async () => {
    commands.assistantStatus.mockResolvedValue({ ...baseStatus, configured: false, enabled: true, router: "off" });
    renderPanel();
    const toggle = await screen.findByRole("switch", { name: "Turn on the assistant" });
    expect(toggle).toBeEnabled();
    fireEvent.click(toggle);
    expect(commands.setAssistantSettings).toHaveBeenCalledWith({ ...baseSettings, enabled: false });
  });

  it("shows a toast error when toggling the switch fails", async () => {
    commands.assistantStatus.mockResolvedValue({ ...baseStatus, enabled: false, router: "off" });
    commands.setAssistantSettings.mockRejectedValueOnce("Save failed");

    renderPanel();

    const toggle = await screen.findByRole("switch", { name: "Turn on the assistant" });
    fireEvent.click(toggle);

    await waitFor(() => {
      expect(toastError).toHaveBeenCalledWith("Couldn't update the assistant", {
        description: "Save failed",
      });
    });
  });

  it("adds 09:00 brief times up to 4, refuses duplicates and empty values, and saves valid ones", async () => {
    renderPanel();

    expect(await screen.findByText("No daily brief")).toBeInTheDocument();
    const addButton = screen.getByRole("button", { name: "Add a time" });
    fireEvent.click(addButton);

    const first = screen.getByLabelText("Brief time 1") as HTMLInputElement;
    expect(first.value).toBe("09:00");

    fireEvent.click(addButton);
    const second = screen.getByLabelText("Brief time 2") as HTMLInputElement;
    expect(second.value).toBe("09:00");

    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(screen.getByRole("alert")).toHaveTextContent(/duplicate/i);
    expect(commands.setAssistantSettings).not.toHaveBeenCalled();

    fireEvent.change(second, { target: { value: "" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(screen.getByRole("alert")).toHaveTextContent(/time/i);
    expect(commands.setAssistantSettings).not.toHaveBeenCalled();

    fireEvent.change(second, { target: { value: "18:00" } });
    fireEvent.click(addButton);
    fireEvent.click(addButton);
    expect(addButton).toBeDisabled();

    fireEvent.click(screen.getByRole("button", { name: "Remove brief time 4" }));
    fireEvent.click(screen.getByRole("button", { name: "Remove brief time 3" }));

    fireEvent.change(screen.getByLabelText("Check new mail and messages"), { target: { value: "30" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => {
      expect(commands.setAssistantSettings).toHaveBeenCalledWith({
        enabled: true,
        briefTimes: ["09:00", "18:00"],
        idleMinutes: 5,
        calendarWrite: false,
        gmailWrite: false, chatWrite: false,
        checkMinutes: 30,
      });
    });
  });

  it("hides ranking numbers until at least one item is labelled", async () => {
    renderPanel();
    expect(await screen.findByText(/on Today/i)).toBeInTheDocument();
    expect(screen.queryByText("Urgent items missed")).not.toBeInTheDocument();
    cleanup();

    commands.getLabelStats.mockResolvedValue({
      labelled: 5,
      missedUrgent: 1,
      falseAlarms: 2,
      unscored: 1,
    });
    renderPanel();
    expect(await screen.findByText("Labelled")).toBeInTheDocument();
    expect(screen.getByText("Urgent items missed")).toBeInTheDocument();
    expect(screen.getByText("False alarms")).toBeInTheDocument();
    expect(screen.getByText("Not scored")).toBeInTheDocument();
    expect(screen.getByText("5")).toBeInTheDocument();
    expect(screen.getByText("2")).toBeInTheDocument();
  });

  it("deletes memories and requires two clicks to clear all chats", async () => {
    commands.listAssistantMemories.mockResolvedValue([
      { id: 7, text: "Keep briefs short", createdAt: "2026-12-30T10:00:00Z" },
    ]);
    const qc = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const invalidateSpy = vi.spyOn(qc, "invalidateQueries");
    render(
      <QueryClientProvider client={qc}>
        <AssistantPanel />
      </QueryClientProvider>,
    );

    const deleteBtn = await screen.findByRole("button", {
      name: "Delete memory: Keep briefs short",
    });
    fireEvent.click(deleteBtn);
    await waitFor(() => {
      expect(commands.deleteAssistantMemory).toHaveBeenCalledWith(7);
    });

    const clearBtn = screen.getByRole("button", { name: "Clear all chats" });
    await waitFor(() => {
      expect(clearBtn).toBeEnabled();
    });
    fireEvent.click(clearBtn);
    expect(screen.getByRole("button", { name: "Clear all chats?" })).toBeInTheDocument();
    expect(commands.assistantClearHistory).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Clear all chats?" }));
    await waitFor(() => {
      expect(commands.assistantClearHistory).toHaveBeenCalledTimes(1);
    });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ASSISTANT_KEYS.history });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ASSISTANT_KEYS.channels });
    expect(toastSuccess).toHaveBeenCalledWith("Chats cleared");
    expect(screen.getByRole("button", { name: "Clear all chats" })).toBeInTheDocument();
  });

  it("resets Clear all chats confirmation after 4 seconds", async () => {
    renderPanel();
    const clearBtn = await screen.findByRole("button", { name: "Clear all chats" });

    vi.useFakeTimers();
    fireEvent.click(clearBtn);
    expect(screen.getByRole("button", { name: "Clear all chats?" })).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(4000);
    });
    expect(screen.getByRole("button", { name: "Clear all chats" })).toBeInTheDocument();
    expect(commands.assistantClearHistory).not.toHaveBeenCalled();
  });

  it("shows Knowledge folder directly above Memory and handles all three folder states", async () => {
    renderPanel();

    const knowledgeHeading = await screen.findByRole("heading", { name: "Knowledge folder" });
    const memoryHeading = screen.getByRole("heading", { name: "Memory" });
    expect(
      knowledgeHeading.compareDocumentPosition(memoryHeading) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(
      screen.getByText(
        "Pages the assistant can search and, with your OK, write. They are plain Markdown files you can open and edit.",
      ),
    ).toBeInTheDocument();

    // No folder: Choose folder button; cancelling picker changes nothing.
    const chooseBtn = await screen.findByRole("button", { name: "Choose folder" });
    commands.chooseKnowledgeFolder.mockResolvedValueOnce(null);
    fireEvent.click(chooseBtn);
    await waitFor(() => {
      expect(commands.chooseKnowledgeFolder).toHaveBeenCalledTimes(1);
    });
    expect(screen.getByRole("button", { name: "Choose folder" })).toBeInTheDocument();

    // Choosing a folder updates to available state (1 page singular).
    commands.chooseKnowledgeFolder.mockResolvedValueOnce({
      dataDir: "/notes/knowledge-base",
      available: true,
      pages: 1,
      skills: [],
    });
    fireEvent.click(screen.getByRole("button", { name: "Choose folder" }));
    expect(await screen.findByText("/notes/knowledge-base")).toBeInTheDocument();
    expect(screen.getByText("1 page")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Change" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Stop using" })).toBeInTheDocument();

    // Stop using removes folder and shows success toast.
    fireEvent.click(screen.getByRole("button", { name: "Stop using" }));
    await waitFor(() => {
      expect(commands.clearKnowledgeFolder).toHaveBeenCalledTimes(1);
    });
    expect(toastSuccess).toHaveBeenCalledWith(
      "Folder removed from Astryn. Your files are still there.",
    );
    expect(await screen.findByRole("button", { name: "Choose folder" })).toBeInTheDocument();
    cleanup();

    // Plural page count.
    commands.getKnowledgeStatus.mockResolvedValue({
      dataDir: "/notes/team",
      available: true,
      pages: 12,
      skills: [],
    });
    renderPanel();
    expect(await screen.findByText("/notes/team")).toBeInTheDocument();
    expect(screen.getByText("12 pages")).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Skills" })).toBeNull();
    cleanup();

    // Unavailable folder state.
    commands.getKnowledgeStatus.mockResolvedValue({
      dataDir: "/Volumes/OfflineDrive/notes",
      available: false,
      pages: 0,
      skills: [],
    });
    renderPanel();
    expect(await screen.findByText("/Volumes/OfflineDrive/notes")).toBeInTheDocument();
    expect(
      screen.getByText("This folder isn't available. Check that its drive is connected."),
    ).toBeInTheDocument();
    expect(screen.queryByText("0 pages")).toBeNull();
    expect(screen.getByRole("button", { name: "Change" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Stop using" })).toBeInTheDocument();
  });

  it("lists skills inside Knowledge folder when available and non-empty", async () => {
    commands.getKnowledgeStatus.mockResolvedValue({
      dataDir: "/notes/team",
      available: true,
      pages: 2,
      skills: [
        { name: "plan-my-day", description: "Plan today with up to 3 priorities." },
        { name: "weekly-report", description: "Draft a factual weekly report." },
      ],
    });
    renderPanel();

    expect(await screen.findByRole("heading", { name: "Skills" })).toBeInTheDocument();
    expect(screen.getByText("plan-my-day")).toBeInTheDocument();
    expect(screen.getByText(/Plan today with up to 3 priorities\./)).toBeInTheDocument();
    expect(screen.getByText("weekly-report")).toBeInTheDocument();
    expect(screen.getByText(/Draft a factual weekly report\./)).toBeInTheDocument();
    expect(
      screen.getByText(
        "Each skill is a file in the Skills folder. Open it to edit it, or ask the assistant to change it.",
      ),
    ).toBeInTheDocument();
  });

  it("disables Knowledge folder buttons while busy and shows toast on errors", async () => {
    commands.getKnowledgeStatus.mockResolvedValue({
      dataDir: "/notes/team",
      available: true,
      pages: 3,
      skills: [],
    });
    let rejectChoose: ((err: string) => void) | null = null;
    commands.chooseKnowledgeFolder.mockImplementationOnce(
      () =>
        new Promise((_resolve, reject) => {
          rejectChoose = reject;
        }),
    );

    renderPanel();
    const changeBtn = await screen.findByRole("button", { name: "Change" });
    const stopBtn = screen.getByRole("button", { name: "Stop using" });

    fireEvent.click(changeBtn);
    expect(changeBtn).toBeDisabled();
    expect(stopBtn).toBeDisabled();

    await act(async () => {
      rejectChoose?.("Folder picker failed");
    });

    await waitFor(() => {
      expect(toastError).toHaveBeenCalledWith("Couldn't choose the knowledge folder", {
        description: "Folder picker failed",
      });
    });
    expect(changeBtn).toBeEnabled();
    expect(stopBtn).toBeEnabled();

    commands.clearKnowledgeFolder.mockRejectedValueOnce("Could not clear");
    fireEvent.click(stopBtn);
    await waitFor(() => {
      expect(toastError).toHaveBeenCalledWith("Couldn't stop using the knowledge folder", {
        description: "Could not clear",
      });
    });
  });
});
