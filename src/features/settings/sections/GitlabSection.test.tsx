// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const cmd = vi.hoisted(() => ({
  getGitlabStatus: vi.fn(),
  setGitlabConnection: vi.fn(),
  clearGitlabConnection: vi.fn(async () => undefined),
  listModules: vi.fn(async () => ({
    modules: [{ id: "gitlab", kind: "provider", enabled: true, available: true, missing: [] }],
    onboarded: true,
    disabledScreens: [],
  })),
  errorText: (e: unknown) => String(e),
}));
const opener = vi.hoisted(() => ({ openUrl: vi.fn(async () => undefined) }));
vi.mock("@/lib/commands", () => cmd);
vi.mock("@tauri-apps/plugin-opener", () => opener);
vi.mock("goey-toast", () => ({ gooeyToast: { success: vi.fn(), error: vi.fn() } }));

import { GitlabSection, normalizeGitlabHost } from "./GitlabSection";

afterEach(() => {
  cleanup();
  cmd.getGitlabStatus.mockReset();
  cmd.setGitlabConnection.mockReset();
  cmd.clearGitlabConnection.mockClear();
  opener.openUrl.mockClear();
});

function renderIt() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <GitlabSection />
    </QueryClientProvider>,
  );
}

describe("normalizeGitlabHost", () => {
  it("normalizes blank, https, and trailing slash and rejects invalid hosts", () => {
    expect(normalizeGitlabHost("")).toBe("gitlab.com");
    expect(normalizeGitlabHost("  https://Git.Example.com/ ")).toBe("git.example.com");
    expect(normalizeGitlabHost("gitlab.internal:8443")).toBe("gitlab.internal:8443");
    expect(normalizeGitlabHost("http://gitlab.com")).toBeNull();
    expect(normalizeGitlabHost("https://gitlab.com//")).toBeNull();
    expect(normalizeGitlabHost("gitlab.com/group")).toBeNull();
    expect(normalizeGitlabHost("gitlab.com:")).toBeNull();
    expect(normalizeGitlabHost("-bad")).toBeNull();
  });
});

describe("GitlabSection", () => {
  it("prefills the saved host, saves host and token, and clears the token field immediately", async () => {
    cmd.getGitlabStatus.mockResolvedValue({ state: "not_configured", host: "git.example.com" });
    cmd.setGitlabConnection.mockResolvedValue({
      state: "connected",
      login: "me",
      host: "git.example.com",
    });
    renderIt();
    expect(await screen.findByText("Not connected")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Check again" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Clear token" })).toBeNull();

    const host = screen.getByLabelText("GitLab address") as HTMLInputElement;
    const token = screen.getByLabelText("Access token") as HTMLInputElement;
    expect(host.value).toBe("git.example.com");

    fireEvent.change(token, { target: { value: " glpat-secret " } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(token.value).toBe("");
    await waitFor(() =>
      expect(cmd.setGitlabConnection).toHaveBeenCalledWith("git.example.com", "glpat-secret"),
    );
    expect(await screen.findByText("Connected as me")).toBeInTheDocument();
  });

  it("shows rejected state with actions to check again or clear token", async () => {
    cmd.getGitlabStatus.mockResolvedValue({ state: "rejected", host: "gitlab.com" });
    renderIt();
    expect(
      await screen.findByText("GitLab rejected the token. Save a new one below."),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Check again" }));
    await waitFor(() => expect(cmd.getGitlabStatus).toHaveBeenCalledTimes(2));
    fireEvent.click(screen.getByRole("button", { name: "Clear token" }));
    await waitFor(() => expect(cmd.clearGitlabConnection).toHaveBeenCalledTimes(1));
  });

  it("opens the personal access token page only for a valid host", async () => {
    cmd.getGitlabStatus.mockResolvedValue({ state: "not_configured", host: "gitlab.com" });
    renderIt();
    expect(await screen.findByText("Not connected")).toBeInTheDocument();

    const host = screen.getByLabelText("GitLab address");
    const createBtn = screen.getByRole("button", { name: "Create a token" });
    fireEvent.change(host, { target: { value: "https://git.example.com/" } });
    expect(createBtn).not.toBeDisabled();
    fireEvent.click(createBtn);
    expect(opener.openUrl).toHaveBeenCalledWith(
      "https://git.example.com/-/user_settings/personal_access_tokens",
    );

    fireEvent.change(host, { target: { value: "http://evil.example" } });
    expect(createBtn).toBeDisabled();
    fireEvent.click(createBtn);
    expect(opener.openUrl).toHaveBeenCalledTimes(1);
  });
});
