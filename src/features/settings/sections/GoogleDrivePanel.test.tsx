// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";

const cmd = vi.hoisted(() => ({
  listGoogleDriveFolders: vi.fn(),
  addGdriveDocsSource: vi.fn(async (location: string) => ({ id: `gdrive:${location}`, name: "Specs", kind: "gdrive" })),
  errorText: (e: unknown) => String(e),
}));
const sources = vi.hoisted(() => ({ current: [] as { kind: string; location: string | null }[] }));
vi.mock("@/lib/commands", () => cmd);
vi.mock("@/lib/queries", () => ({ useDocsSources: () => ({ data: sources.current }) }));
vi.mock("goey-toast", () => ({ gooeyToast: { success: vi.fn(), error: vi.fn() } }));

import { GoogleDrivePanel } from "./GoogleDrivePanel";

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  sources.current = [];
});

function renderIt() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <GoogleDrivePanel />
    </QueryClientProvider>,
  );
}

describe("GoogleDrivePanel", () => {
  it("lists shared drives and folders and adds the one the user picks", async () => {
    cmd.listGoogleDriveFolders.mockResolvedValue([
      { location: "drive/D1", name: "Engineering" },
      { location: "folder/F1", name: "Specs" },
    ]);
    renderIt();
    expect(await screen.findByRole("button", { name: "Open Engineering" })).toBeInTheDocument();
    expect(cmd.listGoogleDriveFolders).toHaveBeenCalledWith(null, null);

    fireEvent.click(screen.getByRole("button", { name: "Add Specs" }));
    await waitFor(() => expect(cmd.addGdriveDocsSource).toHaveBeenCalledWith("folder/F1"));
  });

  it("marks folders that are already sources instead of offering Add", async () => {
    sources.current = [{ kind: "gdrive", location: "folder/F1" }];
    cmd.listGoogleDriveFolders.mockResolvedValue([{ location: "folder/F1", name: "Specs" }]);
    renderIt();
    expect(await screen.findByText("Added")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Add Specs" })).toBeNull();
  });

  it("drills into a folder and searches by name", async () => {
    cmd.listGoogleDriveFolders.mockResolvedValue([{ location: "folder/F1", name: "Specs" }]);
    renderIt();
    fireEvent.click(await screen.findByRole("button", { name: "Open Specs" }));
    await waitFor(() => expect(cmd.listGoogleDriveFolders).toHaveBeenCalledWith("folder/F1", null));

    fireEvent.change(screen.getByLabelText("Search Drive folders"), { target: { value: " plans " } });
    fireEvent.click(screen.getByRole("button", { name: "Search" }));
    await waitFor(() => expect(cmd.listGoogleDriveFolders).toHaveBeenCalledWith(null, "plans"));
  });

  it("shows why the list could not load", async () => {
    cmd.listGoogleDriveFolders.mockRejectedValue("Google denied access.");
    renderIt();
    expect(await screen.findByRole("alert")).toHaveTextContent("Google denied access.");
  });
});
