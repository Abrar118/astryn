// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Conversation, type ActiveStream } from "./Conversation";
import type { ChannelView, MessageRow } from "./api";

const renderCounter = vi.hoisted(() => ({ dayKeyCalls: 0 }));

vi.mock("./events", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./events")>();
  return {
    ...actual,
    dhakaDayKey: (...args: Parameters<typeof actual.dhakaDayKey>) => {
      renderCounter.dayKeyCalls += 1;
      return actual.dhakaDayKey(...args);
    },
  };
});

function jsonResponse(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

const MAIN_CHANNEL: ChannelView = {
  id: 1,
  name: "Main",
  purpose: "Daily brief",
  lastMessage: null,
  lastRole: null,
  lastAt: null,
  unread: false,
};

const WORK_CHANNEL: ChannelView = {
  id: 2,
  name: "Work",
  purpose: "Tickets and PRs",
  lastMessage: null,
  lastRole: null,
  lastAt: null,
  unread: true,
};

describe("Conversation", () => {
  const fetchMock = vi.fn<typeof fetch>();

  beforeEach(() => {
    fetchMock.mockReset();
    vi.stubGlobal("fetch", fetchMock);
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      value: "visible",
    });
  });

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });

  it("formats an answer, opens only web links and keeps HTML as text", async () => {
    fetchMock.mockResolvedValueOnce(jsonResponse(200, { ok: true }));
    const raw =
      "<script>alert(1)</script>\n\n**bold** [link](https://example.com) [bad](javascript:alert(1)) ![pic](https://e.com/x.png)";
    const messages: MessageRow[] = [
      { id: 1, role: "assistant", content: raw, createdAt: "2026-12-30T03:00:00Z" },
    ];

    const { container } = render(
      <Conversation
        channel={WORK_CHANNEL}
        channels={[MAIN_CHANNEL, WORK_CHANNEL]}
        messages={messages}
        loading={false}
        loadError={null}
        draft=""
        streaming={null}
        onDraftChange={vi.fn()}
        onBack={vi.fn()}
        onOpenChannel={vi.fn()}
        onChannelUpdated={vi.fn()}
        onChannelDeleted={vi.fn()}
        onChannelRead={vi.fn()}
        onMessageSent={vi.fn()}
        onStopRequested={vi.fn()}
        onSignedOut={vi.fn()}
      />,
    );

    expect(container.querySelector("script")).toBeNull();
    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector("strong")?.textContent).toBe("bold");
    const links = [...container.querySelectorAll(".msg.it a")];
    expect(links.map((a) => a.getAttribute("href"))).toEqual(["https://example.com"]);
    expect(container.querySelector(".msg.it")?.textContent).toContain("<script>alert(1)</script>");
    await waitFor(() => {
      expect(fetchMock).toHaveBeenCalledWith("/api/channels/2/read", expect.anything());
    });
  });

  it("does not display another channel's stream text and says it in plain words", () => {
    fetchMock.mockResolvedValueOnce(jsonResponse(200, { ok: true }));

    render(
      <Conversation
        channel={WORK_CHANNEL}
        channels={[MAIN_CHANNEL, WORK_CHANNEL]}
        messages={[]}
        loading={false}
        loadError={null}
        draft=""
        streaming={{ channelId: 1, text: "SECRET_FROM_MAIN" }}
        onDraftChange={vi.fn()}
        onBack={vi.fn()}
        onOpenChannel={vi.fn()}
        onChannelUpdated={vi.fn()}
        onChannelDeleted={vi.fn()}
        onChannelRead={vi.fn()}
        onMessageSent={vi.fn()}
        onStopRequested={vi.fn()}
        onSignedOut={vi.fn()}
      />,
    );

    expect(screen.queryByText(/SECRET_FROM_MAIN/)).not.toBeInTheDocument();
    expect(screen.getByRole("status")).toHaveTextContent(
      "Astryn is answering in Main. Wait for it to finish.",
    );
  });

  it("Main has Edit (name fixed, purpose editable) and no Delete option", async () => {
    fetchMock
      .mockResolvedValueOnce(jsonResponse(200, { ok: true }))
      .mockResolvedValueOnce(
        jsonResponse(200, { ...MAIN_CHANNEL, purpose: "Keep it short" }),
      );
    const onChannelUpdated = vi.fn();

    render(
      <Conversation
        channel={MAIN_CHANNEL}
        channels={[MAIN_CHANNEL, WORK_CHANNEL]}
        messages={[]}
        loading={false}
        loadError={null}
        draft=""
        streaming={null}
        onDraftChange={vi.fn()}
        onBack={vi.fn()}
        onOpenChannel={vi.fn()}
        onChannelUpdated={onChannelUpdated}
        onChannelDeleted={vi.fn()}
        onChannelRead={vi.fn()}
        onMessageSent={vi.fn()}
        onStopRequested={vi.fn()}
        onSignedOut={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Channel options" }));
    expect(screen.getByRole("button", { name: "Edit" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Delete channel" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect(screen.getByRole("dialog", { name: "Purpose of Main" })).toBeInTheDocument();
    expect(screen.queryByRole("textbox", { name: "Name" })).not.toBeInTheDocument();
    const purposeField = screen.getByLabelText(/What is it for\?/);
    fireEvent.change(purposeField, { target: { value: "Keep it short" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => {
      expect(onChannelUpdated).toHaveBeenCalledWith({
        ...MAIN_CHANNEL,
        purpose: "Keep it short",
      });
    });
  });

  it("non-Main has Delete with a confirmation naming the channel", async () => {
    fetchMock
      .mockResolvedValueOnce(jsonResponse(200, { ok: true }))
      .mockResolvedValueOnce(jsonResponse(200, { ok: true }));
    const onChannelDeleted = vi.fn();

    render(
      <Conversation
        channel={WORK_CHANNEL}
        channels={[MAIN_CHANNEL, WORK_CHANNEL]}
        messages={[]}
        loading={false}
        loadError={null}
        draft=""
        streaming={null}
        onDraftChange={vi.fn()}
        onBack={vi.fn()}
        onOpenChannel={vi.fn()}
        onChannelUpdated={vi.fn()}
        onChannelDeleted={onChannelDeleted}
        onChannelRead={vi.fn()}
        onMessageSent={vi.fn()}
        onStopRequested={vi.fn()}
        onSignedOut={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Channel options" }));
    fireEvent.click(screen.getByRole("button", { name: "Delete channel" }));

    expect(screen.getByRole("dialog", { name: "Delete “Work”?" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Delete Work" }));

    await waitFor(() => {
      expect(onChannelDeleted).toHaveBeenCalledWith(2);
    });
  });

  it("keeps draft text and shows plain message on 409 Busy", async () => {
    fetchMock
      .mockResolvedValueOnce(jsonResponse(200, { ok: true }))
      .mockResolvedValueOnce(jsonResponse(409, { error: "Busy." }));
    const onMessageSent = vi.fn();

    render(
      <Conversation
        channel={WORK_CHANNEL}
        channels={[MAIN_CHANNEL, WORK_CHANNEL]}
        messages={[]}
        loading={false}
        loadError={null}
        draft="Check PR 12"
        streaming={null}
        onDraftChange={vi.fn()}
        onBack={vi.fn()}
        onOpenChannel={vi.fn()}
        onChannelUpdated={vi.fn()}
        onChannelDeleted={vi.fn()}
        onChannelRead={vi.fn()}
        onMessageSent={onMessageSent}
        onStopRequested={vi.fn()}
        onSignedOut={vi.fn()}
      />,
    );

    const sendBtn = screen.getByRole("button", { name: "Send" });
    expect(sendBtn).toHaveClass("on");
    fireEvent.click(sendBtn);

    expect(await screen.findByRole("alert")).toHaveTextContent("Busy.");
    expect(onMessageSent).not.toHaveBeenCalled();
    expect(screen.getByLabelText("Message in Work")).toHaveValue("Check PR 12");
  });

  it("does not intercept Return in composer and only fills send button when text exists", () => {
    fetchMock.mockResolvedValueOnce(jsonResponse(200, { ok: true }));

    const { rerender } = render(
      <Conversation
        channel={WORK_CHANNEL}
        channels={[MAIN_CHANNEL, WORK_CHANNEL]}
        messages={[]}
        loading={false}
        loadError={null}
        draft="   "
        streaming={null}
        onDraftChange={vi.fn()}
        onBack={vi.fn()}
        onOpenChannel={vi.fn()}
        onChannelUpdated={vi.fn()}
        onChannelDeleted={vi.fn()}
        onChannelRead={vi.fn()}
        onMessageSent={vi.fn()}
        onStopRequested={vi.fn()}
        onSignedOut={vi.fn()}
      />,
    );

    const emptySend = screen.getByRole("button", { name: "Send" });
    expect(emptySend).not.toHaveClass("on");
    expect(emptySend).toBeDisabled();

    rerender(
      <Conversation
        channel={WORK_CHANNEL}
        channels={[MAIN_CHANNEL, WORK_CHANNEL]}
        messages={[]}
        loading={false}
        loadError={null}
        draft="Hello"
        streaming={null}
        onDraftChange={vi.fn()}
        onBack={vi.fn()}
        onOpenChannel={vi.fn()}
        onChannelUpdated={vi.fn()}
        onChannelDeleted={vi.fn()}
        onChannelRead={vi.fn()}
        onMessageSent={vi.fn()}
        onStopRequested={vi.fn()}
        onSignedOut={vi.fn()}
      />,
    );

    const textarea = screen.getByLabelText("Message in Work");
    const enterEvent = new KeyboardEvent("keydown", {
      key: "Enter",
      bubbles: true,
      cancelable: true,
    });
    textarea.dispatchEvent(enterEvent);
    expect(enterEvent.defaultPrevented).toBe(false);
    expect(screen.getByRole("button", { name: "Send" })).toHaveClass("on");
  });

  it("in wide mode Enter sends, Shift+Enter adds a line, and IME composition is ignored", async () => {
    fetchMock
      .mockResolvedValueOnce(jsonResponse(200, { ok: true }))
      .mockResolvedValueOnce(jsonResponse(202, { ok: true }));
    const onMessageSent = vi.fn();

    render(
      <Conversation
        channel={WORK_CHANNEL}
        channels={[MAIN_CHANNEL, WORK_CHANNEL]}
        messages={[]}
        loading={false}
        loadError={null}
        draft="Hello wide"
        streaming={null}
        wide
        onDraftChange={vi.fn()}
        onBack={vi.fn()}
        onOpenChannel={vi.fn()}
        onChannelUpdated={vi.fn()}
        onChannelDeleted={vi.fn()}
        onChannelRead={vi.fn()}
        onMessageSent={onMessageSent}
        onStopRequested={vi.fn()}
        onSignedOut={vi.fn()}
      />,
    );

    expect(screen.queryByRole("button", { name: "Back to channels" })).not.toBeInTheDocument();
    const textarea = screen.getByLabelText("Message in Work");

    const shiftEnter = new KeyboardEvent("keydown", {
      key: "Enter",
      shiftKey: true,
      bubbles: true,
      cancelable: true,
    });
    act(() => {
      textarea.dispatchEvent(shiftEnter);
    });
    expect(shiftEnter.defaultPrevented).toBe(false);
    expect(onMessageSent).not.toHaveBeenCalled();

    const composing = new KeyboardEvent("keydown", {
      key: "Enter",
      isComposing: true,
      bubbles: true,
      cancelable: true,
    });
    act(() => {
      textarea.dispatchEvent(composing);
    });
    expect(composing.defaultPrevented).toBe(false);
    expect(onMessageSent).not.toHaveBeenCalled();

    const imeKeyCode = fireEvent.keyDown(textarea, { key: "Enter", keyCode: 229 });
    expect(imeKeyCode).toBe(true);
    expect(onMessageSent).not.toHaveBeenCalled();

    const sendEnter = new KeyboardEvent("keydown", {
      key: "Enter",
      bubbles: true,
      cancelable: true,
    });
    await act(async () => {
      textarea.dispatchEvent(sendEnter);
    });
    expect(sendEnter.defaultPrevented).toBe(true);
    await waitFor(() => {
      expect(onMessageSent).toHaveBeenCalledWith(2, "Hello wide");
    });
  });

  it("shows an answer's steps folded or live, with the context use as plain text", () => {
    fetchMock.mockResolvedValue(jsonResponse(200, { ok: true }));
    const messages: MessageRow[] = [
      {
        id: 1,
        role: "assistant",
        content: "Found it.",
        createdAt: "2026-12-30T03:00:00Z",
        activity: [
          { kind: "thinking", text: "<img src=x> **hmm**" },
          { kind: "tool", name: "search_mail", args: "{}", ok: false, result: "Error: offline" },
        ],
        contextUsed: 12_400,
        contextMax: 131_072,
      },
    ];
    const view = (streaming: ActiveStream | null) => (
      <Conversation
        channel={WORK_CHANNEL}
        channels={[MAIN_CHANNEL, WORK_CHANNEL]}
        messages={messages}
        loading={false}
        loadError={null}
        draft=""
        streaming={streaming}
        onDraftChange={vi.fn()}
        onBack={vi.fn()}
        onOpenChannel={vi.fn()}
        onChannelUpdated={vi.fn()}
        onChannelDeleted={vi.fn()}
        onChannelRead={vi.fn()}
        onMessageSent={vi.fn()}
        onStopRequested={vi.fn()}
        onSignedOut={vi.fn()}
      />
    );

    const { container, rerender } = render(view(null));
    expect(screen.getByText("Context 12.4k of 131k · 9%")).toBeInTheDocument();
    const summary = screen.getByRole("button", { name: /Thought · 1 tool/ });
    expect(summary).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(summary);
    fireEvent.click(screen.getByRole("button", { name: /Search mail Failed/ }));
    expect(screen.getByText("Error: offline")).toBeInTheDocument();
    expect(screen.getByText("<img src=x> **hmm**")).toBeInTheDocument();
    expect(container.querySelector("img")).toBeNull();
    // The conversation is a live log; thinking must not be read out word by word.
    expect(container.querySelector(".activity")).toHaveAttribute("aria-live", "off");

    rerender(
      view({
        channelId: WORK_CHANNEL.id,
        text: "",
        activity: {
          steps: [{ kind: "tool", id: "a", name: "list_mail", args: "{}", ok: null, result: "" }],
          context: { used: 500, max: null },
        },
      }),
    );
    expect(screen.getByRole("button", { name: /List mail Running/ })).toBeInTheDocument();
    expect(screen.getByText("Context 500 tokens")).toBeInTheDocument();
  });

  it("does not re-render MessageList while streaming or typing", () => {
    fetchMock.mockResolvedValueOnce(jsonResponse(200, { ok: true }));
    const messages: MessageRow[] = [
      { id: 1, role: "user", content: "Hi", createdAt: "2026-12-30T03:00:00Z" },
    ];
    const channels = [MAIN_CHANNEL, WORK_CHANNEL];
    const onDraftChange = vi.fn();
    const onBack = vi.fn();
    const onOpenChannel = vi.fn();
    const onChannelUpdated = vi.fn();
    const onChannelDeleted = vi.fn();
    const onChannelRead = vi.fn();
    const onMessageSent = vi.fn();
    const onStopRequested = vi.fn();
    const onSignedOut = vi.fn();

    renderCounter.dayKeyCalls = 0;
    const { rerender } = render(
      <Conversation
        channel={WORK_CHANNEL}
        channels={channels}
        messages={messages}
        loading={false}
        loadError={null}
        draft=""
        streaming={null}
        onDraftChange={onDraftChange}
        onBack={onBack}
        onOpenChannel={onOpenChannel}
        onChannelUpdated={onChannelUpdated}
        onChannelDeleted={onChannelDeleted}
        onChannelRead={onChannelRead}
        onMessageSent={onMessageSent}
        onStopRequested={onStopRequested}
        onSignedOut={onSignedOut}
      />,
    );
    expect(renderCounter.dayKeyCalls).toBe(1);

    renderCounter.dayKeyCalls = 0;
    for (const text of ["H", "He", "Hello", "Hello world"]) {
      rerender(
        <Conversation
          channel={WORK_CHANNEL}
          channels={channels}
          messages={messages}
          loading={false}
          loadError={null}
          draft=""
          streaming={{ channelId: WORK_CHANNEL.id, text }}
          onDraftChange={onDraftChange}
          onBack={onBack}
          onOpenChannel={onOpenChannel}
          onChannelUpdated={onChannelUpdated}
          onChannelDeleted={onChannelDeleted}
          onChannelRead={onChannelRead}
          onMessageSent={onMessageSent}
          onStopRequested={onStopRequested}
          onSignedOut={onSignedOut}
        />,
      );
    }
    expect(renderCounter.dayKeyCalls).toBe(0);

    for (const draft of ["a", "ab", "abc"]) {
      rerender(
        <Conversation
          channel={WORK_CHANNEL}
          channels={channels}
          messages={messages}
          loading={false}
          loadError={null}
          draft={draft}
          streaming={{ channelId: WORK_CHANNEL.id, text: "Hello world" }}
          onDraftChange={onDraftChange}
          onBack={onBack}
          onOpenChannel={onOpenChannel}
          onChannelUpdated={onChannelUpdated}
          onChannelDeleted={onChannelDeleted}
          onChannelRead={onChannelRead}
          onMessageSent={onMessageSent}
          onStopRequested={onStopRequested}
          onSignedOut={onSignedOut}
        />,
      );
    }
    expect(renderCounter.dayKeyCalls).toBe(0);

    const nextMessages: MessageRow[] = [
      ...messages,
      { id: 2, role: "assistant", content: "Hello world", createdAt: "2026-12-30T03:01:00Z" },
    ];
    rerender(
      <Conversation
        channel={WORK_CHANNEL}
        channels={channels}
        messages={nextMessages}
        loading={false}
        loadError={null}
        draft="abc"
        streaming={null}
        onDraftChange={onDraftChange}
        onBack={onBack}
        onOpenChannel={onOpenChannel}
        onChannelUpdated={onChannelUpdated}
        onChannelDeleted={onChannelDeleted}
        onChannelRead={onChannelRead}
        onMessageSent={onMessageSent}
        onStopRequested={onStopRequested}
        onSignedOut={onSignedOut}
      />,
    );
    expect(renderCounter.dayKeyCalls).toBe(2);
  });
});
