// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReportSection } from "@/lib/commands";

// Stands in for the persisted choice in Rust.
const store = vi.hoisted(() => ({ rows: [] as ReportSection[] }));
const save = vi.hoisted(() => vi.fn());
vi.mock("@/lib/commands", async (orig) => ({
  ...(await orig<typeof import("@/lib/commands")>()),
  getReportSections: vi.fn(async () => store.rows),
  setReportSections: save,
}));

import { ReportSectionsPicker } from "./ReportSectionsPicker";

const row = (id: string, label: string, group: string, selected = true): ReportSection => ({
  id,
  label,
  group,
  selected,
});

afterEach(() => {
  cleanup();
  save.mockReset();
});

function mount() {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <ReportSectionsPicker kind="daily" />
    </QueryClientProvider>,
  );
}

describe("ReportSectionsPicker", () => {
  it("saves the choice and shows it again after a remount", async () => {
    store.rows = [
      row("tasks.completed", "Completed", "Tasks"),
      row("tasks.blocked", "Blocked", "Tasks"),
      row("prs.open", "Open pull requests", "Pull requests"),
    ];
    save.mockImplementation(async (_kind: string, ids: string[]) => {
      store.rows = store.rows.map((r) => ({ ...r, selected: ids.includes(r.id) }));
      return store.rows;
    });
    mount();
    fireEvent.click(await screen.findByRole("button", { name: /sections/i }));
    fireEvent.click(screen.getByRole("checkbox", { name: "Blocked" }));
    await waitFor(() =>
      expect(save).toHaveBeenCalledWith("daily", ["tasks.completed", "prs.open"]),
    );

    cleanup();
    mount();
    fireEvent.click(await screen.findByRole("button", { name: /sections/i }));
    expect((screen.getByRole("checkbox", { name: "Blocked" }) as HTMLInputElement).checked).toBe(false);
    expect((screen.getByRole("checkbox", { name: "Completed" }) as HTMLInputElement).checked).toBe(true);
  });

  it("keeps at least one section chosen", async () => {
    store.rows = [row("tasks.completed", "Completed", "Tasks"), row("tasks.blocked", "Blocked", "Tasks", false)];
    mount();
    fireEvent.click(await screen.findByRole("button", { name: /sections/i }));
    const last = screen.getByRole("checkbox", { name: "Completed" }) as HTMLInputElement;
    expect(last.disabled).toBe(true);
  });
});
