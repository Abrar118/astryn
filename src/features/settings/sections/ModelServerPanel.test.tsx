// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ModelServerStatus } from "@/lib/commands";

const isActiveMock = vi.hoisted(() => vi.fn<(id: string) => boolean>());
const toastError = vi.hoisted(() => vi.fn());
const commands = vi.hoisted(() => ({
  modelServerStatus: vi.fn(),
  startModelServer: vi.fn(),
  stopModelServer: vi.fn(),
  chooseLlamaServer: vi.fn(),
  chooseModelsFile: vi.fn(),
  chooseModelsFolder: vi.fn(),
  clearLlamaServer: vi.fn(),
  setModelServerAutostart: vi.fn(),
  loadServerModel: vi.fn(),
  unloadServerModel: vi.fn(),
  setAssistantModel: vi.fn(),
  errorText: String,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => undefined)),
}));
vi.mock("@/lib/modules", () => ({
  useModules: () => ({ isActive: isActiveMock }),
}));
vi.mock("goey-toast", () => ({
  gooeyToast: { error: toastError, success: vi.fn() },
}));
vi.mock("@/lib/commands", () => commands);

import { ModelServerPanel } from "./ModelServerPanel";

const UNSET: ModelServerStatus = {
  programSet: false,
  modelsSet: false,
  modelsName: null,
  state: "off",
  error: null,
  autostart: true,
  models: [],
  assistantModel: null,
};

const SET_UP: ModelServerStatus = {
  programSet: true,
  modelsSet: true,
  modelsName: "models.ini",
  state: "off",
  error: null,
  autostart: true,
  models: [],
  assistantModel: "m1",
};

function renderPanel() {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={qc}>
      <ModelServerPanel />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  isActiveMock.mockReturnValue(true);
  commands.modelServerStatus.mockResolvedValue(UNSET);
  commands.startModelServer.mockResolvedValue({ ...SET_UP, state: "running" });
  commands.stopModelServer.mockResolvedValue({ ...SET_UP, state: "off" });
  commands.chooseLlamaServer.mockResolvedValue({ ...UNSET, programSet: true });
  commands.chooseModelsFile.mockResolvedValue({ ...UNSET, modelsSet: true, modelsName: "models.ini" });
  commands.chooseModelsFolder.mockResolvedValue({ ...UNSET, modelsSet: true, modelsName: "ggufs" });
  commands.clearLlamaServer.mockResolvedValue(UNSET);
  commands.setModelServerAutostart.mockImplementation((enabled: boolean) =>
    Promise.resolve({ ...SET_UP, autostart: enabled }),
  );
  commands.loadServerModel.mockResolvedValue({ ...SET_UP, state: "running" });
  commands.unloadServerModel.mockResolvedValue({ ...SET_UP, state: "running" });
  commands.setAssistantModel.mockResolvedValue({ ...SET_UP, state: "running", assistantModel: "m2" });
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("ModelServerPanel", () => {
  it("renders nothing while the llm module is off", async () => {
    isActiveMock.mockReturnValue(false);
    const { container } = renderPanel();
    await Promise.resolve();
    expect(container.firstChild).toBeNull();
    expect(commands.modelServerStatus).not.toHaveBeenCalled();
  });

  it("shows the first-time setup rows when program or models are missing", async () => {
    renderPanel();
    expect(
      await screen.findByText(
        "Astryn starts llama.cpp for you. Choose the program and your models once.",
      ),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Choose…" }));
    await waitFor(() => expect(commands.chooseLlamaServer).toHaveBeenCalledTimes(1));

    fireEvent.click(screen.getByRole("button", { name: "Choose list (.ini)…" }));
    await waitFor(() => expect(commands.chooseModelsFile).toHaveBeenCalledTimes(1));

    fireEvent.click(screen.getByRole("button", { name: "Choose folder…" }));
    await waitFor(() => expect(commands.chooseModelsFolder).toHaveBeenCalledTimes(1));
  });

  it("shows Off, error text, Start, autostart switch, and Remove when set up", async () => {
    commands.modelServerStatus.mockResolvedValue({
      ...SET_UP,
      error: "The model server stopped while starting: out of memory",
    });
    renderPanel();

    expect(await screen.findByRole("status")).toHaveTextContent("Off");
    expect(screen.getByRole("alert")).toHaveTextContent("out of memory");
    expect(
      screen.getByText("Also for scheduled briefs. It stops when Astryn closes."),
    ).toBeInTheDocument();

    const autostart = screen.getByRole("switch", {
      name: "Start it when the assistant needs it",
    });
    expect(autostart).toBeChecked();
    fireEvent.click(autostart);
    await waitFor(() => expect(commands.setModelServerAutostart).toHaveBeenCalledWith(false));

    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() => expect(commands.startModelServer).toHaveBeenCalledTimes(1));

    fireEvent.click(screen.getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(commands.clearLlamaServer).toHaveBeenCalledTimes(1));
  });

  it("shows Starting state with disabled button", async () => {
    commands.modelServerStatus.mockResolvedValue({ ...SET_UP, state: "starting" });
    renderPanel();

    expect(await screen.findByRole("status")).toHaveTextContent("Starting…");
    expect(screen.getByRole("button", { name: "Starting…" })).toBeDisabled();
  });

  it("shows Running state, Stop button, and model actions", async () => {
    const runningModels: ModelServerStatus = {
      ...SET_UP,
      state: "running",
      assistantModel: "m1",
      models: [
        { id: "m1", state: "loaded" },
        { id: "m2", state: "unloaded" },
        { id: "m3", state: "loading" },
        { id: "m4", state: "failed" },
      ],
    };
    commands.modelServerStatus.mockResolvedValue(runningModels);
    commands.unloadServerModel.mockResolvedValue(runningModels);
    commands.loadServerModel.mockResolvedValue(runningModels);
    commands.setAssistantModel.mockResolvedValue({ ...runningModels, assistantModel: "m2" });
    renderPanel();

    expect(await screen.findByRole("status")).toHaveTextContent("Running");
    expect(screen.getByText("Loaded")).toBeInTheDocument();
    expect(screen.getByText("Not loaded")).toBeInTheDocument();
    expect(screen.getAllByText("Loading").length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText("Failed")).toBeInTheDocument();
    expect(screen.getByText("Used by the assistant")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Unload" }));
    await waitFor(() => expect(commands.unloadServerModel).toHaveBeenCalledWith("m1"));

    fireEvent.click(screen.getAllByRole("button", { name: "Load" })[0]);
    await waitFor(() => expect(commands.loadServerModel).toHaveBeenCalledWith("m2"));

    fireEvent.click(screen.getAllByRole("button", { name: "Use for assistant" })[0]);
    await waitFor(() => expect(commands.setAssistantModel).toHaveBeenCalledWith("m2"));

    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    await waitFor(() => expect(commands.stopModelServer).toHaveBeenCalledTimes(1));
  });

  it("shows outside server without Start or Stop buttons", async () => {
    commands.modelServerStatus.mockResolvedValue({
      ...SET_UP,
      state: "outside",
      models: [{ id: "m1", state: "loaded" }],
    });
    renderPanel();

    expect(await screen.findByRole("status")).toHaveTextContent(
      "Running, started outside Astryn",
    );
    expect(screen.queryByRole("button", { name: "Start" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Stop" })).toBeNull();
  });
});
