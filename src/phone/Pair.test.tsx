// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Pair } from "./Pair";

function jsonResponse(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

const IPHONE_UA =
  "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1";
const MAC_SAFARI_UA =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15";
const LINUX_CHROME_UA =
  "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";

function setNavigator(userAgent: string, platform: string, maxTouchPoints = 0): void {
  Object.defineProperty(window.navigator, "userAgent", {
    configurable: true,
    value: userAgent,
  });
  Object.defineProperty(window.navigator, "platform", {
    configurable: true,
    value: platform,
  });
  Object.defineProperty(window.navigator, "maxTouchPoints", {
    configurable: true,
    value: maxTouchPoints,
  });
}

function resetNavigator(): void {
  delete (window.navigator as unknown as Record<string, unknown>).userAgent;
  delete (window.navigator as unknown as Record<string, unknown>).platform;
  delete (window.navigator as unknown as Record<string, unknown>).maxTouchPoints;
}

function setStandalone(standalone: boolean): void {
  Object.defineProperty(window.navigator, "standalone", {
    configurable: true,
    value: standalone,
  });
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    value: vi.fn().mockReturnValue({
      matches: standalone,
      media: "(display-mode: standalone)",
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }),
  });
}

describe("Pair", () => {
  const fetchMock = vi.fn<typeof fetch>();

  beforeEach(() => {
    fetchMock.mockReset();
    vi.stubGlobal("fetch", fetchMock);
    setNavigator(IPHONE_UA, "iPhone", 5);
  });

  afterEach(() => {
    cleanup();
    resetNavigator();
    vi.unstubAllGlobals();
  });

  it("shows the two-step Home Screen hint in Safari and lets the user bypass it", () => {
    setStandalone(false);
    render(<Pair onPaired={vi.fn()} />);

    expect(screen.getByRole("heading", { name: "Add Astryn to your Home Screen" })).toBeInTheDocument();
    expect(screen.getByText(/Notifications need the Home Screen app/)).toBeInTheDocument();
    expect(screen.getByText("Tap Share")).toBeInTheDocument();
    expect(screen.getByText("Tap Add to Home Screen")).toBeInTheDocument();
    expect(screen.queryByLabelText("8-digit code")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Pair here anyway" }));
    expect(screen.getByLabelText("8-digit code")).toBeInTheDocument();
  });

  it("shows numeric one-time-code field, device name, and submits digits", async () => {
    setStandalone(true);
    const onPaired = vi.fn();
    fetchMock.mockResolvedValueOnce(jsonResponse(200, { ok: true }));

    render(<Pair onPaired={onPaired} />);
    const codeInput = screen.getByLabelText("8-digit code");
    expect(codeInput).toHaveAttribute("inputmode", "numeric");
    expect(codeInput).toHaveAttribute("autocomplete", "one-time-code");

    const nameInput = screen.getByLabelText(/Device name/);
    fireEvent.change(nameInput, { target: { value: "Abrar's iPhone" } });
    fireEvent.change(codeInput, { target: { value: "12ab34cd56789" } });
    expect(codeInput).toHaveValue("12345678");

    fireEvent.click(screen.getByRole("button", { name: "Pair this iPhone" }));

    await waitFor(() => {
      expect(onPaired).toHaveBeenCalledTimes(1);
    });
    expect(fetchMock).toHaveBeenCalledWith(
      "/api/pair",
      expect.objectContaining({
        method: "POST",
        credentials: "same-origin",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ code: "12345678", name: "Abrar's iPhone" }),
      }),
    );
  });

  it("shows clear errors for wrong/expired codes and an unreachable PC", async () => {
    setStandalone(true);
    const onPaired = vi.fn();
    render(<Pair onPaired={onPaired} />);

    const codeInput = screen.getByLabelText("8-digit code");
    fireEvent.change(codeInput, { target: { value: "00000000" } });

    fetchMock.mockResolvedValueOnce(jsonResponse(403, { error: "Wrong or expired code." }));
    fireEvent.click(screen.getByRole("button", { name: "Pair this iPhone" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "That code didn't match or has expired.",
    );
    expect(codeInput).toHaveAttribute("aria-invalid", "true");
    expect(onPaired).not.toHaveBeenCalled();

    fetchMock.mockRejectedValueOnce(new TypeError("offline"));
    fireEvent.click(screen.getByRole("button", { name: "Pair this iPhone" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Your PC is off, asleep or not on Tailscale.",
    );
    expect(onPaired).not.toHaveBeenCalled();
  });

  it("pairs directly on Mac Safari with Add to Dock hint and 'this device' wording", () => {
    setStandalone(false);
    setNavigator(MAC_SAFARI_UA, "MacIntel", 0);
    render(<Pair onPaired={vi.fn()} />);

    expect(screen.getByRole("heading", { name: "Pair this device" })).toBeInTheDocument();
    expect(screen.getByLabelText("8-digit code")).toBeInTheDocument();
    expect(screen.getByLabelText(/Device name/)).toHaveValue("Mac");
    expect(screen.getByText(/File, then Add to Dock/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Pair this device" })).toBeInTheDocument();
  });

  it("pairs directly on Linux Chrome with Install Astryn hint and 'Linux PC' name", () => {
    setStandalone(false);
    setNavigator(LINUX_CHROME_UA, "Linux x86_64", 0);
    render(<Pair onPaired={vi.fn()} />);

    expect(screen.getByRole("heading", { name: "Pair this device" })).toBeInTheDocument();
    expect(screen.getByLabelText(/Device name/)).toHaveValue("Linux PC");
    expect(screen.getByText(/Install Astryn/)).toBeInTheDocument();
    expect(screen.getByText(/address bar/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Pair this device" })).toBeInTheDocument();
  });

  it("uses 'Computer' and 'this device' for other computers", () => {
    setStandalone(false);
    setNavigator("Mozilla/5.0 (Windows NT 10.0; Win64; x64)", "Win32", 0);
    render(<Pair onPaired={vi.fn()} />);

    expect(screen.getByRole("heading", { name: "Pair this device" })).toBeInTheDocument();
    expect(screen.getByLabelText(/Device name/)).toHaveValue("Computer");
    expect(screen.getByRole("button", { name: "Pair this device" })).toBeInTheDocument();
  });
});
