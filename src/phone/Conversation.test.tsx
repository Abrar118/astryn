// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Conversation } from "./Conversation";
import type { ChannelView, MessageRow } from "./api";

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

  it("renders markup in model text strictly as plain text with whitespace preserved", async () => {
    fetchMock.mockResolvedValueOnce(jsonResponse(200, { ok: true }));
    const raw = "<script>alert(1)</script> **bold** [link](https://example.com)\n  indented";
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
    expect(container.querySelector("a")).toBeNull();
    expect(container.querySelector("strong")).toBeNull();
    const msgEl = container.querySelector(".msg.it");
    expect(msgEl?.textContent).toContain(raw);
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
});
