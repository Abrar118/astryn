// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { Work } from "./Work";

const getWork = vi.hoisted(() => vi.fn());
vi.mock("./api", async (original) => ({ ...(await original<typeof import("./api")>()), getWork }));

afterEach(cleanup);

it("lists open work in sections and links only web addresses", async () => {
  getWork.mockResolvedValue({
    tickets: [{ title: "Fix login", note: "AB-1", url: "https://example.com/AB-1", late: true }],
    tasks: [{ title: "Buy milk", note: "", url: "", late: false }],
    review: [],
    errors: ["Jira: not connected"],
  });
  render(<Work onSignedOut={() => {}} />);
  expect((await screen.findByRole("link", { name: /Fix login/ })).getAttribute("href")).toBe(
    "https://example.com/AB-1",
  );
  expect(screen.getByText("Buy milk").closest("a")).toBeNull();
  expect(screen.queryByRole("region", { name: "To review" })).toBeNull();
  expect(screen.getByText("Jira: not connected")).toBeTruthy();
});
