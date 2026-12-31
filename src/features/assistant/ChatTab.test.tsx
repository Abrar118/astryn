// @vitest-environment jsdom
import { createRef } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AssistantMessage } from "@/lib/commands";

const isActiveMock = vi.hoisted(() => vi.fn<(id: string) => boolean>());
const openUrlMock = vi.hoisted(() => vi.fn(() => Promise.resolve(undefined)));
const commands = vi.hoisted(() => ({
  assistantStatus: vi.fn(),
  assistantHistory: vi.fn(),
  assistantSend: vi.fn(),
  assistantCancel: vi.fn(),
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
  openUrl: openUrlMock,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => undefined)),
}));
vi.mock("@/lib/modules", () => ({
  useModules: () => ({ isActive: isActiveMock }),
}));
vi.mock("@/lib/commands", () => commands);

import { ChatTab } from "./ChatTab";

type TestChannel = { onmessage?: (chunk: string) => void };

function renderChat() {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const ref = createRef<HTMLTextAreaElement>();
  return render(
    <QueryClientProvider client={qc}>
      <ChatTab inputRef={ref} />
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
  commands.assistantCancel.mockResolvedValue(undefined);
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
    commands.assistantSend.mockImplementation((_text: string, _replace: boolean, ch: TestChannel) => {
      capturedChannel = ch;
      return new Promise<AssistantMessage>((resolve) => {
        resolveSend = resolve;
      });
    });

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
      capturedChannel?.onmessage?.("Part 1 ");
      capturedChannel?.onmessage?.("Part 2");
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

  it("keeps the text in the box on failure and formats server down error", async () => {
    commands.assistantSend.mockRejectedValueOnce("The model server isn't running.");
    renderChat();
    const textarea = (await screen.findByRole("textbox", { name: "Message" })) as HTMLTextAreaElement;

    fireEvent.change(textarea, { target: { value: "What is due?" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));

    expect(
      await screen.findByText("The model server isn't running. Start it with: llm start"),
    ).toBeInTheDocument();
    expect(textarea.value).toBe("What is due?");
    expect(screen.getByRole("button", { name: "Try again" })).toBeInTheDocument();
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
    expect(commands.assistantSend).toHaveBeenNthCalledWith(1, "Check mail", false, expect.anything());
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
      expect(commands.assistantSend).toHaveBeenLastCalledWith("Check mail", true, expect.anything());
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
});
