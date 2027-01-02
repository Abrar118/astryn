// @vitest-environment jsdom
import { createRef } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AssistantChannel, AssistantMessage, ModelServerStatus } from "@/lib/commands";
import type { ChatEvent } from "@/lib/chatActivity";

const isActiveMock = vi.hoisted(() => vi.fn<(id: string) => boolean>());
const openUrlMock = vi.hoisted(() => vi.fn(() => Promise.resolve(undefined)));
const setActiveViewMock = vi.hoisted(() => vi.fn());
const requestSettingsSectionMock = vi.hoisted(() => vi.fn());
const commands = vi.hoisted(() => ({
  MAIN_CHANNEL_ID: 1,
  assistantStatus: vi.fn(),
  modelServerStatus: vi.fn(),
  startModelServer: vi.fn(),
  assistantHistory: vi.fn(),
  assistantSend: vi.fn(),
  assistantCancel: vi.fn(),
  listAssistantChannels: vi.fn(),
  createAssistantChannel: vi.fn(),
  updateAssistantChannel: vi.fn(),
  deleteAssistantChannel: vi.fn(),
  markAssistantChannelRead: vi.fn(),
  errorText: (err: unknown) => (typeof err === "string" ? err : err instanceof Error ? err.message : "Error"),
}));

vi.mock("@/lib/tabs", () => ({
  useOptionalWorkspace: () => ({ setActiveView: setActiveViewMock }),
}));
vi.mock("@/features/settings/settingsSection", () => ({
  requestSettingsSection: requestSettingsSectionMock,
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
  openUrl: openUrlMock,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => undefined)),
}));
vi.mock("@/lib/modules", () => ({
  useModules: () => ({ isActive: isActiveMock }),
}));
vi.mock("@/lib/commands", () => commands);

import { setOpenContext } from "@/features/files/openContext";
import { ChatTab } from "./ChatTab";

type TestChannel = { onmessage?: (event: ChatEvent) => void };

const MAIN_CHANNEL: AssistantChannel = {
  id: 1,
  name: "Main",
  purpose: "",
  lastMessage: null,
  lastRole: null,
  lastAt: null,
  unread: false,
};

const WORK_CHANNEL: AssistantChannel = {
  id: 2,
  name: "Work",
  purpose: "Sprint planning notes",
  lastMessage: null,
  lastRole: null,
  lastAt: null,
  unread: false,
};

function renderChat(visible = true) {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const ref = createRef<HTMLTextAreaElement>();
  const result = render(
    <QueryClientProvider client={qc}>
      <ChatTab inputRef={ref} visible={visible} />
    </QueryClientProvider>,
  );
  return { ...result, qc, ref };
}

const BASE_SERVER: ModelServerStatus = {
  programSet: false,
  modelsSet: false,
  modelsName: null,
  state: "off",
  error: null,
  autostart: true,
  models: [],
  assistantModel: "Qwen",
};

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
  commands.modelServerStatus.mockResolvedValue({
    ...BASE_SERVER,
    programSet: true,
    modelsSet: true,
    modelsName: "models.ini",
    state: "running",
  });
  commands.startModelServer.mockResolvedValue({
    ...BASE_SERVER,
    programSet: true,
    modelsSet: true,
    modelsName: "models.ini",
    state: "running",
  });
  commands.listAssistantChannels.mockResolvedValue([MAIN_CHANNEL, WORK_CHANNEL]);
  commands.assistantHistory.mockResolvedValue([]);
  commands.assistantCancel.mockResolvedValue(undefined);
  commands.markAssistantChannelRead.mockResolvedValue(undefined);
  openUrlMock.mockClear();
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.clearAllMocks();
});

describe("ChatTab", () => {
  it("renders dangerous markdown without active script, javascript link, or img elements", async () => {
    const history: AssistantMessage[] = [
      {
        id: 1,
        role: "assistant",
        content: [
          "Hello <script>alert(1)</script>",
          "[bad](javascript:alert(1))",
          "[mail](mailto:test@example.com)",
          "[safe](https://example.com/page)",
          "![Diagram alt](https://evil.example/track.png)",
        ].join("\n\n"),
        createdAt: "2026-12-30T10:00:00Z",
      },
      {
        id: 2,
        role: "user",
        content: "**not bold** <script>nope()</script>",
        createdAt: "2026-12-30T10:01:00Z",
      },
    ];
    commands.assistantHistory.mockResolvedValue(history);

    const { container } = renderChat();
    await screen.findByText("Diagram alt");

    expect(container.querySelector("script")).toBeNull();
    expect(container.querySelector("img")).toBeNull();
    expect(screen.queryByRole("link", { name: "bad" })).toBeNull();
    expect(screen.queryByRole("link", { name: "mail" })).toBeNull();
    expect(screen.getByText("bad")).toBeInTheDocument();

    const safeLink = screen.getByRole("link", { name: "safe" });
    fireEvent.click(safeLink);
    expect(openUrlMock).toHaveBeenCalledWith("https://example.com/page");

    // User messages stay plain text.
    expect(screen.getByText("**not bold** <script>nope()</script>")).toBeInTheDocument();
  });

  it("batches streamed Channel chunks with requestAnimationFrame, calls Stop -> assistantCancel, and announces Answer ready once", async () => {
    const rafQueue: FrameRequestCallback[] = [];
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => {
      rafQueue.push(cb);
      return rafQueue.length;
    });
    vi.spyOn(window, "cancelAnimationFrame").mockImplementation(() => {
      rafQueue.length = 0;
    });

    let resolveSend: ((msg: AssistantMessage) => void) | null = null;
    let capturedChannel: TestChannel | null = null;
    commands.assistantSend.mockImplementation(
      (_channelId: number, _text: string, _replace: boolean, ch: TestChannel) => {
        capturedChannel = ch;
        return new Promise<AssistantMessage>((resolve) => {
          resolveSend = resolve;
        });
      },
    );

    const { container } = renderChat();
    const textarea = await screen.findByRole("textbox", { name: "Message" });
    const live = container.querySelector('[aria-live="polite"]');
    expect(live).not.toBeNull();
    expect(live?.textContent).toBe("");

    fireEvent.change(textarea, { target: { value: "Summarize today" } });
    fireEvent.keyDown(textarea, { key: "Enter" });

    await waitFor(() => {
      expect(commands.assistantSend).toHaveBeenCalledTimes(1);
    });
    const stopBtn = await screen.findByRole("button", { name: "Stop" });

    act(() => {
      capturedChannel?.onmessage?.({ type: "text", delta: "Part 1 " });
      capturedChannel?.onmessage?.({ type: "text", delta: "Part 2" });
    });
    // Not updated yet until animation frame runs, and live region is still quiet.
    expect(screen.queryByText("Part 1 Part 2")).toBeNull();
    expect(live?.textContent).toBe("");

    act(() => {
      while (rafQueue.length > 0) {
        rafQueue.shift()?.(16);
      }
    });
    expect(screen.getByText("Part 1 Part 2")).toBeInTheDocument();
    expect(live?.textContent).toBe("");

    fireEvent.click(stopBtn);
    expect(commands.assistantCancel).toHaveBeenCalledTimes(1);

    await act(async () => {
      resolveSend?.({
        id: 10,
        role: "assistant",
        content: "Part 1 Part 2",
        createdAt: "2026-12-30T10:02:00Z",
      });
    });
    await waitFor(() => {
      expect(live?.textContent).toBe("Answer ready");
    });
  });

  it("shows an answer's steps live and then folded, with the context use as plain text", async () => {
    const saved: AssistantMessage = {
      id: 10,
      role: "assistant",
      content: "Found it.",
      createdAt: "2026-12-30T10:02:00Z",
      activity: [
        { kind: "thinking", text: "<img src=x> **hmm**" },
        { kind: "tool", name: "search_mail", args: '{"q":"x"}', ok: false, result: "[a](https://e.vil)" },
      ],
      contextUsed: 12_400,
      contextMax: 131_072,
    };
    let resolveSend: ((msg: AssistantMessage) => void) | null = null;
    let capturedChannel: TestChannel | null = null;
    commands.assistantSend.mockImplementation(
      (_channelId: number, _text: string, _replace: boolean, ch: TestChannel) => {
        capturedChannel = ch;
        return new Promise<AssistantMessage>((resolve) => {
          resolveSend = resolve;
        });
      },
    );

    const { container } = renderChat();
    const textarea = await screen.findByRole("textbox", { name: "Message" });
    expect(screen.queryByText(/^Context /)).toBeNull();
    fireEvent.change(textarea, { target: { value: "Find it" } });
    fireEvent.keyDown(textarea, { key: "Enter" });
    await waitFor(() => expect(capturedChannel).not.toBeNull());

    act(() => {
      capturedChannel?.onmessage?.({ type: "thinking", delta: "Let me " });
      capturedChannel?.onmessage?.({ type: "thinking", delta: "look." });
      capturedChannel?.onmessage?.({ type: "tool", id: "a", name: "search_mail", args: '{"q":"x"}' });
      capturedChannel?.onmessage?.({ type: "context", used: 900, max: null });
    });
    expect(await screen.findByText("Let me look.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Thought · 1 tool/ })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: /Search mail Running/ })).toBeInTheDocument();
    expect(screen.getByText("Context 900 tokens")).toBeInTheDocument();

    act(() => {
      capturedChannel?.onmessage?.({ type: "toolResult", id: "a", ok: true, result: "one mail" });
    });
    const row = await screen.findByRole("button", { name: /Search mail Done/ });
    fireEvent.click(row);
    expect(screen.getByText("one mail")).toBeInTheDocument();

    commands.assistantHistory.mockResolvedValue([saved]);
    await act(async () => {
      resolveSend?.(saved);
    });

    const summary = await screen.findByRole("button", { name: /Thought · 1 tool/ });
    expect(summary).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByText("<img src=x> **hmm**")).toBeNull();
    expect(screen.getByText("Context 12.4k of 131k · 9%")).toBeInTheDocument();

    fireEvent.click(summary);
    fireEvent.click(screen.getByRole("button", { name: /Search mail Failed/ }));
    expect(screen.getByText("<img src=x> **hmm**")).toBeInTheDocument();
    expect(screen.getByText("[a](https://e.vil)")).toBeInTheDocument();
    expect(container.querySelector(".activity img, .activity a")).toBeNull();
  });

  it("saves the open file first and sends it with the message", async () => {
    const order: string[] = [];
    const save = vi.fn(async () => void order.push("save"));
    commands.assistantSend.mockImplementation(async () => {
      order.push("send");
      return { id: 11, role: "assistant", content: "Done.", createdAt: "2027-01-02T10:00:00Z" };
    });
    setOpenContext({ folderId: 3, path: "a.md", selection: "one line", save });
    renderChat();
    expect(await screen.findByText("About a.md (highlighted text)")).toBeInTheDocument();

    fireEvent.change(screen.getByRole("textbox", { name: "Message" }), { target: { value: "Shorten it" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));

    await waitFor(() => expect(order).toEqual(["save", "send"]));
    expect(commands.assistantSend).toHaveBeenCalledWith(1, "Shorten it", false, expect.anything(), {
      folderId: 3,
      path: "a.md",
      selection: "one line",
    });
    setOpenContext(null);
  });

  it("keeps the text in the box on failure and offers to set up or start the server", async () => {
    commands.modelServerStatus.mockResolvedValue(BASE_SERVER);
    commands.assistantSend.mockRejectedValueOnce("The model server isn't running.");
    renderChat();
    const textarea = (await screen.findByRole("textbox", { name: "Message" })) as HTMLTextAreaElement;

    fireEvent.change(textarea, { target: { value: "What is due?" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));

    expect(await screen.findByText("The model server isn't running.")).toBeInTheDocument();
    expect(textarea.value).toBe("What is due?");
    fireEvent.click(screen.getByRole("button", { name: "Set up the model server" }));
    expect(requestSettingsSectionMock).toHaveBeenCalledWith("ai");
    expect(setActiveViewMock).toHaveBeenCalledWith("settings");
  });

  it("starts the model server and sends the message again when set up", async () => {
    commands.modelServerStatus.mockResolvedValue({
      ...BASE_SERVER,
      programSet: true,
      modelsSet: true,
      modelsName: "models.ini",
      state: "off",
    });
    commands.assistantSend
      .mockRejectedValueOnce("The model server isn't running.")
      .mockResolvedValueOnce({
        id: 11,
        role: "assistant",
        content: "Here you go.",
        createdAt: "2026-12-30T10:05:00Z",
      });

    renderChat();
    const textarea = (await screen.findByRole("textbox", { name: "Message" })) as HTMLTextAreaElement;

    fireEvent.change(textarea, { target: { value: "What is due?" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));

    const startBtn = await screen.findByRole("button", { name: "Start the model server" });
    fireEvent.click(startBtn);

    await waitFor(() => {
      expect(commands.startModelServer).toHaveBeenCalledTimes(1);
      expect(commands.assistantSend).toHaveBeenCalledTimes(2);
    });
    expect(commands.assistantSend).toHaveBeenLastCalledWith(1, "What is due?", false, expect.anything(), null);
  });

  it("asks before replacing another loaded model and sends replace=true only after clicking Replace", async () => {
    commands.assistantSend
      .mockRejectedValueOnce("Another model is loaded: llama-3")
      .mockRejectedValueOnce("Another model is loaded: llama-3")
      .mockResolvedValueOnce({
        id: 3,
        role: "assistant",
        content: "Done.",
        createdAt: "2026-12-30T10:06:00Z",
      });

    renderChat();
    const textarea = (await screen.findByRole("textbox", { name: "Message" })) as HTMLTextAreaElement;

    fireEvent.change(textarea, { target: { value: "Check mail" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));

    expect(await screen.findByText("llama-3 is loaded. Replace it with Qwen?")).toBeInTheDocument();
    expect(commands.assistantSend).toHaveBeenCalledTimes(1);
    expect(commands.assistantSend).toHaveBeenNthCalledWith(1, 1, "Check mail", false, expect.anything(), null);
    expect(textarea.value).toBe("Check mail");

    // Cancel keeps the text and does not retry.
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(commands.assistantSend).toHaveBeenCalledTimes(1);
    expect(textarea.value).toBe("Check mail");

    // Trigger again and click Replace.
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    const replaceBtn = await screen.findByRole("button", { name: "Replace" });
    fireEvent.click(replaceBtn);

    await waitFor(() => {
      expect(commands.assistantSend).toHaveBeenLastCalledWith(1, "Check mail", true, expect.anything(), null);
    });
  });

  it("ignores Enter during IME composition and Shift+Enter, and rejects over 8,000 characters", async () => {
    renderChat();
    const textarea = await screen.findByRole("textbox", { name: "Message" });

    fireEvent.change(textarea, { target: { value: "Hello" } });
    fireEvent.keyDown(textarea, { key: "Enter", isComposing: true });
    fireEvent.keyDown(textarea, { key: "Enter", shiftKey: true });
    expect(commands.assistantSend).not.toHaveBeenCalled();

    fireEvent.change(textarea, { target: { value: "x".repeat(8_001) } });
    expect(screen.getByRole("button", { name: "Send" })).toBeDisabled();
    fireEvent.keyDown(textarea, { key: "Enter" });
    expect(commands.assistantSend).not.toHaveBeenCalled();
  });

  it("sends with the selected channel id and shows purpose or fallback empty text", async () => {
    commands.assistantSend.mockResolvedValue({
      id: 21,
      role: "assistant",
      content: "Noted.",
      createdAt: "2026-12-30T10:10:00Z",
    });
    const emptyNoPurpose: AssistantChannel = {
      id: 3,
      name: "Random",
      purpose: "",
      lastMessage: null,
      lastRole: null,
      lastAt: null,
      unread: false,
    };
    commands.listAssistantChannels.mockResolvedValue([MAIN_CHANNEL, WORK_CHANNEL, emptyNoPurpose]);

    renderChat();
    expect(
      await screen.findByText("Ask about your tasks, mail, meetings, or reminders."),
    ).toBeInTheDocument();

    fireEvent.click(await screen.findByRole("button", { name: "Main" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Work" }));

    expect(await screen.findByText("Sprint planning notes")).toBeInTheDocument();
    const textarea = screen.getByRole("textbox", { name: "Message" });
    fireEvent.change(textarea, { target: { value: "Plan sprint" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));

    await waitFor(() => {
      expect(commands.assistantSend).toHaveBeenCalledWith(2, "Plan sprint", false, expect.anything(), null);
    });

    fireEvent.click(screen.getByRole("button", { name: "Work" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Random" }));
    expect(await screen.findByText("Nothing here yet.")).toBeInTheDocument();
  });

  it("shows a running answer only in its own channel and keeps Stop available elsewhere", async () => {
    let resolveSend: ((msg: AssistantMessage) => void) | null = null;
    commands.assistantSend.mockImplementation(
      () =>
        new Promise<AssistantMessage>((resolve) => {
          resolveSend = resolve;
        }),
    );

    renderChat();
    const textarea = await screen.findByRole("textbox", { name: "Message" });
    fireEvent.change(textarea, { target: { value: "Running question" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));

    expect(await screen.findByText("Running question")).toBeInTheDocument();
    expect(screen.getByText("Thinking…")).toBeInTheDocument();

    // Switch to Work while Main is answering.
    fireEvent.click(await screen.findByRole("button", { name: "Main" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Work" }));

    expect(await screen.findByText('Answering in “Main”…')).toBeInTheDocument();
    expect(screen.queryByText("Running question")).toBeNull();
    expect(screen.queryByText("Thinking…")).toBeNull();

    const workInput = screen.getByRole("textbox", { name: "Message" });
    fireEvent.change(workInput, { target: { value: "Draft in Work" } });
    expect(screen.getByRole("button", { name: "Send" })).toBeDisabled();

    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    expect(commands.assistantCancel).toHaveBeenCalledTimes(1);

    // Switch back to Main: live question and Thinking… are still there.
    fireEvent.click(screen.getByRole("button", { name: "Work" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Main" }));
    expect(await screen.findByText("Running question")).toBeInTheDocument();
    expect(screen.getByText("Thinking…")).toBeInTheDocument();

    await act(async () => {
      resolveSend?.({
        id: 10,
        role: "assistant",
        content: "Done.",
        createdAt: "2026-12-30T10:12:00Z",
      });
    });
  });

  it("keeps draft text separately per channel", async () => {
    renderChat();
    const textarea = (await screen.findByRole("textbox", { name: "Message" })) as HTMLTextAreaElement;

    fireEvent.change(textarea, { target: { value: "Main draft" } });

    fireEvent.click(await screen.findByRole("button", { name: "Main" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Work" }));
    await waitFor(() => {
      expect(textarea.value).toBe("");
    });

    fireEvent.change(textarea, { target: { value: "Work draft" } });

    fireEvent.click(screen.getByRole("button", { name: "Work" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Main" }));
    await waitFor(() => {
      expect(textarea.value).toBe("Main draft");
    });

    fireEvent.click(screen.getByRole("button", { name: "Main" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Work" }));
    await waitFor(() => {
      expect(textarea.value).toBe("Work draft");
    });
  });

  it("marks an unread channel read only while visible and avoids looping", async () => {
    let channels: AssistantChannel[] = [
      { ...MAIN_CHANNEL, unread: true },
      WORK_CHANNEL,
    ];
    commands.listAssistantChannels.mockImplementation(async () => channels);

    const { rerender, qc, ref } = renderChat(false);
    await waitFor(() => {
      expect(commands.listAssistantChannels).toHaveBeenCalled();
    });
    expect(commands.markAssistantChannelRead).not.toHaveBeenCalled();

    // Becoming visible marks Main read once and invalidates channels (call #2).
    rerender(
      <QueryClientProvider client={qc}>
        <ChatTab inputRef={ref} visible />
      </QueryClientProvider>,
    );
    await waitFor(() => {
      expect(commands.markAssistantChannelRead).toHaveBeenCalledTimes(1);
    });
    expect(commands.markAssistantChannelRead).toHaveBeenCalledWith(1);
    await waitFor(() => {
      expect(commands.listAssistantChannels).toHaveBeenCalledTimes(2);
    });

    // Rerendering while still unread must not retry in a loop.
    rerender(
      <QueryClientProvider client={qc}>
        <ChatTab inputRef={ref} visible={false} />
      </QueryClientProvider>,
    );
    rerender(
      <QueryClientProvider client={qc}>
        <ChatTab inputRef={ref} visible />
      </QueryClientProvider>,
    );
    await act(async () => {
      await Promise.resolve();
    });
    expect(commands.markAssistantChannelRead).toHaveBeenCalledTimes(1);

    // Once backend clears unread and it later flips back to true, mark read again.
    channels = [{ ...MAIN_CHANNEL, unread: false }, WORK_CHANNEL];
    await act(async () => {
      await qc.invalidateQueries({ queryKey: ["assistant", "channels"] });
    });
    await waitFor(() => {
      expect(commands.listAssistantChannels).toHaveBeenCalledTimes(3);
    });

    channels = [{ ...MAIN_CHANNEL, unread: true }, WORK_CHANNEL];
    await act(async () => {
      await qc.invalidateQueries({ queryKey: ["assistant", "channels"] });
    });
    await waitFor(() => {
      expect(commands.markAssistantChannelRead).toHaveBeenCalledTimes(2);
    });
  });

  it("keeps the error and Try again scoped to the channel it failed in", async () => {
    commands.assistantSend.mockRejectedValueOnce("Temporary error");
    renderChat();

    const textarea = await screen.findByRole("textbox", { name: "Message" });
    fireEvent.change(textarea, { target: { value: "Retry me" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));

    expect(await screen.findByText("Temporary error")).toBeInTheDocument();

    fireEvent.click(await screen.findByRole("button", { name: "Main" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Work" }));
    expect(screen.queryByText("Temporary error")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Work" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Main" }));
    expect(await screen.findByText("Temporary error")).toBeInTheDocument();

    commands.assistantSend.mockResolvedValueOnce({
      id: 30,
      role: "assistant",
      content: "Ok.",
      createdAt: "2026-12-30T10:20:00Z",
    });
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => {
      expect(commands.assistantSend).toHaveBeenLastCalledWith(1, "Retry me", false, expect.anything(), null);
    });
  });
});
