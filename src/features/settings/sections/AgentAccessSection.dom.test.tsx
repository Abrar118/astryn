// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const status = { enabled: true, readWrite: false, chat: false, mail: false, port: 1, listening: true, command: "astryn", args: ["--mcp"] };
const setMcpAccess = vi.hoisted(() => vi.fn());
vi.mock("@/lib/commands", () => ({
  getMcpStatus: () => Promise.resolve(status),
  setMcpAccess,
  regenerateMcpToken: vi.fn(),
  errorText: String,
}));
vi.mock("goey-toast", () => ({ gooeyToast: { error: vi.fn(), success: vi.fn() } }));

import { AgentAccessSection } from "./AgentAccessSection";

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

it("asks for Google Chat separately and changes only that", async () => {
  setMcpAccess.mockResolvedValue({ ...status, chat: true });
  render(
    <QueryClientProvider client={new QueryClient()}>
      <AgentAccessSection />
    </QueryClientProvider>,
  );
  const chat = await screen.findByRole("switch", { name: "Allow agents to read Google Chat mentions" });
  expect(chat).not.toBeChecked();
  fireEvent.click(chat);
  expect(setMcpAccess).toHaveBeenCalledWith({ enabled: true, readWrite: false, chat: true, mail: false });
  await waitFor(() => expect(chat).toBeChecked());
  expect(screen.getByRole("switch", { name: "Allow agents to make changes" })).not.toBeChecked();
  expect(screen.getByRole("switch", { name: "Allow agents to read mail" })).not.toBeChecked();
});

it("asks for mail separately and changes only that", async () => {
  setMcpAccess.mockResolvedValue({ ...status, mail: true });
  render(
    <QueryClientProvider client={new QueryClient()}>
      <AgentAccessSection />
    </QueryClientProvider>,
  );
  const mail = await screen.findByRole("switch", { name: "Allow agents to read mail" });
  expect(mail).not.toBeChecked();
  fireEvent.click(mail);
  expect(setMcpAccess).toHaveBeenCalledWith({ enabled: true, readWrite: false, chat: false, mail: true });
  await waitFor(() => expect(mail).toBeChecked());
  expect(screen.getByRole("switch", { name: "Allow agents to make changes" })).not.toBeChecked();
  expect(screen.getByRole("switch", { name: "Allow agents to read Google Chat mentions" })).not.toBeChecked();
});
