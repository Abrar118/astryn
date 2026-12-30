// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AssistantProject } from "@/lib/commands";

const isActiveMock = vi.hoisted(() => vi.fn<(id: string) => boolean>());
const toastError = vi.hoisted(() => vi.fn());
const toastSuccess = vi.hoisted(() => vi.fn());
const commands = vi.hoisted(() => ({
  listAssistantProjects: vi.fn(),
  addAssistantProject: vi.fn(),
  removeAssistantProject: vi.fn(),
  errorText: String,
}));

vi.mock("@/lib/modules", () => ({
  useModules: () => ({ isActive: isActiveMock }),
}));
vi.mock("goey-toast", () => ({
  gooeyToast: { error: toastError, success: toastSuccess },
}));
vi.mock("@/lib/commands", () => commands);

import { ProjectsPanel } from "./ProjectsPanel";

function renderPanel() {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={qc}>
      <ProjectsPanel />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  isActiveMock.mockReturnValue(true);
  commands.listAssistantProjects.mockResolvedValue([]);
  commands.addAssistantProject.mockResolvedValue(null);
  commands.removeAssistantProject.mockResolvedValue(undefined);
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("ProjectsPanel", () => {
  it("renders nothing and does not query while the llm module is off", async () => {
    isActiveMock.mockReturnValue(false);
    const { container } = renderPanel();

    await Promise.resolve();
    expect(container.firstChild).toBeNull();
    expect(commands.listAssistantProjects).not.toHaveBeenCalled();
  });

  it("lists projects, opens the folder dialog to add one, and removes one", async () => {
    const project: AssistantProject = {
      id: 3,
      name: "astryn",
      path: "/work/astryn",
      createdAt: "2026-12-30T09:00:00Z",
    };
    commands.listAssistantProjects.mockResolvedValue([project]);
    commands.addAssistantProject.mockResolvedValue(project);

    renderPanel();

    expect(await screen.findByText("astryn")).toBeInTheDocument();
    expect(screen.getByText("/work/astryn")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Add folder…" }));
    await waitFor(() => {
      expect(commands.addAssistantProject).toHaveBeenCalledWith();
    });
    expect(toastSuccess).toHaveBeenCalledWith("Added astryn");

    fireEvent.click(screen.getByRole("button", { name: "Remove astryn" }));
    await waitFor(() => {
      expect(commands.removeAssistantProject).toHaveBeenCalledWith(3);
    });
  });

  it("shows a toast when adding fails and disables adding at 20 projects", async () => {
    commands.addAssistantProject.mockRejectedValueOnce("That folder isn't a Git repository (missing .git).");
    renderPanel();

    expect(await screen.findByText("No projects added yet.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Add folder…" }));
    await waitFor(() => {
      expect(toastError).toHaveBeenCalledWith("Couldn't add the project", {
        description: "That folder isn't a Git repository (missing .git).",
      });
    });
    cleanup();

    const twenty: AssistantProject[] = Array.from({ length: 20 }, (_, i) => ({
      id: i + 1,
      name: `repo-${i}`,
      path: `/work/repo-${i}`,
      createdAt: "2026-12-30T09:00:00Z",
    }));
    commands.listAssistantProjects.mockResolvedValue(twenty);
    renderPanel();

    expect(await screen.findByText("repo-19")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Add folder…" })).toBeDisabled();
  });
});
