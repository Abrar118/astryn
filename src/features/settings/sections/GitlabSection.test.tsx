// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const cmd = vi.hoisted(() => ({
  getGitlabStatus: vi.fn(),
  setGitlabHost: vi.fn(async () => undefined),
  listModules: vi.fn(async () => ({
    modules: [{ id: "gitlab", kind: "provider", enabled: true, available: true, missing: [] }],
    onboarded: true,
    disabledScreens: [],
  })),
  errorText: (e: unknown) => String(e),
}));
vi.mock("@/lib/commands", () => cmd);
vi.mock("goey-toast", () => ({ gooeyToast: { success: vi.fn(), error: vi.fn() } }));

import { GitlabSection } from "./GitlabSection";

afterEach(() => {
  cleanup();
  cmd.getGitlabStatus.mockReset();
  cmd.setGitlabHost.mockClear();
});

function renderIt() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <GitlabSection />
    </QueryClientProvider>,
  );
}

describe("GitlabSection", () => {
  it("tells the user to install glab when it is missing, and can check again", async () => {
    cmd.getGitlabStatus.mockResolvedValue({ state: "not_configured", problem: "glab_missing", host: null, hosts: [] });
    renderIt();
    expect(await screen.findByText("glab not found")).toBeInTheDocument();
    expect(screen.getByText("Install the GitLab CLI: brew install glab")).toBeInTheDocument();
    expect(screen.queryByLabelText("GitLab host")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Check again" }));
    await waitFor(() => expect(cmd.getGitlabStatus).toHaveBeenCalledTimes(2));
  });

  it("asks for glab auth login when glab is installed but logged out", async () => {
    cmd.getGitlabStatus.mockResolvedValue({ state: "not_configured", problem: "not_logged_in", host: null, hosts: [] });
    renderIt();
    expect(await screen.findByText("glab isn't logged in")).toBeInTheDocument();
    expect(screen.getByText(/glab auth login/)).toBeInTheDocument();
  });

  it("shows the user and host once connected, with no picker for a single host", async () => {
    cmd.getGitlabStatus.mockResolvedValue({ state: "connected", login: "me", host: null, hosts: ["gitlab.com"] });
    renderIt();
    expect(await screen.findByText("Connected as me")).toBeInTheDocument();
    expect(screen.getByText("glab's default host")).toBeInTheDocument();
    expect(screen.queryByLabelText("GitLab host")).toBeNull();
  });

  it("offers a host picker when glab knows several hosts and applies the choice", async () => {
    cmd.getGitlabStatus.mockResolvedValue({
      state: "connected",
      login: "me",
      host: null,
      hosts: ["gitlab.com", "git.example.com"],
    });
    renderIt();
    const select = (await screen.findByLabelText("GitLab host")) as HTMLSelectElement;
    expect(select.value).toBe("");
    fireEvent.change(select, { target: { value: "git.example.com" } });
    await waitFor(() => expect(cmd.setGitlabHost).toHaveBeenCalledWith("git.example.com"));
  });
});
