// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";

vi.mock("@/lib/modules", async (orig) => ({
  ...(await orig<typeof import("@/lib/modules")>()),
  useModules: () => ({ isActive: () => true, hasCapability: () => true, ready: true }),
}));

const cmd = vi.hoisted(() => ({
  getConnectionStatus: vi.fn().mockResolvedValue({ state: "not_configured" }),
  getGithubStatus: vi.fn().mockResolvedValue({ state: "not_configured" }),
  getGithubClientId: vi.fn().mockResolvedValue(null),
  startGithubSignIn: vi.fn(),
  pollGithubSignIn: vi.fn(),
  cancelGithubSignIn: vi.fn().mockResolvedValue(undefined),
  getSlackStatus: vi.fn().mockResolvedValue({ state: "not_configured" }),
  addDocsSource: vi.fn().mockResolvedValue({
    id: "acme/docs@main", name: "docs", owner: "acme", repo: "docs", branch: "main",
    url: "https://github.com/acme/docs/tree/main", lastSyncedAt: null, fileCount: 0, truncated: false,
  }),
  addLocalDocsSource: vi.fn().mockResolvedValue({
    id: "local:/home/me/notes", kind: "local", name: "notes", owner: null, repo: null, branch: null,
    location: "/home/me/notes", url: null, lastSyncedAt: null, fileCount: 0, truncated: false, available: true,
  }),
  renameDocsSource: vi.fn(),
  removeDocsSource: vi.fn().mockResolvedValue(undefined),
  setGithubToken: vi.fn().mockResolvedValue(undefined),
  getClickupStatus: vi.fn().mockResolvedValue({ state: "not_configured" }),
  getGoogleStatus: vi.fn().mockResolvedValue({ clientId: null, hasClientSecret: false, accounts: [] }),
  listGoogleCalendars: vi.fn().mockResolvedValue({ calendars: [], lastSyncedAt: null }),
  getBitbucketStatus: vi.fn().mockResolvedValue({ state: "not_configured" }),
  getJiraStatus: vi.fn().mockResolvedValue({ state: "not_configured", name: null, site: null, email: null, projectKeys: [] }),
  getGitlabStatus: vi.fn().mockResolvedValue({ state: "not_configured", problem: "glab_missing", host: null, hosts: [] }),
  setClickupToken: vi.fn().mockResolvedValue(undefined),
  clearClickupToken: vi.fn(),
  testClickupConnection: vi.fn(),
  addClickupDocsSource: vi.fn().mockResolvedValue({
    id: "clickup:901/abc-1", kind: "clickup", name: "Handbook", owner: null, repo: null, branch: null,
    location: "901/abc-1", url: null, lastSyncedAt: null, fileCount: 0, truncated: false, available: true,
  }),
  clearGithubToken: vi.fn(),
  testGithubConnection: vi.fn(),
  setLinearKey: vi.fn(), clearLinearKey: vi.fn(), testLinearConnection: vi.fn(),
  setSlackCredentials: vi.fn().mockResolvedValue(undefined),
  detectSlackCredentials: vi.fn().mockResolvedValue({ state: "not_configured" }),
  clearSlackToken: vi.fn(),
  testSlackConnection: vi.fn(),
  getLlmConfig: vi.fn().mockResolvedValue(null),
  getRemoteModel: vi.fn().mockResolvedValue({ on: false, host: null, paired: false }),
  toolsStatus: vi.fn().mockResolvedValue({ docker: "missing", image: false }),
  getWebTools: vi.fn().mockResolvedValue({ on: false, search: "missing" }),
  modelServerStatus: vi.fn().mockResolvedValue({ programSet: false, modelsSet: false, modelsName: null, state: "off", error: null, autostart: true, models: [], assistantModel: null }),
  assistantStatus: vi.fn().mockResolvedValue({ enabled: false, configured: false, router: "off", ourModel: null, ourModelLoaded: false, otherModel: null }),
  getAssistantSettings: vi.fn().mockResolvedValue({ enabled: false, briefTimes: [], idleMinutes: 5, calendarWrite: false, gmailWrite: false, chatWrite: false }),
  getLabelStats: vi.fn(),
  listAssistantMemories: vi.fn(),
  getKnowledgeStatus: vi.fn(),
  listAssistantProjects: vi.fn().mockResolvedValue([]),
  getPhoneStatus: vi.fn(() => Promise.resolve(null)),
  getLangfuseSettings: vi.fn(() => Promise.resolve(null)),
  listPhones: vi.fn(() => Promise.resolve([])),
  setLlmConfig: vi.fn().mockResolvedValue({ baseUrl: "http://127.0.0.1:8080", model: "qwen4-35b-a3b", hasApiKey: false }),
  clearLlmConfig: vi.fn(),
  testLlmConnection: vi.fn(),
  syncIssues: vi.fn(), errorText: (e: unknown) => String(e),
}));
vi.mock("@/lib/commands", () => cmd);

const queries = vi.hoisted(() => ({
  docsSources: [] as unknown[],
  docsStatus: { tokenPresent: true, clickupTokenPresent: true, sourceCount: 0 },
}));
vi.mock("@/lib/queries", () => ({
  clearWorkspaceQueries: vi.fn(), invalidateWorkspaceQueries: vi.fn(), clearGithubQueries: vi.fn(),
  clearSlackQueries: vi.fn(), clearClickupQueries: vi.fn(),
  // The rail's connection lamps.
  useConnectionStatus: () => ({ data: { state: "not_configured" } }),
  useGithubStatus: () => ({ data: { state: "not_configured" } }),
  useSlackStatus: () => ({ data: { state: "not_configured" } }),
  useTeamsStatus: () => ({ data: { state: "not_configured" } }),
  useDocsSources: () => ({ data: queries.docsSources }),
  useDocsStatus: () => ({ data: queries.docsStatus }),
  useDocsIndexStatus: () => ({ data: [] }),
  useSemanticSearch: () => ({ data: undefined }),
  useDocsGpuStatus: () => ({ data: undefined }),
}));
vi.mock("goey-toast", () => ({ gooeyToast: { success: vi.fn(), error: vi.fn() } }));

import { Settings } from "./Settings";
import { requestSettingsSection, type SettingsSection } from "./settingsSection";

function wrapper({ children }: { children: ReactNode }) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return <QueryClientProvider client={qc}>{children}</QueryClientProvider>;
}

/** Render Settings and navigate to a section via the sidebar. */
function renderAt(section: string) {
  render(<Settings />, { wrapper });
  fireEvent.click(screen.getByRole("button", { name: section }));
}

afterEach(() => {
  cleanup();
  sessionStorage.clear();
  cmd.getLlmConfig.mockResolvedValue(null);
  cmd.setLlmConfig.mockClear();
});

describe("Settings navigation", () => {
  it("opens on Modules and shows only that section", async () => {
    render(<Settings />, { wrapper });
    expect(screen.getByRole("heading", { name: "Modules" })).toBeTruthy();
    expect(screen.queryByLabelText(/linear personal api key/i)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Linear" }));
    expect(await screen.findByLabelText(/linear personal api key/i)).toBeTruthy();
    // Another section's fields are not merely hidden — they aren't mounted.
    expect(screen.queryByLabelText(/github personal access token/i)).toBeNull();
  });

  it("switches sections from the sidebar", async () => {
    renderAt("GitHub");
    expect(await screen.findByLabelText(/github personal access token/i)).toBeTruthy();
    expect(screen.queryByLabelText(/linear personal api key/i)).toBeNull();
  });

  it("honours a deep-linked section and consumes it", async () => {
    // Docs' "Add a repository" empty state sends the user straight here.
    requestSettingsSection("documentation");
    render(<Settings />, { wrapper });
    expect(await screen.findByLabelText(/add a repository/i)).toBeTruthy();

    // The request is one-shot: a later visit opens on the default section.
    cleanup();
    render(<Settings />, { wrapper });
    expect(screen.getByRole("heading", { name: "Modules" })).toBeTruthy();
  });

  it("opens the Assistant section when the retired agents section is requested or saved", async () => {
    requestSettingsSection("agents" as SettingsSection);
    render(<Settings />, { wrapper });
    expect(await screen.findByRole("heading", { name: "Assistant" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Agent access" })).toBeNull();

    cleanup();
    sessionStorage.setItem("astryn.settings.section", "agents");
    render(<Settings />, { wrapper });
    expect(await screen.findByRole("heading", { name: "Assistant" })).toBeTruthy();
    expect(sessionStorage.getItem("astryn.settings.section")).toBeNull();
  });
});

describe("Settings GitHub section", () => {
  it("saves the GitHub token and clears the input", async () => {
    renderAt("GitHub");
    fireEvent.click(await screen.findByText(/use a token instead/i));
    const input = screen.getByPlaceholderText(/ghp_/i) as HTMLInputElement;
    fireEvent.change(input, { target: { value: "ghp_secret" } });
    fireEvent.click(screen.getByRole("button", { name: /save github token/i }));
    await waitFor(() => expect(cmd.setGithubToken).toHaveBeenCalledWith("ghp_secret"));
    expect(input.value).toBe("");
  });
});

describe("Settings documentation section", () => {
  it("adds a source from a URL and clears both inputs", async () => {
    queries.docsSources = [];
    renderAt("Documentation");
    fireEvent.change(await screen.findByLabelText(/add a repository/i), {
      target: { value: "https://github.com/acme/docs" },
    });
    fireEvent.click(screen.getByRole("button", { name: /add source/i }));
    await waitFor(() =>
      expect(cmd.addDocsSource).toHaveBeenCalledWith("https://github.com/acme/docs", undefined)
    );
    expect((screen.getByLabelText(/add a repository/i) as HTMLInputElement).value).toBe("");
  });

  it("passes a display name through when one is given", async () => {
    queries.docsSources = [];
    renderAt("Documentation");
    fireEvent.change(await screen.findByLabelText(/add a repository/i), {
      target: { value: "acme/docs" },
    });
    fireEvent.change(screen.getByLabelText(/display name/i), {
      target: { value: "  Core docs  " },
    });
    fireEvent.click(screen.getByRole("button", { name: /add source/i }));
    await waitFor(() => expect(cmd.addDocsSource).toHaveBeenCalledWith("acme/docs", "Core docs"));
  });

  it("adds a local folder through the native picker", async () => {
    queries.docsSources = [];
    renderAt("Documentation");
    fireEvent.click(await screen.findByRole("button", { name: /choose folder/i }));
    // No path is sent from the webview — Rust opens the picker itself.
    await waitFor(() => expect(cmd.addLocalDocsSource).toHaveBeenCalledWith());
  });

  it("shows a local folder by its path", async () => {
    queries.docsSources = [
      {
        id: "local:/home/me/notes", kind: "local", name: "Notes", owner: null, repo: null, branch: null,
        location: "/home/me/notes", url: null, lastSyncedAt: null, fileCount: 0, truncated: false, available: true,
      },
    ];
    renderAt("Documentation");
    expect(await screen.findByText(/\/home\/me\/notes/)).toBeTruthy();
    expect(screen.getByText(/not scanned yet/i)).toBeTruthy();
  });

  it("requires confirmation before removing a source", async () => {
    queries.docsSources = [
      {
        id: "acme/docs@main", kind: "github", name: "Core docs", owner: "acme", repo: "docs", branch: "main", location: null, available: true,
        url: "", lastSyncedAt: null, fileCount: 3, truncated: false,
      },
    ];
    renderAt("Documentation");
    // The first click only arms the confirm — removing a source drops its cache.
    fireEvent.click(await screen.findByRole("button", { name: /remove core docs/i }));
    expect(cmd.removeDocsSource).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: /^remove$/i }));
    await waitFor(() => expect(cmd.removeDocsSource).toHaveBeenCalledWith("acme/docs@main"));
  });

  it("only renames when the name actually changed", async () => {
    queries.docsSources = [
      {
        id: "acme/docs@main", kind: "github", name: "Core docs", owner: "acme", repo: "docs", branch: "main", location: null, available: true,
        url: "", lastSyncedAt: null, fileCount: 0, truncated: false,
      },
    ];
    renderAt("Documentation");
    const input = await screen.findByLabelText(/name for acme\/docs/i);
    // Tabbing through the list untouched must not fire a write.
    fireEvent.blur(input);
    expect(cmd.renameDocsSource).not.toHaveBeenCalled();

    fireEvent.change(input, { target: { value: "Platform docs" } });
    fireEvent.blur(input);
    await waitFor(() =>
      expect(cmd.renameDocsSource).toHaveBeenCalledWith("acme/docs@main", "Platform docs")
    );
  });
});

describe("Settings ClickUp", () => {
  it("saves the ClickUp token and clears the input before the call resolves", async () => {
    renderAt("ClickUp");
    const input = (await screen.findByLabelText(/clickup personal api token/i)) as HTMLInputElement;
    expect(input.type).toBe("password");
    fireEvent.change(input, { target: { value: "pk_123_SECRET" } });
    fireEvent.click(screen.getByRole("button", { name: /save clickup token/i }));
    expect(input.value).toBe("");
    await waitFor(() => expect(cmd.setClickupToken).toHaveBeenCalledWith("pk_123_SECRET"));
  });

  it("adds a ClickUp Doc from its link in the Documentation section", async () => {
    queries.docsSources = [];
    renderAt("Documentation");
    fireEvent.change(await screen.findByLabelText(/add a clickup doc/i), {
      target: { value: "https://app.clickup.com/901/v/dc/abc-1" },
    });
    fireEvent.click(screen.getByRole("button", { name: /add clickup doc/i }));
    await waitFor(() =>
      expect(cmd.addClickupDocsSource).toHaveBeenCalledWith("https://app.clickup.com/901/v/dc/abc-1", undefined),
    );
    expect((screen.getByLabelText(/add a clickup doc/i) as HTMLInputElement).value).toBe("");
  });
});

describe("Settings Slack section", () => {
  it("calls detectSlackCredentials when the Detect button is clicked", async () => {
    renderAt("Slack");
    fireEvent.click(await screen.findByRole("button", { name: /detect from slack app/i }));
    await waitFor(() => expect(cmd.detectSlackCredentials).toHaveBeenCalled());
  });

  it("manual fallback: calls setSlackCredentials with typed values and clears both inputs", async () => {
    renderAt("Slack");
    // Open the manual entry disclosure
    fireEvent.click(await screen.findByRole("button", { name: /enter manually/i }));
    const tokenInput = screen.getByLabelText(/xoxc token/i) as HTMLInputElement;
    const cookieInput = screen.getByLabelText(/xoxd cookie/i) as HTMLInputElement;
    fireEvent.change(tokenInput, { target: { value: "xoxc-test-token" } });
    fireEvent.change(cookieInput, { target: { value: "xoxd-test-cookie" } });
    fireEvent.click(screen.getByRole("button", { name: /save credentials/i }));
    await waitFor(() =>
      expect(cmd.setSlackCredentials).toHaveBeenCalledWith("xoxc-test-token", "xoxd-test-cookie")
    );
    // Both inputs must be cleared before the async call resolves (secret hygiene)
    expect(tokenInput.value).toBe("");
    expect(cookieInput.value).toBe("");
  });
});

describe("Settings Assistant section", () => {
  it("shows the Advanced connection form open when unconfigured, prefilled, and saves with a key cleared immediately", async () => {
    renderAt("Assistant");
    const addressInput = (await screen.findByLabelText("Address")) as HTMLInputElement;
    const modelInput = screen.getByLabelText("Model") as HTMLInputElement;
    const keyInput = screen.getByLabelText("Key (optional)") as HTMLInputElement;

    expect(addressInput.value).toBe("http://127.0.0.1:8080");
    expect(modelInput.value).toBe("qwen4-35b-a3b");
    expect(keyInput.type).toBe("password");
    expect(screen.queryByLabelText("Provider")).toBeNull();

    const modelPanel = screen.getByRole("region", { name: "Advanced" });
    fireEvent.change(keyInput, { target: { value: "sk-secret" } });
    fireEvent.click(within(modelPanel).getByRole("button", { name: /^save$/i }));
    await waitFor(() =>
      expect(cmd.setLlmConfig).toHaveBeenCalledWith(
        "http://127.0.0.1:8080",
        "qwen4-35b-a3b",
        "sk-secret",
      )
    );
    // The secret leaves component state before the async save resolves.
    expect(keyInput.value).toBe("");
  });

  it("sends null when saving without a key", async () => {
    renderAt("Assistant");
    const addressInput = await screen.findByLabelText("Address");
    const modelInput = screen.getByLabelText("Model");
    const modelPanel = screen.getByRole("region", { name: "Advanced" });
    fireEvent.change(addressInput, { target: { value: "http://127.0.0.1:8080" } });
    fireEvent.change(modelInput, { target: { value: "qwen4-35b-a3b" } });
    fireEvent.click(within(modelPanel).getByRole("button", { name: /^save$/i }));
    await waitFor(() =>
      expect(cmd.setLlmConfig).toHaveBeenCalledWith(
        "http://127.0.0.1:8080",
        "qwen4-35b-a3b",
        null,
      )
    );
  });

  it("shows Advanced connection last with the form hidden behind Change when configured", async () => {
    cmd.getLlmConfig.mockResolvedValue({
      baseUrl: "http://127.0.0.1:8080",
      model: "qwen4-35b-a3b",
      hasApiKey: true,
    });
    renderAt("Assistant");

    const assistantPanel = await screen.findByRole("region", { name: "Assistant" });
    const modelPanel = await screen.findByRole("region", { name: "Advanced" });
    expect(
      assistantPanel.compareDocumentPosition(modelPanel) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();

    expect(screen.queryByLabelText("Address")).toBeNull();
    const changeBtn = screen.getByRole("button", { name: "Change" });
    expect(changeBtn.getAttribute("aria-expanded")).toBe("false");

    fireEvent.click(changeBtn);
    expect(changeBtn.getAttribute("aria-expanded")).toBe("true");
    expect((screen.getByLabelText("Address") as HTMLInputElement).value).toBe("http://127.0.0.1:8080");
    expect((screen.getByLabelText("Model") as HTMLInputElement).value).toBe("qwen4-35b-a3b");
    expect(screen.getByLabelText("Key (optional)").getAttribute("placeholder")).toBe(
      "Leave empty to keep the saved key",
    );
  });
});
