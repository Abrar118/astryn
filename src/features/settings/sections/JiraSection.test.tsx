// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const notConfigured = { state: "not_configured", name: null, site: null, email: null, projectKeys: [] };
const cmd = vi.hoisted(() => ({
  getJiraStatus: vi.fn(),
  setJiraCredentials: vi.fn(async () => undefined),
  clearJiraCredentials: vi.fn(async () => undefined),
  testJiraConnection: vi.fn(),
  getJiraBoards: vi.fn().mockResolvedValue([]),
  setJiraBoard: vi.fn(),
  setJiraProjects: vi.fn(async (keys: string[]) => keys),
  listJiraProjects: vi.fn(async () => [
    { id: "1", key: "ALPHA", name: "Alpha" },
    { id: "2", key: "BETA", name: "Beta" },
  ]),
  errorText: (e: unknown) => String(e),
}));
vi.mock("@/lib/commands", () => cmd);
vi.mock("@/lib/modules", () => ({ useModules: () => ({ isActive: () => true }) }));
vi.mock("goey-toast", () => ({ gooeyToast: { success: vi.fn(), error: vi.fn() } }));

import { JiraSection } from "./JiraSection";

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

function renderIt(status: unknown = notConfigured) {
  cmd.getJiraStatus.mockResolvedValue(status);
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <JiraSection />
    </QueryClientProvider>,
  );
}

describe("JiraSection", () => {
  it("saves trimmed site, email and token, and clears the token field immediately", async () => {
    renderIt();
    expect(await screen.findByText("Not connected")).toBeInTheDocument();
    const token = screen.getByLabelText("API token") as HTMLInputElement;
    fireEvent.change(screen.getByLabelText("Jira site"), { target: { value: " https://acme.atlassian.net " } });
    fireEvent.change(screen.getByLabelText("Atlassian account email"), { target: { value: " me@acme.io " } });
    fireEvent.change(token, { target: { value: " secret " } });
    fireEvent.click(screen.getByRole("button", { name: "Save Jira credentials" }));
    expect(token.value).toBe("");
    await waitFor(() =>
      expect(cmd.setJiraCredentials).toHaveBeenCalledWith("https://acme.atlassian.net", "me@acme.io", "secret"),
    );
  });

  it("does not submit without all three parts", async () => {
    renderIt();
    await screen.findByText("Not connected");
    fireEvent.change(screen.getByLabelText("API token"), { target: { value: "secret" } });
    fireEvent.click(screen.getByRole("button", { name: "Save Jira credentials" }));
    expect(cmd.setJiraCredentials).not.toHaveBeenCalled();
  });

  it("offers test, clear and the project picker only once credentials are saved", async () => {
    renderIt();
    await screen.findByText("Not connected");
    expect(screen.queryByRole("button", { name: "Test connection" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Choose projects" })).toBeNull();

    cleanup();
    renderIt({ state: "unverified", name: null, site: "https://acme.atlassian.net", email: "me@acme.io", projectKeys: [] });
    expect(await screen.findByText("Credentials saved — not verified")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Test connection" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Clear credentials" })).toBeInTheDocument();
    expect((screen.getByLabelText("Jira site") as HTMLInputElement).value).toBe("https://acme.atlassian.net");
    expect(screen.getByRole("button", { name: "Choose projects" })).toBeInTheDocument();
  });

  it("shows the verified account and saves the picked projects", async () => {
    renderIt({ state: "connected", name: "Ada", site: "https://acme.atlassian.net", email: "a@b.c", projectKeys: ["ALPHA"] });
    expect(await screen.findByText("Connected as Ada")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Choose projects" }));
    const beta = await screen.findByRole("checkbox", { name: /Beta/ });
    expect((screen.getByRole("checkbox", { name: /Alpha/ }) as HTMLInputElement).checked).toBe(true);
    expect(screen.getByRole("button", { name: "Save projects" })).toBeDisabled();
    fireEvent.click(beta);
    fireEvent.click(screen.getByRole("button", { name: "Save projects" }));
    await waitFor(() => expect(cmd.setJiraProjects).toHaveBeenCalledWith(["ALPHA", "BETA"]));
  });
});
