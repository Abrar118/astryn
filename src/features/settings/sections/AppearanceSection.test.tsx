// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const api = vi.hoisted(() => ({ get: vi.fn(), set: vi.fn() }));
const toastError = vi.hoisted(() => vi.fn());
vi.mock("@/lib/commands", () => ({ getKeepRunning: api.get, setKeepRunning: api.set, errorText: String }));
vi.mock("goey-toast", () => ({ gooeyToast: { error: toastError } }));

import { AppearanceSection } from "./AppearanceSection";

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

async function toggle() {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <AppearanceSection />
    </QueryClientProvider>,
  );
  const control = await screen.findByRole("switch", { name: "Keep running when the window is closed" });
  fireEvent.click(control);
  return control;
}

describe("AppearanceSection: closing the window", () => {
  it("turns keeping Astryn running off", async () => {
    api.get.mockResolvedValue(true);
    api.set.mockResolvedValue(false);
    const control = await toggle();
    expect(api.set).toHaveBeenCalledWith(false);
    await waitFor(() => expect(control).not.toBeChecked());
    expect(toastError).not.toHaveBeenCalled();
  });

  it("stays off and says so when the desktop has no tray", async () => {
    api.get.mockResolvedValue(false);
    api.set.mockResolvedValue(false);
    const control = await toggle();
    await waitFor(() => expect(toastError).toHaveBeenCalled());
    expect(control).not.toBeChecked();
  });
});
