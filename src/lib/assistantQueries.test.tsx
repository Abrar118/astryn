// @vitest-environment jsdom
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const listenMock = vi.hoisted(() => vi.fn());
const isActiveMock = vi.hoisted(() => vi.fn<(id: string) => boolean>());
const commands = vi.hoisted(() => ({
  assistantStatus: vi.fn(),
  getAssistantSettings: vi.fn(),
  listAttention: vi.fn(),
  getAssistantBrief: vi.fn(),
  listAssistantApprovals: vi.fn(),
  listAssistantReminders: vi.fn(),
  listAssistantMemories: vi.fn(),
  getKnowledgeStatus: vi.fn(),
  assistantHistory: vi.fn(),
  getLabelStats: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({ listen: listenMock }));
vi.mock("@/lib/modules", () => ({
  useModules: () => ({ isActive: isActiveMock }),
}));
vi.mock("@/lib/commands", () => commands);

import {
  ASSISTANT_KEYS,
  otherModelName,
  useApprovals,
  useAssistantEvents,
  useAssistantHistory,
  useAssistantSettings,
  useAssistantStatus,
  useAttention,
  useBrief,
  useLabelStats,
  useMemories,
  useReminders,
} from "./assistantQueries";

function makeClient() {
  return new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
}

function makeWrapper(qc: QueryClient) {
  return function Wrapper({ children }: { children: ReactNode }) {
    return <QueryClientProvider client={qc}>{children}</QueryClientProvider>;
  };
}

function useAllHooks() {
  useAssistantEvents();
  useAssistantStatus();
  useAssistantSettings();
  useAttention();
  useBrief();
  useApprovals();
  useReminders();
  useMemories();
  useAssistantHistory(1);
  useLabelStats();
}

beforeEach(() => {
  listenMock.mockImplementation(() => Promise.resolve(() => undefined));
  commands.assistantStatus.mockResolvedValue({
    enabled: false,
    configured: true,
    router: "off",
    ourModel: "qwen4-35b-a3b",
    ourModelLoaded: false,
    otherModel: null,
  });
  commands.getAssistantSettings.mockResolvedValue({
    enabled: false,
    briefTimes: [],
    idleMinutes: 5,
  });
  commands.listAttention.mockResolvedValue([]);
  commands.getAssistantBrief.mockResolvedValue(null);
  commands.listAssistantApprovals.mockResolvedValue([]);
  commands.listAssistantReminders.mockResolvedValue([]);
  commands.listAssistantMemories.mockResolvedValue([]);
  commands.assistantHistory.mockResolvedValue([]);
  commands.getLabelStats.mockResolvedValue({
    labelled: 0,
    missedUrgent: 0,
    falseAlarms: 0,
    unscored: 0,
  });
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("assistantQueries", () => {
  it("prefixes every query key with assistant", () => {
    for (const entry of Object.values(ASSISTANT_KEYS)) {
      const key = typeof entry === "function" ? entry(1) : entry;
      expect(key[0]).toBe("assistant");
    }
  });

  it("extracts another loaded model name from errors", () => {
    expect(otherModelName("Another model is loaded: qwen2.5-32b")).toBe("qwen2.5-32b");
    expect(otherModelName(new Error("Another model is loaded: llama-3"))).toBe("llama-3");
    expect(otherModelName("Another model is loaded:   ")).toBeNull();
    expect(otherModelName("The model server isn't running.")).toBeNull();
    expect(otherModelName(null)).toBeNull();
    expect(otherModelName(undefined)).toBeNull();
    expect(otherModelName({})).toBeNull();
  });

  it("calls no assistant command or event listener while the llm module is off", async () => {
    isActiveMock.mockReturnValue(false);
    const qc = makeClient();
    renderHook(() => useAllHooks(), { wrapper: makeWrapper(qc) });

    await Promise.resolve();
    for (const fn of Object.values(commands)) {
      expect(fn).not.toHaveBeenCalled();
    }
    expect(listenMock).not.toHaveBeenCalled();
  });

  it("calls only status and settings while the assistant is off", async () => {
    isActiveMock.mockReturnValue(true);
    const qc = makeClient();
    renderHook(() => useAllHooks(), { wrapper: makeWrapper(qc) });

    await waitFor(() => {
      expect(commands.assistantStatus).toHaveBeenCalledTimes(1);
      expect(commands.getAssistantSettings).toHaveBeenCalledTimes(1);
    });
    expect(commands.listAttention).not.toHaveBeenCalled();
    expect(commands.getAssistantBrief).not.toHaveBeenCalled();
    expect(commands.listAssistantApprovals).not.toHaveBeenCalled();
    expect(commands.listAssistantReminders).not.toHaveBeenCalled();
    expect(commands.listAssistantMemories).not.toHaveBeenCalled();
    expect(commands.assistantHistory).not.toHaveBeenCalled();
    expect(commands.getLabelStats).not.toHaveBeenCalled();
  });

  it("calls all assistant data hooks when the llm module and assistant are on", async () => {
    isActiveMock.mockReturnValue(true);
    commands.assistantStatus.mockResolvedValue({
      enabled: true,
      configured: true,
      router: "ready",
      ourModel: "qwen4-35b-a3b",
      ourModelLoaded: true,
      otherModel: null,
    });
    const qc = makeClient();
    renderHook(() => useAllHooks(), { wrapper: makeWrapper(qc) });

    await waitFor(() => {
      expect(commands.listAttention).toHaveBeenCalledTimes(1);
      expect(commands.getAssistantBrief).toHaveBeenCalledTimes(1);
      expect(commands.listAssistantApprovals).toHaveBeenCalledTimes(1);
      expect(commands.listAssistantReminders).toHaveBeenCalledTimes(1);
      expect(commands.listAssistantMemories).toHaveBeenCalledTimes(1);
      expect(commands.assistantHistory).toHaveBeenCalledTimes(1);
      expect(commands.getLabelStats).toHaveBeenCalledTimes(1);
    });
  });

  it("invalidates the right queries on assistant events without duplicating agent-data-changed", async () => {
    isActiveMock.mockReturnValue(true);
    const handlers = new Map<string, () => void>();
    const unlisteners: Array<ReturnType<typeof vi.fn>> = [];
    listenMock.mockImplementation((event: string, cb: () => void) => {
      handlers.set(event, cb);
      const unlisten = vi.fn();
      unlisteners.push(unlisten);
      return Promise.resolve(unlisten);
    });

    const qc = makeClient();
    const invalidateSpy = vi.spyOn(qc, "invalidateQueries");
    const { unmount } = renderHook(() => useAssistantEvents(), { wrapper: makeWrapper(qc) });

    await waitFor(() => {
      expect(handlers.has("assistant-brief-changed")).toBe(true);
      expect(handlers.has("assistant-approvals-changed")).toBe(true);
    });
    expect(handlers.has("agent-data-changed")).toBe(false);

    act(() => {
      handlers.get("assistant-brief-changed")?.();
    });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ASSISTANT_KEYS.brief });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ASSISTANT_KEYS.attention });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ASSISTANT_KEYS.status });
    expect(invalidateSpy).not.toHaveBeenCalledWith({ queryKey: ASSISTANT_KEYS.approvals });

    invalidateSpy.mockClear();
    act(() => {
      handlers.get("assistant-approvals-changed")?.();
    });
    expect(invalidateSpy).toHaveBeenCalledTimes(1);
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ASSISTANT_KEYS.approvals });

    unmount();
    await waitFor(() => {
      for (const unlisten of unlisteners) {
        expect(unlisten).toHaveBeenCalledTimes(1);
      }
    });
  });

  it("ignores listen rejections outside Tauri", async () => {
    isActiveMock.mockReturnValue(true);
    listenMock.mockRejectedValue(new Error("no tauri"));
    const qc = makeClient();
    const { unmount } = renderHook(() => useAssistantEvents(), { wrapper: makeWrapper(qc) });

    await waitFor(() => {
      expect(listenMock).toHaveBeenCalledTimes(3);
    });
    unmount();
  });
});
