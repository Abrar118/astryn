// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

vi.mock("@/lib/modules", () => ({ useModules: () => ({ isActive: () => true }) }));

const cmd = vi.hoisted(() => ({
  getLangfuseSettings: vi.fn(),
  setLangfuseSettings: vi.fn(),
  sendLangfuseTestTrace: vi.fn(),
  removeLangfuseKeys: vi.fn(),
  errorText: (e: unknown) => String(e),
}));
vi.mock("@/lib/commands", () => cmd);

import { LangfusePanel } from "./LangfusePanel";

afterEach(cleanup);

const saved = {
  enabled: false,
  host: "https://cloud.langfuse.com",
  publicKey: "pk-lf-1",
  hasSecretKey: true,
  lastError: null,
};

describe("LangfusePanel", () => {
  it("is off by default and switches on without resending the keys", async () => {
    cmd.getLangfuseSettings.mockResolvedValue(saved);
    cmd.setLangfuseSettings.mockResolvedValue({ ...saved, enabled: true });
    render(
      <QueryClientProvider client={new QueryClient()}>
        <LangfusePanel />
      </QueryClientProvider>,
    );

    const toggle = await screen.findByRole<HTMLInputElement>("switch");
    expect(toggle.checked).toBe(false);
    expect(screen.getByLabelText<HTMLInputElement>("Secret key").value).toBe("");

    fireEvent.click(toggle);
    await waitFor(() =>
      expect(cmd.setLangfuseSettings).toHaveBeenCalledWith({
        enabled: true,
        host: saved.host,
        publicKey: "",
        secretKey: "",
      }),
    );
    await waitFor(() => expect(toggle.checked).toBe(true));
  });
});
