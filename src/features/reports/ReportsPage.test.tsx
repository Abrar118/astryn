// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AssistantStatus } from "@/lib/commands";

const setActiveView = vi.hoisted(() => vi.fn());
const requestSettingsSection = vi.hoisted(() => vi.fn());
const generateMock = vi.hoisted(() => vi.fn());
const llmOn = vi.hoisted(() => ({ current: true }));
const assistantState = vi.hoisted(() => ({
  data: {
    enabled: false,
    configured: false,
    router: "off",
    ourModel: null,
    ourModelLoaded: false,
    otherModel: null,
  } as AssistantStatus | undefined,
  isLoading: false,
}));

vi.mock("@/lib/modules", () => ({
  useModules: () => ({ isActive: (id: string) => id === "llm" && llmOn.current }),
}));
vi.mock("@/lib/assistantQueries", () => ({
  useAssistantStatus: () => assistantState,
}));
vi.mock("@/lib/tabs", () => ({
  useWorkspace: () => ({ setActiveView }),
}));
vi.mock("@/lib/workweek", () => ({
  useWorkdays: () => [0, 1, 2, 3, 4],
}));
vi.mock("@/features/settings/settingsSection", () => ({
  requestSettingsSection,
}));
vi.mock("@/lib/reportsStore", () => ({
  cancel: vi.fn(),
  generate: generateMock,
  setDraft: vi.fn(),
  useReportSlot: () => ({ phase: "idle", draft: "", result: null, genId: 0 }),
}));
vi.mock("./ReportSectionsPicker", () => ({
  ReportSectionsPicker: () => null,
  useReportSections: () => ({
    data: [{ id: "tasks.done", label: "Completed", group: "Tasks", selected: true }],
  }),
}));
vi.mock("goey-toast", () => ({
  gooeyToast: { success: vi.fn(), error: vi.fn() },
}));

import { ReportsPage } from "./ReportsPage";

function renderPage() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <ReportsPage />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  llmOn.current = true;
  assistantState.isLoading = false;
  assistantState.data = {
    enabled: false,
    configured: false,
    router: "off",
    ourModel: null,
    ourModelLoaded: false,
    otherModel: null,
  };
  setActiveView.mockReset();
  requestSettingsSection.mockReset();
  generateMock.mockReset().mockResolvedValue(undefined);
});

afterEach(cleanup);

describe("ReportsPage", () => {
  it("shows plain facts with a link to Assistant settings when the assistant is off, and still generates", async () => {
    renderPage();

    expect(screen.getByText("written by")).toBeInTheDocument();
    expect(screen.getByText(/plain facts/i)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "turn on the assistant" }));
    expect(requestSettingsSection).toHaveBeenCalledWith("ai");
    expect(setActiveView).toHaveBeenCalledWith("settings");

    fireEvent.click(screen.getByRole("button", { name: "Generate" }));
    await waitFor(() => expect(generateMock).toHaveBeenCalledTimes(1));
  });

  it("shows plain facts when the llm module is off", () => {
    llmOn.current = false;
    assistantState.data = {
      enabled: true,
      configured: true,
      router: "ready",
      ourModel: "qwen4-35b-a3b",
      ourModelLoaded: true,
      otherModel: null,
    };
    renderPage();

    expect(screen.getByText(/plain facts/i)).toBeInTheDocument();
    expect(screen.queryByText("qwen4-35b-a3b")).toBeNull();
  });

  it("shows the model name when the assistant is on and configured", () => {
    assistantState.data = {
      enabled: true,
      configured: true,
      router: "ready",
      ourModel: "qwen4-35b-a3b",
      ourModelLoaded: true,
      otherModel: null,
    };
    renderPage();

    expect(screen.getByText("written by")).toBeInTheDocument();
    expect(screen.getByText("qwen4-35b-a3b")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "turn on the assistant" })).toBeNull();
  });
});
