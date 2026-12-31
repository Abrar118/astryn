// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { GoogleAccountStatus } from "@/lib/commands";

const cmd = vi.hoisted(() => ({
  listGoogleDriveFolders: vi.fn(),
  addGdriveDocsSource: vi.fn(async (_accountId: string | null, location: string) => ({
    id: `gdrive:${location}`,
    name: "Specs",
    kind: "gdrive",
  })),
  errorText: (e: unknown) => String(e),
}));
const sources = vi.hoisted(() => ({
  current: [] as { kind: string; location: string | null; accountId?: string | null }[],
}));
const refreshDocsSource = vi.hoisted(() => vi.fn(async () => ({ fileCount: 0, truncated: false })));
const toast = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn() }));
vi.mock("@/lib/commands", () => cmd);
vi.mock("@/lib/queries", () => ({
  useDocsSources: () => ({ data: sources.current }),
  refreshDocsSource,
}));
vi.mock("goey-toast", () => ({ gooeyToast: toast }));

import { GoogleDrivePanel } from "./GoogleDrivePanel";

const ONE: GoogleAccountStatus = {
  id: "a1",
  state: "connected",
  email: "work@corp.example",
  scopes: [],
  services: ["google-drive"],
  reconnect: [],
};
const TWO: GoogleAccountStatus = {
  id: "a2",
  state: "connected",
  email: "home@gmail.example",
  scopes: [],
  services: ["google-drive"],
  reconnect: [],
};

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  sources.current = [];
});

function renderIt(accounts: GoogleAccountStatus[] = [ONE]) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <GoogleDrivePanel accounts={accounts} />
    </QueryClientProvider>,
  );
}

describe("GoogleDrivePanel", () => {
  it("lists shared drives and folders and adds the one the user picks without an account selector for one account", async () => {
    cmd.listGoogleDriveFolders.mockResolvedValue([
      { location: "drive/D1", name: "Engineering" },
      { location: "folder/F1", name: "Specs" },
    ]);
    renderIt([ONE]);
    expect(screen.queryByLabelText("Google Drive account")).toBeNull();
    expect(await screen.findByRole("button", { name: "Open Engineering" })).toBeInTheDocument();
    expect(cmd.listGoogleDriveFolders).toHaveBeenCalledWith("a1", null, null);

    fireEvent.click(screen.getByRole("button", { name: "Add Specs" }));
    await waitFor(() => expect(cmd.addGdriveDocsSource).toHaveBeenCalledWith("a1", "folder/F1"));
  });

  it("asks which account when more than one serves Drive", async () => {
    cmd.listGoogleDriveFolders.mockResolvedValue([{ location: "folder/F1", name: "Specs" }]);
    renderIt([ONE, TWO]);
    const select = await screen.findByLabelText("Google Drive account");
    expect(cmd.listGoogleDriveFolders).toHaveBeenCalledWith("a1", null, null);

    fireEvent.change(select, { target: { value: "a2" } });
    await waitFor(() => expect(cmd.listGoogleDriveFolders).toHaveBeenCalledWith("a2", null, null));

    fireEvent.click(await screen.findByRole("button", { name: "Add Specs" }));
    await waitFor(() => expect(cmd.addGdriveDocsSource).toHaveBeenCalledWith("a2", "folder/F1"));
  });

  it("marks folders that are already sources instead of offering Add", async () => {
    sources.current = [{ kind: "gdrive", location: "folder/F1", accountId: "a1" }];
    cmd.listGoogleDriveFolders.mockResolvedValue([{ location: "folder/F1", name: "Specs" }]);
    renderIt();
    expect(await screen.findByText("Added")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Add Specs" })).toBeNull();
  });

  it("offers Add for an unlinked Drive source so it can be linked again", async () => {
    sources.current = [{ kind: "gdrive", location: "folder/F1", accountId: null }];
    cmd.listGoogleDriveFolders.mockResolvedValue([{ location: "folder/F1", name: "Specs" }]);
    renderIt();
    expect(await screen.findByRole("button", { name: "Add Specs" })).toBeInTheDocument();
    expect(screen.queryByText("Added")).toBeNull();
  });

  it("drills into a folder and searches by name", async () => {
    cmd.listGoogleDriveFolders.mockResolvedValue([{ location: "folder/F1", name: "Specs" }]);
    renderIt();
    fireEvent.click(await screen.findByRole("button", { name: "Open Specs" }));
    await waitFor(() => expect(cmd.listGoogleDriveFolders).toHaveBeenCalledWith("a1", "folder/F1", null));

    fireEvent.change(screen.getByLabelText("Search Drive folders"), { target: { value: " plans " } });
    fireEvent.click(screen.getByRole("button", { name: "Search" }));
    await waitFor(() => expect(cmd.listGoogleDriveFolders).toHaveBeenCalledWith("a1", null, "plans"));
  });

  it("shows why the list could not load", async () => {
    cmd.listGoogleDriveFolders.mockRejectedValue("Google denied access.");
    renderIt();
    expect(await screen.findByRole("alert")).toHaveTextContent("Google denied access.");
  });

  it("syncs only the newly added folder and announces the sync", async () => {
    cmd.listGoogleDriveFolders.mockResolvedValue([{ location: "folder/F1", name: "Specs" }]);
    renderIt();
    fireEvent.click(await screen.findByRole("button", { name: "Add Specs" }));
    await waitFor(() => expect(refreshDocsSource).toHaveBeenCalledWith(expect.any(QueryClient), "gdrive:folder/F1"));
    expect(refreshDocsSource).toHaveBeenCalledTimes(1);
    expect(toast.success).toHaveBeenCalledWith("Added Specs. Syncing it now.");
  });

  it("shows a sync error toast while keeping the folder added when syncing fails", async () => {
    cmd.listGoogleDriveFolders.mockResolvedValue([{ location: "folder/F1", name: "Specs" }]);
    refreshDocsSource.mockRejectedValueOnce("Rate limited.");
    renderIt();
    fireEvent.click(await screen.findByRole("button", { name: "Add Specs" }));
    await waitFor(() =>
      expect(toast.error).toHaveBeenCalledWith("Couldn't sync Specs", {
        description: "Rate limited. Open it in Docs to try again.",
      }),
    );
    expect(cmd.addGdriveDocsSource).toHaveBeenCalledWith("a1", "folder/F1");
    expect(toast.success).toHaveBeenCalledWith("Added Specs. Syncing it now.");
  });
});
