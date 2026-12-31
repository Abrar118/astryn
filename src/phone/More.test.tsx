// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { More } from "./More";
import type { ReminderRow } from "./api";

function jsonResponse(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

const IPHONE_UA =
  "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1";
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

function setStandalone(value: boolean): void {
  Object.defineProperty(window.navigator, "standalone", {
    configurable: true,
    value,
  });
}

const REMINDER: ReminderRow = {
  id: 5,
  text: "Check retry checks",
  dueAt: "2026-12-30T08:00:00Z",
  notifiedAt: null,
  doneAt: null,
  createdAt: "2026-12-30T02:00:00Z",
};

describe("More", () => {
  const fetchMock = vi.fn<typeof fetch>();

  beforeEach(() => {
    fetchMock.mockReset();
    vi.stubGlobal("fetch", fetchMock);
    setStandalone(true);
    setNavigator(IPHONE_UA, "iPhone", 5);
  });

  afterEach(() => {
    cleanup();
    resetNavigator();
    vi.unstubAllGlobals();
  });

  it("shows 'Add to Home Screen first' outside standalone mode and never asks permission on mount", () => {
    setStandalone(false);
    const requestPermission = vi.fn().mockResolvedValue("granted");
    vi.stubGlobal("Notification", { permission: "default", requestPermission });

    render(
      <More
        reminders={[REMINDER]}
        vapidPublicKey="dGVzdA"
        notificationsEnabled={false}
        connected
        onReminderCompleted={vi.fn()}
        onNotificationsChanged={vi.fn()}
        onSignedOut={vi.fn()}
      />,
    );

    expect(screen.getByText("Add to Home Screen first")).toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "Notifications on this iPhone" })).toBeDisabled();
    expect(requestPermission).not.toHaveBeenCalled();
  });

  it("asks notification permission only on tap and sends only the endpoint", async () => {
    const requestPermission = vi.fn().mockResolvedValue("granted");
    const subscribe = vi.fn().mockResolvedValue({
      endpoint: "https://web.push.apple.com/sub-1",
      toJSON: () => ({ endpoint: "https://web.push.apple.com/sub-1", keys: { auth: "secret" } }),
    });
    vi.stubGlobal("Notification", { permission: "default", requestPermission });
    Object.defineProperty(window.navigator, "serviceWorker", {
      configurable: true,
      value: { ready: Promise.resolve({ pushManager: { subscribe, getSubscription: vi.fn() } }) },
    });
    fetchMock.mockResolvedValueOnce(jsonResponse(200, { ok: true }));
    const onNotificationsChanged = vi.fn();

    render(
      <More
        reminders={[]}
        vapidPublicKey="dGVzdA"
        notificationsEnabled={false}
        connected
        onReminderCompleted={vi.fn()}
        onNotificationsChanged={onNotificationsChanged}
        onSignedOut={vi.fn()}
      />,
    );

    expect(requestPermission).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("switch", { name: "Notifications on this iPhone" }));

    await waitFor(() => {
      expect(onNotificationsChanged).toHaveBeenCalledWith(true);
    });
    expect(requestPermission).toHaveBeenCalledTimes(1);
    expect(subscribe).toHaveBeenCalledTimes(1);
    expect(fetchMock).toHaveBeenCalledWith(
      "/api/push",
      expect.objectContaining({
        method: "POST",
        body: JSON.stringify({ endpoint: "https://web.push.apple.com/sub-1" }),
      }),
    );
  });

  it("shows Blocked when permission is denied and confirms Sign out", async () => {
    vi.stubGlobal("Notification", { permission: "denied", requestPermission: vi.fn() });
    fetchMock
      .mockResolvedValueOnce(jsonResponse(200, { ok: true }))
      .mockResolvedValueOnce(jsonResponse(200, { ok: true }));
    const onReminderCompleted = vi.fn();
    const onSignedOut = vi.fn();

    render(
      <More
        reminders={[REMINDER]}
        vapidPublicKey="dGVzdA"
        notificationsEnabled={false}
        connected
        onReminderCompleted={onReminderCompleted}
        onNotificationsChanged={vi.fn()}
        onSignedOut={onSignedOut}
      />,
    );

    expect(screen.getByText(/Blocked\./)).toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "Notifications on this iPhone" })).toBeDisabled();

    fireEvent.click(screen.getByRole("checkbox", { name: /Check retry checks/ }));
    await waitFor(() => {
      expect(onReminderCompleted).toHaveBeenCalledWith(5);
    });

    fireEvent.click(screen.getByRole("button", { name: /Sign out/ }));
    expect(screen.getByRole("dialog", { name: "Sign out of this iPhone?" })).toBeInTheDocument();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Cancel" }));

    fireEvent.click(screen.getByRole("button", { name: "Sign out" }));
    await waitFor(() => {
      expect(onSignedOut).toHaveBeenCalledTimes(1);
    });
  });

  it("allows notifications without installing on a computer and uses 'this device' wording", () => {
    setStandalone(false);
    setNavigator(LINUX_CHROME_UA, "Linux x86_64", 0);
    const requestPermission = vi.fn().mockResolvedValue("granted");
    vi.stubGlobal("Notification", { permission: "default", requestPermission });
    Object.defineProperty(window.navigator, "serviceWorker", {
      configurable: true,
      value: { ready: Promise.resolve({ pushManager: { subscribe: vi.fn(), getSubscription: vi.fn() } }) },
    });

    const onBackToChat = vi.fn();
    render(
      <More
        reminders={[REMINDER]}
        vapidPublicKey="dGVzdA"
        notificationsEnabled={false}
        connected
        wide
        onBackToChat={onBackToChat}
        onReminderCompleted={vi.fn()}
        onNotificationsChanged={vi.fn()}
        onSignedOut={vi.fn()}
      />,
    );

    expect(screen.queryByText("Add to Home Screen first")).not.toBeInTheDocument();
    const toggle = screen.getByRole("switch", { name: "Notifications on this device" });
    expect(toggle).toBeEnabled();
    expect(screen.getByText("Unpairs this device")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Keyboard" })).toBeInTheDocument();
    expect(screen.getByText("Enter")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Back to chat" }));
    expect(onBackToChat).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole("button", { name: /Sign out/ }));
    expect(screen.getByRole("dialog", { name: "Sign out of this device?" })).toBeInTheDocument();
  });
});
