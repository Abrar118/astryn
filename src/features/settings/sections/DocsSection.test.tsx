// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { DocsGpuStatus, DocsSource } from "@/lib/commands";

const SOURCE: DocsSource = {
  id: "local:/n",
  kind: "local",
  name: "Notes",
  owner: null,
  repo: null,
  branch: null,
  location: "/n",
  url: null,
  lastSyncedAt: "2026-07-26T10:00:00Z",
  fileCount: 2,
  truncated: false,
  available: true,
};

const reindex = vi.hoisted(() => vi.fn());
const resyncSource = vi.hoisted(() => vi.fn());
const chooseGpu = vi.hoisted(() => vi.fn());
const setGpu = vi.hoisted(() => vi.fn());
const setSemantic = vi.hoisted(() => vi.fn());
const semantic = vi.hoisted(() => ({ current: { enabled: true, modelPresent: true, model: "bge-base-en-v1.5" } }));
const gpuStatus = vi.hoisted(() => ({
  current: { serverSet: false, enabled: true, modelPresent: true, device: null, error: null } as DocsGpuStatus,
}));
const sources = vi.hoisted(() => ({ current: null as DocsSource[] | null }));
vi.mock("@/lib/commands", async (orig) => ({
  ...(await orig<typeof import("@/lib/commands")>()),
  reindexDocs: reindex,
  resyncDocsSource: resyncSource,
  chooseGpuServer: chooseGpu,
  setDocsGpu: setGpu,
  setSemanticSearch: setSemantic,
}));
vi.mock("@/lib/queries", () => ({
  useDocsSources: () => ({ data: sources.current ?? [SOURCE] }),
  useDocsStatus: () => ({ data: { tokenPresent: true, clickupTokenPresent: false, sourceCount: 1 } }),
  useDocsIndexStatus: () => ({ data: [{ sourceId: SOURCE.id, files: 2, chunks: 5, embedded: 3, indexedAt: "now" }] }),
  useSemanticSearch: () => ({ data: semantic.current }),
  useDocsGpuStatus: () => ({ data: gpuStatus.current }),
}));
vi.mock("@/lib/modules", async (orig) => ({
  ...(await orig<typeof import("@/lib/modules")>()),
  useModules: () => ({ isActive: () => true }),
}));

import { DocsSection } from "./DocsSection";

afterEach(() => {
  cleanup();
  reindex.mockReset();
  resyncSource.mockReset();
  chooseGpu.mockReset();
  setGpu.mockReset();
  setSemantic.mockReset();
  semantic.current = { enabled: true, modelPresent: true, model: "bge-base-en-v1.5" };
  gpuStatus.current = { serverSet: false, enabled: true, modelPresent: true, device: null, error: null };
  sources.current = null;
});

function renderSection() {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <DocsSection />
    </QueryClientProvider>,
  );
}

describe("DocsSection search index", () => {
  it("shows how many sections are searchable per source", () => {
    renderSection();
    expect(screen.getByText(/5 searchable sections/)).toBeTruthy();
  });

  it("says whether a source is keyword-only or hybrid", () => {
    renderSection();
    expect(screen.getByText(/hybrid \(3\/5\)/)).toBeTruthy();
    cleanup();
    semantic.current = { enabled: false, modelPresent: true, model: "bge-base-en-v1.5" };
    renderSection();
    expect(screen.getByText(/5 searchable sections · keyword/)).toBeTruthy();
  });

  it("switches semantic search off", async () => {
    setSemantic.mockResolvedValue({ enabled: false, modelPresent: true, model: "bge-base-en-v1.5" });
    renderSection();
    fireEvent.click(screen.getByRole("switch", { name: "Semantic search" }));
    await waitFor(() => expect(setSemantic).toHaveBeenCalledWith(false));
  });

  it("explains how to install a missing model", () => {
    semantic.current = { enabled: true, modelPresent: false, model: "bge-base-en-v1.5" };
    renderSection();
    expect(screen.getByText(/npm run fetch-model/)).toBeTruthy();
  });

  it("updates the search index on request", async () => {
    reindex.mockResolvedValue({ indexed: 2, skipped: 0, removed: 0 });
    renderSection();
    fireEvent.click(screen.getByRole("button", { name: /update search/i }));
    await waitFor(() => expect(reindex).toHaveBeenCalled());
  });

  it("syncs one source from its row button and disables it while unavailable", async () => {
    resyncSource.mockResolvedValue({ indexed: 1, skipped: 1, removed: 0 });
    renderSection();
    fireEvent.click(screen.getByRole("button", { name: "Sync Notes" }));
    await waitFor(() => expect(resyncSource).toHaveBeenCalledWith(SOURCE.id));

    cleanup();
    sources.current = [{ ...SOURCE, available: false }];
    renderSection();
    expect((screen.getByRole("button", { name: "Sync Notes" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("shows graphics card options, active device, and fallback error", async () => {
    chooseGpu.mockResolvedValue({ serverSet: true, enabled: true, modelPresent: true, device: null, error: null });
    renderSection();
    expect(screen.getByText(/Runs on the processor\. Choose llama-server/)).toBeTruthy();
    expect(screen.queryByRole("switch", { name: "Use the graphics card" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Choose…" }));
    await waitFor(() => expect(chooseGpu).toHaveBeenCalled());

    cleanup();
    gpuStatus.current = { serverSet: true, enabled: true, modelPresent: true, device: "gpu", error: null };
    setGpu.mockResolvedValue({ serverSet: true, enabled: false, modelPresent: true, device: null, error: null });
    renderSection();
    expect(screen.getByText(/Used for indexing/)).toBeTruthy();
    expect(screen.getByText(/Now: graphics card/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Choose…" })).toBeNull();
    fireEvent.click(screen.getByRole("switch", { name: "Use the graphics card" }));
    await waitFor(() => expect(setGpu).toHaveBeenCalledWith(false));

    cleanup();
    gpuStatus.current = { serverSet: true, enabled: false, modelPresent: true, device: "cpu", error: null };
    renderSection();
    expect(screen.getByText(/Off — runs on the processor\./)).toBeTruthy();
    expect(screen.getByRole("switch", { name: "Use the graphics card" })).not.toBeChecked();

    cleanup();
    gpuStatus.current = {
      serverSet: true,
      enabled: true,
      modelPresent: true,
      device: "cpu",
      error: "Could not start on the graphics card.",
    };
    renderSection();
    expect(screen.getByText(/Could not start on the graphics card, so the processor is used\./)).toBeTruthy();
    expect(screen.getByText(/Now: processor/)).toBeTruthy();
  });

  it("shows the missing Google account notice only for unlinked Drive sources", () => {
    const linked: DocsSource = {
      ...SOURCE,
      id: "gdrive:folder/F2",
      kind: "gdrive",
      name: "Linked",
      location: "folder/F2",
      accountId: "a1",
      accountEmail: "me@corp.example",
    };
    const unlinked: DocsSource = {
      ...linked,
      id: "gdrive:folder/F1",
      name: "Unlinked",
      location: "folder/F1",
      accountId: null,
      accountEmail: null,
    };
    sources.current = [SOURCE, linked];
    renderSection();
    expect(screen.queryByText("No Google account. Add this folder again in Settings, Google.")).toBeNull();
    cleanup();
    sources.current = [SOURCE, linked, unlinked];
    renderSection();
    expect(screen.getAllByText("No Google account. Add this folder again in Settings, Google.")).toHaveLength(1);
  });
});
