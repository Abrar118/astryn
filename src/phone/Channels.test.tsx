// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Channels } from "./Channels";
import type { ChannelView } from "./api";

function jsonResponse(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

describe("Channels", () => {
  const fetchMock = vi.fn<typeof fetch>();

  beforeEach(() => {
    fetchMock.mockReset();
    vi.stubGlobal("fetch", fetchMock);
  });

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });

  it("places Main first with unread dot, last line, and Asia/Dhaka time", () => {
    const channels: ChannelView[] = [
      {
        id: 2,
        name: "Work",
        purpose: "Tickets",
        lastMessage: "Check PR 12",
        lastRole: "user",
        lastAt: "2026-12-20T03:15:00Z",
        unread: false,
      },
      {
        id: 1,
        name: "Main",
        purpose: "Brief",
        lastMessage: "Morning update",
        lastRole: "assistant",
        lastAt: "2026-12-20T02:00:00Z",
        unread: true,
      },
    ];

    render(
      <Channels
        channels={channels}
        onOpenChannel={vi.fn()}
        onChannelCreated={vi.fn()}
        onSignedOut={vi.fn()}
      />,
    );

    const buttons = screen.getAllByRole("button").filter((b) => b.classList.contains("chan"));
    expect(buttons[0]).toHaveTextContent("Main");
    expect(buttons[0]).toHaveTextContent("Morning update");
    expect(buttons[0]).toHaveTextContent("unread");
    expect(buttons[0]).toHaveTextContent("20 Dec");
    expect(buttons[1]).toHaveTextContent("Work");
    expect(buttons[1]).toHaveTextContent("You: Check PR 12");
  });

  it("shows server errors inside the New channel sheet and enforces length caps", async () => {
    fetchMock.mockResolvedValueOnce(
      jsonResponse(400, { error: "A channel with this name already exists." }),
    );
    const onChannelCreated = vi.fn();

    render(
      <Channels
        channels={[]}
        onOpenChannel={vi.fn()}
        onChannelCreated={onChannelCreated}
        onSignedOut={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "New channel" }));
    const nameInput = screen.getByLabelText("Name");
    const purposeInput = screen.getByLabelText(/What is it for\?/);
    expect(nameInput).toHaveAttribute("maxlength", "40");
    expect(purposeInput).toHaveAttribute("maxlength", "1000");
    expect(document.activeElement).toBe(nameInput);

    fireEvent.change(nameInput, { target: { value: "Work" } });
    fireEvent.click(screen.getByRole("button", { name: "Create channel" }));

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "A channel with this name already exists.",
    );
    expect(onChannelCreated).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog", { name: "New channel" })).toBeInTheDocument();
  });

  it("renders compact sidebar rows with Astryn heading, aria-current, and footer", () => {
    const channels: ChannelView[] = [
      {
        id: 1,
        name: "Main",
        purpose: "Brief",
        lastMessage: null,
        lastRole: null,
        lastAt: null,
        unread: false,
      },
      {
        id: 2,
        name: "Work",
        purpose: "Tickets",
        lastMessage: null,
        lastRole: null,
        lastAt: null,
        unread: true,
      },
    ];

    render(
      <Channels
        channels={channels}
        compact
        activeChannelId={2}
        footer={<button type="button">Reminders and settings</button>}
        onOpenChannel={vi.fn()}
        onChannelCreated={vi.fn()}
        onSignedOut={vi.fn()}
      />,
    );

    expect(screen.getByRole("heading", { name: "Astryn" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Main" })).not.toHaveAttribute("aria-current");
    expect(screen.getByRole("button", { name: /Work/ })).toHaveAttribute("aria-current", "true");
    expect(screen.getByRole("button", { name: "Reminders and settings" })).toBeInTheDocument();
  });
});
