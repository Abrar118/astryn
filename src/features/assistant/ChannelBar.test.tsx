// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AssistantChannel } from "@/lib/commands";

const commands = vi.hoisted(() => ({
  MAIN_CHANNEL_ID: 1,
  createAssistantChannel: vi.fn(),
  updateAssistantChannel: vi.fn(),
  deleteAssistantChannel: vi.fn(),
  errorText: (err: unknown) => (typeof err === "string" ? err : err instanceof Error ? err.message : "Error"),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => undefined)),
}));
vi.mock("@/lib/modules", () => ({
  useModules: () => ({ isActive: () => true }),
}));
vi.mock("@/lib/commands", () => commands);

import { ChannelBar } from "./ChannelBar";

const MAIN_CHANNEL: AssistantChannel = {
  id: 1,
  name: "Main",
  purpose: "General help",
  lastMessage: null,
  lastRole: null,
  lastAt: null,
  unread: false,
};

const WORK_CHANNEL: AssistantChannel = {
  id: 2,
  name: "Work",
  purpose: "Project updates",
  lastMessage: "Done",
  lastRole: "assistant",
  lastAt: "2026-12-30T10:00:00Z",
  unread: true,
};

function renderBar(
  channels: AssistantChannel[],
  currentChannelId: number,
  onSelectChannel = vi.fn(),
) {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const result = render(
    <QueryClientProvider client={qc}>
      <ChannelBar
        channels={channels}
        currentChannelId={currentChannelId}
        onSelectChannel={onSelectChannel}
      />
    </QueryClientProvider>,
  );
  return { ...result, qc, onSelectChannel };
}

beforeEach(() => {
  commands.createAssistantChannel.mockReset();
  commands.updateAssistantChannel.mockReset();
  commands.deleteAssistantChannel.mockReset();
});

afterEach(() => {
  cleanup();
});

describe("ChannelBar", () => {
  it("lists channels in received order, marks unread for screen readers, and switches channel", async () => {
    const onSelectChannel = vi.fn();
    renderBar([MAIN_CHANNEL, WORK_CHANNEL], 1, onSelectChannel);

    fireEvent.click(screen.getByRole("button", { name: "Main" }));
    const items = await screen.findAllByRole("menuitem");
    expect(items.map((el) => el.textContent)).toEqual(["Main", "Workunread", "New channel"]);
    expect(within(items[1]).getByText("unread")).toBeInTheDocument();

    fireEvent.click(items[1]);
    expect(onSelectChannel).toHaveBeenCalledWith(2);
  });

  it("creates a new channel and switches to it", async () => {
    const onSelectChannel = vi.fn();
    const created: AssistantChannel = {
      id: 3,
      name: "Research",
      purpose: "Deep dives",
      lastMessage: null,
      lastRole: null,
      lastAt: null,
      unread: false,
    };
    commands.createAssistantChannel.mockResolvedValueOnce(created);

    renderBar([MAIN_CHANNEL, WORK_CHANNEL], 1, onSelectChannel);

    fireEvent.click(screen.getByRole("button", { name: "Main" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "New channel" }));

    const dialog = await screen.findByRole("dialog", { name: "New channel" });
    const nameInput = within(dialog).getByLabelText("Name");
    const purposeInput = within(dialog).getByLabelText("What is it for? (optional)");
    expect(within(dialog).getByText("The assistant follows this in this channel only.")).toBeInTheDocument();
    expect(nameInput.className).toContain("border-0");
    expect(nameInput.className).toContain("bg-muted");
    expect(purposeInput.className).toContain("border-0");
    expect(purposeInput.className).toContain("bg-muted");

    fireEvent.change(nameInput, { target: { value: "Research" } });
    fireEvent.change(purposeInput, { target: { value: "Deep dives" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));

    await waitFor(() => {
      expect(commands.createAssistantChannel).toHaveBeenCalledWith("Research", "Deep dives");
    });
    expect(onSelectChannel).toHaveBeenCalledWith(3);
    await waitFor(() => {
      expect(screen.queryByRole("dialog", { name: "New channel" })).toBeNull();
    });
  });

  it("keeps the dialog open and shows backend errors with role=alert", async () => {
    commands.createAssistantChannel.mockRejectedValueOnce("A channel with that name already exists.");
    renderBar([MAIN_CHANNEL, WORK_CHANNEL], 1);

    fireEvent.click(screen.getByRole("button", { name: "Main" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "New channel" }));

    const dialog = await screen.findByRole("dialog", { name: "New channel" });
    fireEvent.change(within(dialog).getByLabelText("Name"), { target: { value: "Work" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));

    const alert = await within(dialog).findByRole("alert");
    expect(alert).toHaveTextContent("A channel with that name already exists.");
    expect(screen.getByRole("dialog", { name: "New channel" })).toBeInTheDocument();
  });

  it("asks before deleting a channel and switches back to Main after deletion", async () => {
    const onSelectChannel = vi.fn();
    commands.deleteAssistantChannel.mockResolvedValueOnce(undefined);
    renderBar([MAIN_CHANNEL, WORK_CHANNEL], 2, onSelectChannel);

    fireEvent.click(screen.getByRole("button", { name: "Channel options" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Delete" }));

    const dialog = await screen.findByRole("dialog", { name: 'Delete "Work"?' });
    expect(
      within(dialog).getByText("Its messages are deleted for good. Memory, approvals and reminders stay."),
    ).toBeInTheDocument();
    expect(commands.deleteAssistantChannel).not.toHaveBeenCalled();

    // Cancel closes without deleting.
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => {
      expect(screen.queryByRole("dialog", { name: 'Delete "Work"?' })).toBeNull();
    });
    expect(commands.deleteAssistantChannel).not.toHaveBeenCalled();

    // Confirming deletes and switches to Main.
    fireEvent.click(screen.getByRole("button", { name: "Channel options" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Delete" }));
    const confirmDialog = await screen.findByRole("dialog", { name: 'Delete "Work"?' });
    fireEvent.click(within(confirmDialog).getByRole("button", { name: "Delete" }));

    await waitFor(() => {
      expect(commands.deleteAssistantChannel).toHaveBeenCalledWith(2);
    });
    expect(onSelectChannel).toHaveBeenCalledWith(1);
  });

  it("hides Delete for Main and makes its name read-only when editing", async () => {
    commands.updateAssistantChannel.mockResolvedValueOnce({
      ...MAIN_CHANNEL,
      purpose: "Daily focus",
    });
    renderBar([MAIN_CHANNEL, WORK_CHANNEL], 1);

    fireEvent.click(screen.getByRole("button", { name: "Channel options" }));
    expect(await screen.findByRole("menuitem", { name: "Edit" })).toBeInTheDocument();
    expect(screen.queryByRole("menuitem", { name: "Delete" })).toBeNull();

    fireEvent.click(screen.getByRole("menuitem", { name: "Edit" }));
    const dialog = await screen.findByRole("dialog", { name: "Edit channel" });
    const nameInput = within(dialog).getByLabelText("Name") as HTMLInputElement;
    expect(nameInput).toHaveAttribute("readonly");
    expect(nameInput.value).toBe("Main");

    const purposeInput = within(dialog).getByLabelText("What is it for? (optional)");
    fireEvent.change(purposeInput, { target: { value: "Daily focus" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));

    await waitFor(() => {
      expect(commands.updateAssistantChannel).toHaveBeenCalledWith(1, "Main", "Daily focus");
    });
  });
});
