// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "./App";

function jsonResponse(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

const READY_STATE = {
  assistant: {
    enabled: true,
    configured: true,
    router: "ready",
    ourModel: "qwen",
    ourModelLoaded: false,
    otherModel: null,
  },
  pendingApprovals: 2,
  vapidPublicKey: null,
  notifications: false,
};

describe("phone App", () => {
  const fetchMock = vi.fn<typeof fetch>();

  beforeEach(() => {
    fetchMock.mockReset();
    vi.stubGlobal("fetch", fetchMock);
    window.history.replaceState(null, "", "/");
    Object.defineProperty(window.navigator, "standalone", {
      configurable: true,
      value: true,
    });
  });

  afterEach(() => {
  cleanup();
    vi.unstubAllGlobals();
  });

  it("shows Pair when /api/state returns 401 SignedOut", async () => {
    fetchMock.mockResolvedValueOnce(jsonResponse(401, { error: "Sign in required." }));
    render(<App />);

    expect(await screen.findByRole("heading", { name: "Pair this iPhone" })).toBeInTheDocument();
  });

  it("shows unreachable screen with Try again and recovers when retry succeeds", async () => {
    fetchMock
      .mockRejectedValueOnce(new TypeError("network down"))
      .mockResolvedValueOnce(jsonResponse(200, READY_STATE));

    render(<App />);

    expect(
      await screen.findByRole("heading", { name: "Your PC is off, asleep or not on Tailscale" }),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("heading", { name: "Today" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Approvals/ })).toHaveTextContent("2 waiting");
  });

  it("selects Approvals tab when opened at /?tab=approvals", async () => {
    window.history.replaceState(null, "", "/?tab=approvals");
    fetchMock.mockResolvedValueOnce(jsonResponse(200, READY_STATE));

    render(<App />);

    expect(await screen.findByRole("heading", { name: "Approvals" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Approvals/ })).toHaveAttribute(
      "aria-current",
      "page",
    );
  });
});
