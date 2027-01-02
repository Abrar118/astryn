// @vitest-environment jsdom
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { MailSortPanel } from "./MailSortPanel";

const cmd = vi.hoisted(() => ({
  getMailSort: vi.fn(),
  setMailSort: vi.fn(),
  previewMailSort: vi.fn(),
  setMailSortSender: vi.fn(),
  applyMailSort: vi.fn(),
  errorText: (e: unknown) => String(e),
}));
vi.mock("@/lib/commands", () => cmd);

const account = {
  accountId: "a1",
  email: "me@gmail.com",
  personal: true,
  on: true,
  cleanupDone: false,
  preview: [{ sender: "ann@x.example", tag: "can_wait", count: 3, subject: "Hello" }],
};

describe("MailSortPanel", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    cmd.getMailSort.mockResolvedValue([account]);
    cmd.previewMailSort.mockResolvedValueOnce(5).mockResolvedValue(0);
    cmd.applyMailSort.mockResolvedValue(3);
  });

  it("previews in batches until none are left, and labels only on Apply", async () => {
    render(<MailSortPanel />);
    fireEvent.click(await screen.findByRole("button", { name: "Preview inbox" }));
    await waitFor(() => expect(cmd.previewMailSort).toHaveBeenCalledTimes(2));
    expect(cmd.applyMailSort).not.toHaveBeenCalled();
    const select = screen.getByLabelText("Label for ann@x.example");
    await waitFor(() => expect(select).toBeEnabled());
    fireEvent.change(select, { target: { value: "important" } });
    expect(cmd.setMailSortSender).toHaveBeenCalledWith("a1", "ann@x.example", "important");
    const apply = screen.getByRole("button", { name: "Apply labels" });
    await waitFor(() => expect(apply).toBeEnabled());
    fireEvent.click(apply);
    await waitFor(() => expect(cmd.applyMailSort).toHaveBeenCalledWith("a1"));
  });

  it("shows nothing for a work account", async () => {
    cmd.getMailSort.mockResolvedValue([{ ...account, personal: false }]);
    const { container } = render(<MailSortPanel />);
    await waitFor(() => expect(cmd.getMailSort).toHaveBeenCalled());
    expect(container).toBeEmptyDOMElement();
  });
});
