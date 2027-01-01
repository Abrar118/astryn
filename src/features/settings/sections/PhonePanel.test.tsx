// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { PhoneDevice, PhoneStatus } from "@/lib/commands";

const isActiveMock = vi.hoisted(() => vi.fn<(id: string) => boolean>());
const toastError = vi.hoisted(() => vi.fn());
const toastSuccess = vi.hoisted(() => vi.fn());
const listenMock = vi.hoisted(() => vi.fn());
const commands = vi.hoisted(() => ({
  getPhoneStatus: vi.fn(),
  setPhoneAccess: vi.fn(),
  startPhonePairing: vi.fn(),
  cancelPhonePairing: vi.fn(),
  listPhones: vi.fn(),
  removePhone: vi.fn(),
  removeAllPhones: vi.fn(),
  getTailscaleStatus: vi.fn(),
  setTailscaleServe: vi.fn(),
  errorText: String,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: listenMock,
}));
vi.mock("@/lib/modules", () => ({
  useModules: () => ({ isActive: isActiveMock }),
}));
vi.mock("goey-toast", () => ({
  gooeyToast: { error: toastError, success: toastSuccess },
}));
vi.mock("@/lib/commands", () => commands);

import { PHONE_QUERY_KEY, PhonePanel } from "./PhonePanel";

const baseStatus: PhoneStatus = {
  enabled: true,
  host: "my-pc.tail1234.ts.net",
  running: true,
  problem: null,
  command: "tailscale serve --bg 47822",
  url: "https://my-pc.tail1234.ts.net",
};

const samplePhones: PhoneDevice[] = [
  {
    id: 1,
    name: "iPhone 16",
    createdAt: "2026-12-29T10:00:00Z",
    lastUsedAt: "2026-12-30T10:00:00Z",
    notifications: true,
  },
  {
    id: 2,
    name: "iPad mini",
    createdAt: "2026-12-28T10:00:00Z",
    lastUsedAt: "2026-12-29T12:00:00Z",
    notifications: false,
  },
];

let phoneChangedHandler: (() => void) | null = null;
const clipboardWriteText = vi.fn(() => Promise.resolve());

function renderPanel() {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const utils = render(
    <QueryClientProvider client={qc}>
      <PhonePanel />
    </QueryClientProvider>,
  );
  return { ...utils, qc };
}

beforeEach(() => {
  phoneChangedHandler = null;
  listenMock.mockImplementation((event: string, handler: () => void) => {
    if (event === "phone-changed") {
      phoneChangedHandler = handler;
    }
    return Promise.resolve(() => undefined);
  });
  Object.defineProperty(navigator, "clipboard", {
    value: { writeText: clipboardWriteText },
    configurable: true,
  });
  clipboardWriteText.mockClear();
  isActiveMock.mockReturnValue(true);
  commands.getPhoneStatus.mockResolvedValue(baseStatus);
  commands.getTailscaleStatus.mockResolvedValue({
    installed: true,
    signedIn: true,
    name: "my-pc.tail1234.ts.net",
    serving: "off",
    approvalUrl: null,
  });
  commands.setPhoneAccess.mockImplementation((enabled: boolean, host: string) =>
    Promise.resolve({
      ...baseStatus,
      enabled,
      host,
      running: enabled && host.length > 0,
      problem: null,
      url: host.length > 0 ? `https://${host}` : null,
    }),
  );
  commands.startPhonePairing.mockResolvedValue({
    code: "12345678",
    expiresInSeconds: 300,
  });
  commands.cancelPhonePairing.mockResolvedValue(undefined);
  commands.listPhones.mockResolvedValue([]);
  commands.removePhone.mockResolvedValue(undefined);
  commands.removeAllPhones.mockResolvedValue(undefined);
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.clearAllMocks();
});

describe("PhonePanel", () => {
  it("renders nothing and calls no phone commands while the llm module is off", async () => {
    isActiveMock.mockReturnValue(false);
    const { container } = renderPanel();

    await Promise.resolve();
    expect(container.firstChild).toBeNull();
    expect(commands.getPhoneStatus).not.toHaveBeenCalled();
    expect(commands.listPhones).not.toHaveBeenCalled();
    expect(listenMock).not.toHaveBeenCalled();
  });

  it.each<[string, PhoneStatus, string, string | undefined]>([
    [
      "assistant off",
      { ...baseStatus, running: false, problem: "assistant_off" },
      "The assistant is off",
      "Turn on the assistant above to allow your phone and other computers.",
    ],
    [
      "no host",
      { ...baseStatus, host: "", running: false, problem: "no_host", url: null },
      "Add your PC's Tailscale name",
      "Save a name ending in .ts.net to start phone and computer access.",
    ],
    [
      "port in use",
      { ...baseStatus, running: false, problem: "port_in_use" },
      "Port 47822 is already in use",
      "Close the program using port 47822, then turn access off and on.",
    ],
    [
      "disabled",
      { ...baseStatus, enabled: false, running: false, problem: null },
      "Phone and computer access is off",
      undefined,
    ],
    [
      "running",
      baseStatus,
      "Ready for your phone and other computers",
      "https://my-pc.tail1234.ts.net",
    ],
    [
      "enabled but not running",
      { ...baseStatus, running: false, problem: null },
      "Phone and computer access isn't running",
      undefined,
    ],
  ])("shows the readout for %s", async (_name, status, expectedText, expectedDetail) => {
    commands.getPhoneStatus.mockResolvedValue(status);
    renderPanel();

    const readout = await screen.findByRole("status");
    expect(readout).toHaveTextContent(expectedText);
    if (expectedDetail) {
      expect(screen.getByText(expectedDetail)).toBeInTheDocument();
    }
    expect(screen.getByText("Your PC must be on and awake.")).toBeInTheDocument();
    expect(screen.getByText("tailscale serve --bg 47822")).toBeInTheDocument();
  });

  it("disables Allow phone and other computers until a host is saved, but always lets it turn off", async () => {
    commands.getPhoneStatus.mockResolvedValue({
      ...baseStatus,
      enabled: false,
      host: "",
      running: false,
      problem: null,
      url: null,
    });
    renderPanel();

    const offNoHost = await screen.findByRole("switch", { name: "Allow phone and other computers" });
    expect(offNoHost).toBeDisabled();
    expect(
      screen.getByText(
        "The full name from the Tailscale app, for example my-pc.tail1234.ts.net. Changing this name signs out all paired phones and computers.",
      ),
    ).toBeInTheDocument();
    expect(screen.getByPlaceholderText("my-pc.tail1234.ts.net")).toBeInTheDocument();
    cleanup();

    commands.getPhoneStatus.mockResolvedValue({
      ...baseStatus,
      enabled: true,
      host: "",
      running: false,
      problem: "no_host",
      url: null,
    });
    renderPanel();

    const onNoHost = await screen.findByRole("switch", { name: "Allow phone and other computers" });
    expect(onNoHost).toBeEnabled();
    expect(onNoHost).toBeChecked();
    fireEvent.click(onNoHost);

    await waitFor(() => {
      expect(commands.setPhoneAccess).toHaveBeenCalledWith(false, "");
    });
  });

  it("saves the Tailscale name and copies the exact tailscale serve command", async () => {
    renderPanel();

    const input = await screen.findByLabelText("Tailscale name");
    fireEvent.change(input, { target: { value: "new-pc.tail9999.ts.net" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => {
      expect(commands.setPhoneAccess).toHaveBeenCalledWith(true, "new-pc.tail9999.ts.net");
    });

    fireEvent.click(screen.getByRole("button", { name: "Copy" }));
    await waitFor(() => {
      expect(clipboardWriteText).toHaveBeenCalledWith("tailscale serve --bg 47822");
    });
  });

  it("shows the pairing code in two groups of four and hides it after 5 minutes", async () => {
    const localSetItem = vi.spyOn(Storage.prototype, "setItem");
    try {
      renderPanel();

      const pairBtn = await screen.findByRole("button", { name: "Pair a phone or computer" });
      vi.useFakeTimers();
      await act(async () => {
        fireEvent.click(pairBtn);
        await Promise.resolve();
      });

      expect(screen.getByLabelText("Pairing code")).toHaveTextContent("1234 5678");
      expect(screen.getByText("Expires in 5:00")).toBeInTheDocument();
      expect(clipboardWriteText).not.toHaveBeenCalled();
      expect(toastSuccess).not.toHaveBeenCalled();
      expect(toastError).not.toHaveBeenCalled();
      expect(localSetItem).not.toHaveBeenCalled();

      act(() => {
        vi.advanceTimersByTime(60_000);
      });
      expect(screen.getByText("Expires in 4:00")).toBeInTheDocument();

      act(() => {
        vi.advanceTimersByTime(240_000);
      });
      expect(screen.queryByLabelText("Pairing code")).not.toBeInTheDocument();
    } finally {
      localSetItem.mockRestore();
    }
  });

  it("hides the pairing code and refreshes status/devices on phone-changed after pairing", async () => {
    const { qc } = renderPanel();
    const invalidateSpy = vi.spyOn(qc, "invalidateQueries");

    const pairBtn = await screen.findByRole("button", { name: "Pair a phone or computer" });
    await waitFor(() => {
      expect(phoneChangedHandler).not.toBeNull();
    });

    fireEvent.click(pairBtn);
    expect(await screen.findByLabelText("Pairing code")).toHaveTextContent("1234 5678");

    act(() => {
      phoneChangedHandler?.();
    });

    await waitFor(() => {
      expect(screen.queryByLabelText("Pairing code")).not.toBeInTheDocument();
    });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: PHONE_QUERY_KEY });
  });

  it("cancels an active pairing code", async () => {
    renderPanel();

    const pairBtn = await screen.findByRole("button", { name: "Pair a phone or computer" });
    fireEvent.click(pairBtn);
    expect(await screen.findByLabelText("Pairing code")).toHaveTextContent("1234 5678");

    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() => {
      expect(commands.cancelPhonePairing).toHaveBeenCalledTimes(1);
    });
    await waitFor(() => {
      expect(screen.queryByLabelText("Pairing code")).not.toBeInTheDocument();
    });
  });

  it("requires two clicks for Remove and Remove all", async () => {
    commands.listPhones.mockResolvedValue(samplePhones);
    renderPanel();

    expect(await screen.findByText("iPhone 16")).toBeInTheDocument();
    expect(screen.getByText(/Notifications on/)).toBeInTheDocument();
    expect(screen.getByText(/Notifications off/)).toBeInTheDocument();

    const removeFirst = screen.getByRole("button", { name: "Remove iPhone 16" });
    fireEvent.click(removeFirst);
    expect(commands.removePhone).not.toHaveBeenCalled();

    const confirmFirst = screen.getByRole("button", { name: "Remove iPhone 16?" });
    fireEvent.click(confirmFirst);
    await waitFor(() => {
      expect(commands.removePhone).toHaveBeenCalledWith(1);
    });

    const removeAllBtn = screen.getByRole("button", { name: "Remove all" });
    await waitFor(() => {
      expect(removeAllBtn).toBeEnabled();
    });
    fireEvent.click(removeAllBtn);
    expect(commands.removeAllPhones).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Remove all?" }));
    await waitFor(() => {
      expect(commands.removeAllPhones).toHaveBeenCalledTimes(1);
    });
  });

  it("turns Tailscale serve on from the app", async () => {
    commands.setTailscaleServe.mockResolvedValue({
      installed: true,
      signedIn: true,
      name: "my-pc.tail1234.ts.net",
      serving: "astryn",
      approvalUrl: null,
    });
    renderPanel();
    fireEvent.click(await screen.findByRole("button", { name: "Turn on" }));
    expect(await screen.findByRole("button", { name: "Turn off" })).toBeInTheDocument();
    expect(commands.setTailscaleServe).toHaveBeenCalledWith(true);
  });
});
