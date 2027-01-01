// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Segmented, Sheet, TabBar } from "./ui";

function SheetHarness() {
  const [open, setOpen] = useState(false);
  return (
    <div>
      <button type="button" onClick={() => setOpen(true)}>
        Open sheet
      </button>
      <Sheet open={open} onClose={() => setOpen(false)} title="Channel options">
        <button type="button">First action</button>
        <button type="button">Second action</button>
      </Sheet>
    </div>
  );
}

afterEach(cleanup);

describe("phone shared ui", () => {
  it("Sheet traps focus, closes on Escape and scrim tap, and restores focus", () => {
    render(<SheetHarness />);
    const opener = screen.getByRole("button", { name: "Open sheet" });
    opener.focus();
    fireEvent.click(opener);

    const dialog = screen.getByRole("dialog", { name: "Channel options" });
    const closeBtn = screen.getByRole("button", { name: "Close" });
    const secondBtn = screen.getByRole("button", { name: "Second action" });

    expect(dialog).toBeInTheDocument();
    expect(document.activeElement).toBe(closeBtn);

    fireEvent.keyDown(document, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(secondBtn);

    fireEvent.keyDown(document, { key: "Tab" });
    expect(document.activeElement).toBe(closeBtn);

    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(document.activeElement).toBe(opener);

    fireEvent.click(opener);
    const scrim = document.querySelector(".scrim");
    expect(scrim).not.toBeNull();
    fireEvent.click(scrim as Element);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(document.activeElement).toBe(opener);
  });

  it("Segmented exposes aria-pressed and calls onChange", () => {
    const onChange = vi.fn();
    render(
      <Segmented
        label="Which approvals"
        value="waiting"
        onChange={onChange}
        options={[
          { value: "waiting", label: "Waiting" },
          { value: "history", label: "History" },
        ]}
      />,
    );

    expect(screen.getByRole("button", { name: "Waiting" })).toHaveAttribute("aria-pressed", "true");
    const history = screen.getByRole("button", { name: "History" });
    expect(history).toHaveAttribute("aria-pressed", "false");
    fireEvent.click(history);
    expect(onChange).toHaveBeenCalledWith("history");
  });

  it("TabBar marks current tab, renders approvals badge, and toggles News tab in order", () => {
    const onSelect = vi.fn();
    const { rerender } = render(
      <TabBar active="approvals" onSelect={onSelect} pendingApprovals={3} hasUnreadChat />,
    );

    const approvals = screen.getByRole("button", { name: /Approvals/ });
    expect(approvals).toHaveAttribute("aria-current", "page");
    expect(approvals).toHaveTextContent("3 waiting");
    expect(screen.queryByRole("button", { name: /^News$/ })).toBeNull();

    const chat = screen.getByRole("button", { name: /Chat/ });
    expect(chat).toHaveTextContent("unread messages");
    fireEvent.click(chat);
    expect(onSelect).toHaveBeenCalledWith("chat");

    rerender(
      <TabBar active="news" onSelect={onSelect} showNews pendingApprovals={0} />,
    );
    const labels = screen.getAllByRole("button").map((b) => b.textContent);
    expect(labels).toEqual(["Today", "Work", "News", "Chat", "Approvals", "More"]);
    expect(screen.getByRole("button", { name: "News" })).toHaveAttribute("aria-current", "page");
  });
});

describe("Sheet drag", () => {
  afterEach(cleanup);

  it("closes when pulled down far enough, not on a small pull", () => {
    const onClose = vi.fn();
    render(
      <Sheet open onClose={onClose} title="Summary">
        body
      </Sheet>,
    );
    const head = screen.getByRole("heading", { name: "Summary" });
    const pull = (to: number) => {
      fireEvent.touchStart(head, { touches: [{ clientY: 100 }] });
      fireEvent.touchMove(head, { touches: [{ clientY: to }] });
      fireEvent.touchEnd(head, { changedTouches: [{ clientY: to }] });
    };
    pull(130);
    expect(onClose).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog").style.transform).toBe("");
    pull(220);
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
