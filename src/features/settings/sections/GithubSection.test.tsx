// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";

const cmd = vi.hoisted(() => ({
  getGithubStatus: vi.fn(),
  getGithubClientId: vi.fn(),
  startGithubSignIn: vi.fn(),
  pollGithubSignIn: vi.fn(),
  cancelGithubSignIn: vi.fn(),
  setGithubToken: vi.fn(),
  clearGithubToken: vi.fn(),
  testGithubConnection: vi.fn(),
  errorText: (e: unknown) => String(e),
}));
const clearGithubQueries = vi.hoisted(() => vi.fn());
const openUrl = vi.hoisted(() => vi.fn());
const toast = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn() }));
vi.mock("@/lib/commands", () => cmd);
vi.mock("@/lib/queries", () => ({ clearGithubQueries }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl }));
vi.mock("goey-toast", () => ({ gooeyToast: toast }));

import { GithubSection } from "./GithubSection";

function wrapper({ children }: { children: ReactNode }) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return <QueryClientProvider client={qc}>{children}</QueryClientProvider>;
}

const CID = "Ov23liTestClient1";
const code = {
  userCode: "WDJB-MJHT",
  verificationUri: "https://github.com/login/device",
  expiresIn: 900,
  interval: 1,
};

beforeEach(() => {
  cmd.getGithubStatus.mockResolvedValue({ state: "not_configured" });
  cmd.getGithubClientId.mockResolvedValue(null);
  cmd.cancelGithubSignIn.mockResolvedValue(undefined);
  cmd.setGithubToken.mockResolvedValue(undefined);
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  vi.useRealTimers();
});

async function startFirstConnect() {
  render(<GithubSection />, { wrapper });
  const input = await screen.findByLabelText(/^client id$/i);
  fireEvent.change(input, { target: { value: ` ${CID} ` } });
  fireEvent.click(screen.getByRole("button", { name: /connect github/i }));
  await screen.findByText("WDJB-MJHT");
}

describe("GithubSection", () => {
  it("first connect sends the trimmed client ID and shows the code", async () => {
    cmd.startGithubSignIn.mockResolvedValue(code);
    cmd.pollGithubSignIn.mockResolvedValue({ state: "pending", interval: 60 });
    render(<GithubSection />, { wrapper });
    const input = await screen.findByLabelText(/^client id$/i);
    fireEvent.click(screen.getByRole("button", { name: /new github oauth app/i }));
    expect(openUrl).toHaveBeenCalledWith("https://github.com/settings/applications/new");

    fireEvent.change(input, { target: { value: ` ${CID} ` } });
    fireEvent.click(screen.getByRole("button", { name: /connect github/i }));
    expect(await screen.findByText("WDJB-MJHT")).toBeTruthy();
    expect(screen.getByLabelText(/github verification code/i)).toBeTruthy();
    expect(cmd.startGithubSignIn).toHaveBeenCalledWith(CID);

    fireEvent.click(screen.getByRole("button", { name: /open github/i }));
    expect(openUrl).toHaveBeenCalledWith("https://github.com/login/device");
  });

  it("offers one-click connect with a saved client ID", async () => {
    cmd.getGithubClientId.mockResolvedValue(CID);
    cmd.startGithubSignIn.mockResolvedValue(code);
    cmd.pollGithubSignIn.mockResolvedValue({ state: "pending", interval: 60 });
    render(<GithubSection />, { wrapper });

    const connect = await screen.findByRole("button", { name: /connect github/i });
    expect(screen.queryByLabelText(/^client id$/i)).toBeNull();
    expect(screen.getByRole("button", { name: /use another client id/i })).toBeTruthy();

    fireEvent.click(connect);
    await screen.findByText("WDJB-MJHT");
    expect(cmd.startGithubSignIn).toHaveBeenCalledWith(null);
  });

  it("polls pending then connected, clears caches, and toasts the login", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    cmd.startGithubSignIn.mockResolvedValue(code);
    cmd.pollGithubSignIn
      .mockResolvedValueOnce({ state: "pending", interval: 1 })
      .mockResolvedValueOnce({ state: "connected", login: "octocat" });
    await startFirstConnect();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(2500);
    });
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith("Connected as octocat"));
    expect(cmd.pollGithubSignIn).toHaveBeenCalledTimes(2);
    expect(clearGithubQueries).toHaveBeenCalled();
    expect(screen.queryByText("WDJB-MJHT")).toBeNull();
  });

  it("stops polling and shows an error when declined", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    cmd.startGithubSignIn.mockResolvedValue(code);
    cmd.pollGithubSignIn.mockRejectedValue("GitHub sign-in was declined.");
    await startFirstConnect();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(4000);
    });
    await waitFor(() =>
      expect(toast.error).toHaveBeenCalledWith("GitHub sign-in failed", {
        description: "GitHub sign-in was declined.",
      }),
    );
    expect(cmd.pollGithubSignIn).toHaveBeenCalledTimes(1);
    expect(screen.queryByText("WDJB-MJHT")).toBeNull();
  });

  it("cancel stops the sign-in and notifies Rust", async () => {
    cmd.startGithubSignIn.mockResolvedValue(code);
    cmd.pollGithubSignIn.mockResolvedValue({ state: "pending", interval: 60 });
    await startFirstConnect();

    fireEvent.click(screen.getByRole("button", { name: /^cancel$/i }));
    await waitFor(() => expect(cmd.cancelGithubSignIn).toHaveBeenCalledTimes(1));
    expect(screen.queryByText("WDJB-MJHT")).toBeNull();
  });

  it("unmount stops polling and cancels in Rust", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    cmd.startGithubSignIn.mockResolvedValue(code);
    cmd.pollGithubSignIn.mockResolvedValue({ state: "pending", interval: 1 });
    await startFirstConnect();

    cleanup();
    expect(cmd.cancelGithubSignIn).toHaveBeenCalledTimes(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3000);
    });
    expect(cmd.pollGithubSignIn).not.toHaveBeenCalled();
  });

  it("token form under Use a token instead still saves and clears input", async () => {
    render(<GithubSection />, { wrapper });
    fireEvent.click(await screen.findByText(/use a token instead/i));
    const input = screen.getByLabelText(/github personal access token/i) as HTMLInputElement;
    fireEvent.change(input, { target: { value: "ghp_secret" } });
    fireEvent.click(screen.getByRole("button", { name: /save github token/i }));
    expect(input.value).toBe("");
    await waitFor(() => expect(cmd.setGithubToken).toHaveBeenCalledWith("ghp_secret"));
  });
});
