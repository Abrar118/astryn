// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Today } from "./Today";
import type { BriefRow, RankedItem } from "./api";

function jsonResponse(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

const SAMPLE_BRIEF: BriefRow = {
  day: "2026-12-30",
  content: "<b>First</b> line.\n\nSecond paragraph.",
  byModel: true,
  createdAt: "2026-12-20T02:00:00Z",
};

const SAMPLE_ITEM: RankedItem = {
  key: "ticket:AST-1",
  version: "1",
  source: "ticket",
  context: "AST-1",
  title: "Fix invoice rounding",
  detail: "Due today",
  rank: 1,
  sortAt: "2026-12-30T03:00:00Z",
  priority: "today",
  reason: "Customer is waiting",
  action: "Check total",
  labelled: null,
};

describe("Today", () => {
  const fetchMock = vi.fn<typeof fetch>();

  beforeEach(() => {
    fetchMock.mockReset();
    vi.stubGlobal("fetch", fetchMock);
  });

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });

  it("renders brief as plain text with time and hides Waiting for your OK at 0", () => {
    const { container } = render(
      <Today
        brief={SAMPLE_BRIEF}
        attention={[SAMPLE_ITEM]}
        pendingApprovals={0}
        connected
        onOpenApprovals={vi.fn()}
        onAttentionChanged={vi.fn()}
        onSignedOut={vi.fn()}
      />,
    );

    expect(container.querySelector("b")).toBeNull();
    expect(screen.getByText("<b>First</b> line.")).toBeInTheDocument();
    expect(screen.getByText("Second paragraph.")).toBeInTheDocument();
    expect(screen.getByText("20 Dec 08:00")).toBeInTheDocument();
    expect(screen.queryByText("Waiting for your OK")).not.toBeInTheDocument();
  });

  it("shows Waiting for your OK when count > 0 and toggles Urgent / Not urgent", async () => {
    fetchMock.mockResolvedValueOnce(jsonResponse(200, { ok: true }));
    const onOpenApprovals = vi.fn();
    const onAttentionChanged = vi.fn();

    render(
      <Today
        brief={SAMPLE_BRIEF}
        attention={[SAMPLE_ITEM]}
        pendingApprovals={3}
        connected
        onOpenApprovals={onOpenApprovals}
        onAttentionChanged={onAttentionChanged}
        onSignedOut={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: /Waiting for your OK/ }));
    expect(onOpenApprovals).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole("button", { name: /Fix invoice rounding/ }));
    fireEvent.click(screen.getByRole("button", { name: "Urgent" }));

    expect(onAttentionChanged).toHaveBeenCalledWith("ticket:AST-1", true);
    await waitFor(() => {
      expect(fetchMock).toHaveBeenCalledWith(
        "/api/attention/label",
        expect.objectContaining({
          method: "POST",
          body: JSON.stringify({ itemKey: "ticket:AST-1", urgent: true }),
        }),
      );
    });
  });
});
