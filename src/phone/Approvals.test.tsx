// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Approvals } from "./Approvals";
import type { ApprovalView } from "./api";

function jsonResponse(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

function makeApproval(overrides: Partial<ApprovalView> = {}): ApprovalView {
  return {
    id: 1,
    kind: "open_pull_request",
    payload: JSON.stringify({
      repo: "billing-service",
      branch: "fix/vat-total",
      meta: { reviewers: ["alice"], draft: false },
      description: "x".repeat(400),
    }),
    summary: "Open pull request for VAT fix",
    status: "pending",
    result: null,
    createdAt: "2026-12-30T03:00:00Z",
    decidedAt: null,
    digest: "digest-v1",
    ...overrides,
  };
}

describe("Approvals", () => {
  const fetchMock = vi.fn<typeof fetch>();

  beforeEach(() => {
    fetchMock.mockReset();
    vi.stubGlobal("fetch", fetchMock);
  });

  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("renders summary, nested payload fields, and full scrollable long text", () => {
    const longText = "LINE-" + "a".repeat(380) + "-END";
    const approval = makeApproval({
      payload: JSON.stringify({
        repo: "billing-service",
        nested: { deep: { flag: true } },
        items: ["first", "second"],
        body: longText,
      }),
    });

    render(
      <Approvals
        approvals={[approval]}
        loading={false}
        loadError={null}
        onReload={vi.fn()}
        onSignedOut={vi.fn()}
      />,
    );

    expect(screen.getByText("Open pull request for VAT fix")).toBeInTheDocument();
    expect(screen.getByText("billing-service")).toBeInTheDocument();
    expect(screen.getByText("flag")).toBeInTheDocument();
    expect(screen.getByText("true")).toBeInTheDocument();
    expect(screen.getByText("first")).toBeInTheDocument();
    expect(screen.getByText("second")).toBeInTheDocument();
    expect(screen.getByText(longText)).toBeInTheDocument();
  });

  it("requires two taps to approve and sends only one request with shown digest on double tap", async () => {
    vi.useFakeTimers();
    const approval = makeApproval({ id: 11, digest: "digest-shown" });
    const onReload = vi.fn().mockResolvedValue(undefined);
    let resolveFetch!: (value: Response) => void;
    fetchMock.mockImplementationOnce(
      () =>
        new Promise<Response>((resolve) => {
          resolveFetch = resolve;
        }),
    );

    render(
      <Approvals
        approvals={[approval]}
        loading={false}
        loadError={null}
        onReload={onReload}
        onSignedOut={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Approve" }));
    expect(fetchMock).not.toHaveBeenCalled();

    const dialog = screen.getByRole("dialog", { name: "Approve this request?" });
    expect(dialog).toHaveTextContent("Open pull request for VAT fix");

    const cancelBtn = screen.getByRole("button", { name: "Cancel" });
    expect(document.activeElement).toBe(cancelBtn);

    const allowBtn = screen.getByRole("button", { name: "Allow once" });
    expect(allowBtn).toBeDisabled();

    act(() => {
      vi.advanceTimersByTime(450);
    });
    expect(allowBtn).toBeEnabled();

    fireEvent.click(allowBtn);
    fireEvent.click(allowBtn);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(fetchMock).toHaveBeenCalledWith(
      "/api/approvals/11",
      expect.objectContaining({
        method: "POST",
        body: JSON.stringify({ decision: "approve", digest: "digest-shown" }),
      }),
    );

    await act(async () => {
      resolveFetch(jsonResponse(200, { ...approval, status: "done", decidedAt: "2026-12-30T03:05:00Z" }));
    });
    expect(onReload).toHaveBeenCalledTimes(1);
  });

  it("reloads the card with the conflict message on 409", async () => {
    const approval = makeApproval({ id: 12, digest: "old-digest" });
    const onReload = vi.fn().mockResolvedValue(undefined);
    fetchMock.mockResolvedValueOnce(
      jsonResponse(409, { error: "This changed. Look at it again." }),
    );

    render(
      <Approvals
        approvals={[approval]}
        loading={false}
        loadError={null}
        onReload={onReload}
        onSignedOut={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Approve" }));
    const allowBtn = screen.getByRole("button", { name: "Allow once" });
    await waitFor(() => {
      expect(allowBtn).toBeEnabled();
    });
    fireEvent.click(allowBtn);

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "This changed. Look at it again.",
    );
    expect(onReload).toHaveBeenCalledTimes(1);
  });

  it("shows uncertain message and hides Approve when decideApproval fails with Unreachable", async () => {
    const approval = makeApproval({ id: 15, digest: "digest-push" });
    const onReload = vi.fn().mockResolvedValue(undefined);
    fetchMock.mockRejectedValueOnce(new TypeError("timed out"));

    render(
      <Approvals
        approvals={[approval]}
        loading={false}
        loadError={null}
        onReload={onReload}
        onSignedOut={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Approve" }));
    const allowBtn = screen.getByRole("button", { name: "Allow once" });
    await waitFor(() => {
      expect(allowBtn).toBeEnabled();
    });
    fireEvent.click(allowBtn);

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "No answer yet. Check History before trying again.",
    );
    expect(screen.queryByRole("button", { name: "Approve" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Check History" })).toBeInTheDocument();
    expect(onReload).toHaveBeenCalledTimes(1);
  });

  it("moves a card to the end on Not now without sending any request", () => {
    const first = makeApproval({ id: 1, summary: "First request" });
    const second = makeApproval({ id: 2, summary: "Second request" });

    render(
      <Approvals
        approvals={[first, second]}
        loading={false}
        loadError={null}
        onReload={vi.fn()}
        onSignedOut={vi.fn()}
      />,
    );

    const before = screen.getAllByRole("article").map((el) => el.getAttribute("aria-label"));
    expect(before).toEqual([
      "Needs your OK: First request",
      "Needs your OK: Second request",
    ]);

    fireEvent.click(screen.getAllByRole("button", { name: "Not now" })[0]);
    const after = screen.getAllByRole("article").map((el) => el.getAttribute("aria-label"));
    expect(after).toEqual([
      "Needs your OK: Second request",
      "Needs your OK: First request",
    ]);
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("rejects in one tap and disables buttons while in flight", async () => {
    const approval = makeApproval({ id: 20 });
    let resolveFetch!: (value: Response) => void;
    fetchMock.mockImplementationOnce(
      () =>
        new Promise<Response>((resolve) => {
          resolveFetch = resolve;
        }),
    );

    render(
      <Approvals
        approvals={[approval]}
        loading={false}
        loadError={null}
        onReload={vi.fn()}
        onSignedOut={vi.fn()}
      />,
    );

    const rejectBtn = screen.getByRole("button", { name: "Reject" });
    const approveBtn = screen.getByRole("button", { name: "Approve" });
    fireEvent.click(rejectBtn);
    fireEvent.click(rejectBtn);

    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(fetchMock).toHaveBeenCalledWith(
      "/api/approvals/20",
      expect.objectContaining({
        method: "POST",
        body: JSON.stringify({ decision: "reject" }),
      }),
    );
    expect(rejectBtn).toBeDisabled();
    expect(approveBtn).toBeDisabled();

    await act(async () => {
      resolveFetch(jsonResponse(200, { ...approval, status: "rejected" }));
    });
  });

  it("renders readable diff with hidden chars replaced in both card and confirm dialog for save_knowledge_page", () => {
    const approval = makeApproval({
      id: 30,
      kind: "save_knowledge_page",
      summary: "Save note",
      payload: JSON.stringify({
        path: "notes/guide\u202E.md",
        before: ["old line", "1", "2", "3", "4", "5", "6", "7", "tail"].join("\n"),
        content: ["new\u200Bline", "1", "2", "3", "4", "5", "6", "7", "tail"].join("\n"),
      }),
    });

    const { container } = render(
      <Approvals
        approvals={[approval]}
        loading={false}
        loadError={null}
        onReload={vi.fn()}
        onSignedOut={vi.fn()}
      />,
    );

    expect(screen.getByText("notes/guide\uFFFD.md")).toBeInTheDocument();
    expect(container.querySelector(".page-diff")).toHaveTextContent("- old line");
    expect(container.querySelector(".page-diff")).toHaveTextContent("+ new\uFFFDline");
    expect(screen.getByText("… 6 unchanged lines")).toBeInTheDocument();
    expect(container.querySelector(".page-diff")).toHaveAttribute("tabindex", "0");

    fireEvent.click(screen.getByRole("button", { name: "Approve" }));
    const dialog = screen.getByRole("dialog", { name: "Approve this request?" });
    expect(dialog).toHaveTextContent("notes/guide\uFFFD.md");
    expect(dialog).toHaveTextContent("- old line");
    expect(dialog).toHaveTextContent("+ new\uFFFDline");
    expect(dialog).toHaveTextContent("… 6 unchanged lines");
  });

  it("renders readable diff in both card and confirm dialog for save_skill", () => {
    const approval = makeApproval({
      id: 31,
      kind: "save_skill",
      summary: 'Change skill "plan-my-day". The assistant will follow it as your instructions.',
      payload: JSON.stringify({
        path: "plan-my-day/SKILL.md",
        before: "---\nname: plan-my-day\n---\n\nOld step.\n",
        content: "---\nname: plan-my-day\n---\n\nNew step.\n",
      }),
    });

    const { container } = render(
      <Approvals
        approvals={[approval]}
        loading={false}
        loadError={null}
        onReload={vi.fn()}
        onSignedOut={vi.fn()}
      />,
    );

    expect(screen.getByText("plan-my-day/SKILL.md")).toBeInTheDocument();
    expect(container.querySelector(".page-diff")).toHaveTextContent("- Old step.");
    expect(container.querySelector(".page-diff")).toHaveTextContent("+ New step.");

    fireEvent.click(screen.getByRole("button", { name: "Approve" }));
    const dialog = screen.getByRole("dialog", { name: "Approve this request?" });
    expect(dialog).toHaveTextContent("plan-my-day/SKILL.md");
    expect(dialog).toHaveTextContent("- Old step.");
    expect(dialog).toHaveTextContent("+ New step.");
  });

  it("shows plain labels for task, comment, and reminder approval kinds", () => {
    render(
      <Approvals
        approvals={[
          makeApproval({
            id: 41,
            kind: "edit_task",
            summary: "Edit Linear task ENG-1",
            payload: JSON.stringify({ source: "linear", id: "i1", done: true }),
          }),
          makeApproval({
            id: 42,
            kind: "comment_on_linear_issue",
            summary: "Comment on Linear ENG-1",
            payload: JSON.stringify({ id: "i1", body: "Shipped." }),
          }),
          makeApproval({
            id: 43,
            kind: "delete_reminder",
            summary: "Delete reminder #3",
            payload: JSON.stringify({ id: 3 }),
          }),
        ]}
        loading={false}
        loadError={null}
        onReload={vi.fn()}
        onSignedOut={vi.fn()}
      />,
    );

    expect(screen.getByText(/Needs your OK · Edit task/)).toBeInTheDocument();
    expect(screen.getByText(/Needs your OK · Comment on Linear/)).toBeInTheDocument();
    expect(screen.getByText(/Needs your OK · Delete reminder/)).toBeInTheDocument();
  });
});
