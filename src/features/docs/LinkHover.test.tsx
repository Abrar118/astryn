// @vitest-environment jsdom
import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { LinkHover } from "./LinkHover";

vi.mock("@/lib/commands", () => ({
  fetchLinkPreview: vi.fn(() => new Promise(() => {})),
}));

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

it("shows a card after resting on a web link, and none for other links", () => {
  render(
    <LinkHover>
      <a href="https://example.com/page">web</a>
      <a href="./other.md">file</a>
    </LinkHover>,
  );
  fireEvent.mouseOver(screen.getByText("file"));
  act(() => vi.advanceTimersByTime(400));
  expect(document.querySelector("[data-link-hover]")).toBeNull();

  fireEvent.mouseOver(screen.getByText("web"));
  act(() => vi.advanceTimersByTime(400));
  expect(document.querySelector("[data-link-hover]")?.textContent).toContain("example.com");
});
