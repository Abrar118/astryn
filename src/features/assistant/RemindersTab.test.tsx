// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AssistantReminder } from "@/lib/commands";

const isActiveMock = vi.hoisted(() => vi.fn<(id: string) => boolean>());
const commands = vi.hoisted(() => ({
  assistantStatus: vi.fn(),
  listAssistantReminders: vi.fn(),
  listDoneAssistantReminders: vi.fn(),
  reopenAssistantReminder: vi.fn(),
  addAssistantReminder: vi.fn(),
  completeAssistantReminder: vi.fn(),
  deleteAssistantReminder: vi.fn(),
  errorText: (err: unknown) => (typeof err === "string" ? err : err instanceof Error ? err.message : "Error"),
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

import { RemindersTab, toDhakaRfc3339 } from "./RemindersTab";

function renderReminders() {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={qc}>
      <RemindersTab />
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
  commands.listAssistantReminders.mockResolvedValue([]);
  commands.listDoneAssistantReminders.mockResolvedValue([]);
  commands.reopenAssistantReminder.mockResolvedValue(undefined);
  commands.addAssistantReminder.mockImplementation(async (text: string, dueAt: string) => ({
    id: 99,
    text,
    dueAt,
    notifiedAt: null,
    doneAt: null,
    createdAt: "2026-12-30T10:00:00Z",
  }));
  commands.completeAssistantReminder.mockResolvedValue(undefined);
  commands.deleteAssistantReminder.mockResolvedValue(undefined);
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("RemindersTab", () => {
  it("converts datetime-local values to RFC 3339 with +06:00", () => {
    expect(toDhakaRfc3339("2026-12-31T14:30")).toBe("2026-12-31T14:30:00+06:00");
    expect(toDhakaRfc3339("2026-12-31T14:30:15")).toBe("2026-12-31T14:30:15+06:00");
    expect(toDhakaRfc3339("")).toBeNull();
  });

  it("sorts reminders by time, marks overdue with text, and submits new reminder with +06:00", async () => {
    const rows: AssistantReminder[] = [
      {
        id: 2,
        text: "Later reminder",
        dueAt: "2099-01-02T10:00:00Z",
        notifiedAt: null,
        doneAt: null,
        createdAt: "2026-12-30T10:00:00Z",
      },
      {
        id: 1,
        text: "Overdue reminder",
        dueAt: "2020-01-01T10:00:00Z",
        notifiedAt: null,
        doneAt: null,
        createdAt: "2019-12-30T10:00:00Z",
      },
    ];
    commands.listAssistantReminders.mockResolvedValue(rows);

    renderReminders();

    const list = await screen.findByRole("list", { name: "Reminders" });
    const items = within(list).getAllByRole("listitem");
    expect(items[0]).toHaveTextContent("Overdue reminder");
    expect(items[0]).toHaveTextContent("Overdue");
    expect(items[1]).toHaveTextContent("Later reminder");
    expect(items[1]).not.toHaveTextContent("Overdue");

    fireEvent.change(screen.getByLabelText("Reminder"), { target: { value: "Call Sam" } });
    fireEvent.change(screen.getByLabelText("When (Asia/Dhaka)"), {
      target: { value: "2027-01-05T09:15" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Add reminder" }));

    await waitFor(() => {
      expect(commands.addAssistantReminder).toHaveBeenCalledWith(
        "Call Sam",
        "2027-01-05T09:15:00+06:00",
      );
    });

    fireEvent.click(screen.getByRole("button", { name: "Mark done: Overdue reminder" }));
    await waitFor(() => {
      expect(commands.completeAssistantReminder).toHaveBeenCalledWith(1);
    });

    fireEvent.click(screen.getByRole("button", { name: "Delete reminder: Later reminder" }));
    await waitFor(() => {
      expect(commands.deleteAssistantReminder).toHaveBeenCalledWith(2);
    });
  });

  it("lists completed reminders and undoes one with a press", async () => {
    commands.listDoneAssistantReminders.mockResolvedValue([
      {
        id: 7,
        text: "Pay the bill",
        dueAt: "2026-12-30T10:00:00Z",
        notifiedAt: null,
        doneAt: "2026-12-30T11:00:00Z",
        createdAt: "2026-12-30T09:00:00Z",
      },
    ]);
    renderReminders();

    fireEvent.click(await screen.findByRole("button", { name: "Done (1)" }));
    fireEvent.click(screen.getByRole("button", { name: "Undo done: Pay the bill" }));

    await waitFor(() => expect(commands.reopenAssistantReminder).toHaveBeenCalledWith(7));
  });
});
