// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { NewsPage as NewsPageData, StoryView } from "@/lib/newsTypes";

const commands = vi.hoisted(() => ({
  listNews: vi.fn(),
  getNewsStory: vi.fn(),
  setNewsSaved: vi.fn(),
  refreshNews: vi.fn(),
  newsStatus: vi.fn(),
  newsImage: vi.fn(),
  summariseNewsStory: vi.fn(),
  errorText: (err: unknown) =>
    typeof err === "string" ? err : err instanceof Error ? err.message : "Error",
}));

const openUrlMock = vi.hoisted(() => vi.fn(() => Promise.resolve(undefined)));
const toastMock = vi.hoisted(() => ({ error: vi.fn(), success: vi.fn() }));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => undefined)),
}));
vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: openUrlMock,
}));
vi.mock("goey-toast", () => ({
  gooeyToast: toastMock,
}));
vi.mock("@/lib/modules", () => ({
  useModules: () => ({ isActive: (id: string) => id === "news" }),
}));
vi.mock("@/lib/commands", () => commands);

import { NewsPage } from "./NewsPage";

let resizeCallback: ResizeObserverCallback | null = null;

class ResizeObserverMock {
  constructor(cb: ResizeObserverCallback) {
    resizeCallback = cb;
  }
  observe() {}
  unobserve() {}
  disconnect() {}
}

function makeStory(id: number, overrides: Partial<StoryView> = {}): StoryView {
  const now = Date.now();
  return {
    id,
    title: `Desktop story ${id}`,
    topic: "world",
    topics: ["world"],
    publishedMs: now - 12 * 60_000,
    saved: false,
    hasImage: false,
    imageArticle: null,
    outlets: [
      { id: "bbc", name: "BBC News", lean: "centre", note: "UK" },
      { id: "wsj", name: "WSJ", lean: "right", note: "US" },
    ],
    articles: [
      {
        id: id * 10,
        outlet: "bbc",
        title: `BBC headline ${id}`,
        summary: `BBC summary ${id}`,
        url: `https://example.com/bbc/${id}`,
        publishedMs: now - 12 * 60_000,
      },
    ],
    coverage: { left: 0, centre: 1, right: 1, unrated: 0, missing: null },
    summary: null,
    summaryCurrent: false,
    ...overrides,
  };
}

function renderNews() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <NewsPage />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  resizeCallback = null;
  vi.stubGlobal("ResizeObserver", ResizeObserverMock);
  commands.newsStatus.mockResolvedValue({
    refreshing: false,
    last: {
      newArticles: 3,
      failed: ["ft", "reuters"],
      at: new Date(Date.now() - 12 * 60_000).toISOString(),
    },
    model: true,
  });
  commands.newsImage.mockResolvedValue(null);
  commands.getNewsStory.mockResolvedValue(null);
  commands.setNewsSaved.mockResolvedValue(true);
  commands.refreshNews.mockResolvedValue({ newArticles: 1, failed: [], at: new Date().toISOString() });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("desktop NewsPage", () => {
  it("renders list and reading pane, updated status, and unreachable source count", async () => {
    const s1 = makeStory(1);
    const s2 = makeStory(2, { title: "Second headline" });
    commands.listNews.mockResolvedValue({ stories: [s1, s2], more: false } satisfies NewsPageData);

    renderNews();
    expect((await screen.findAllByText("Desktop story 1")).length).toBeGreaterThanOrEqual(1);
    expect(await screen.findByText("Updated 12m ago")).toBeInTheDocument();
    const failedBadge = screen.getByText("2 sources could not be reached");
    expect(failedBadge).toHaveAttribute("title", "ft, reuters");

    fireEvent.click(screen.getByRole("button", { name: /Second headline/ }));
    expect(await screen.findByRole("heading", { name: "Second headline" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Open source" }));
    expect(openUrlMock).toHaveBeenCalledWith("https://example.com/bbc/2");
  });

  it("searches stories using the debounced search box", async () => {
    commands.listNews.mockResolvedValue({ stories: [makeStory(1)], more: false } satisfies NewsPageData);

    renderNews();
    await screen.findByRole("heading", { name: "Desktop story 1" });

    fireEvent.change(screen.getByRole("searchbox", { name: "Search news" }), {
      target: { value: "climate" },
    });

    await waitFor(() => {
      expect(commands.listNews).toHaveBeenLastCalledWith(null, false, 0, "climate");
    });
  });

  it("toggles save optimistically and rolls back with a toast on failure", async () => {
    commands.listNews.mockResolvedValue({ stories: [makeStory(1)], more: false } satisfies NewsPageData);
    let fail = (_reason: string) => {};
    commands.setNewsSaved.mockReturnValueOnce(new Promise((_, reject) => (fail = reject)));

    renderNews();
    const saveBtn = await screen.findByRole("button", { name: "Save" });
    fireEvent.click(saveBtn);

    expect(await within(screen.getByRole("article")).findByRole("button", { name: "Saved" })).toHaveAttribute("aria-pressed", "true");
    fail("Database locked.");
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "Save" })).toHaveAttribute("aria-pressed", "false");
    });
    expect(toastMock.error).toHaveBeenCalledWith("Couldn't update saved state", {
      description: "Database locked.",
    });
  });

  it("calls summariseNewsStory(id, false) and offers Unload it and continue with replace=true", async () => {
    const story = makeStory(1);
    const summarised = makeStory(1, {
      summaryCurrent: true,
      summary: {
        summary: "Neutral desktop summary.",
        agreed: ["Fact A"],
        differs: [],
        framing: [],
      },
    });
    commands.listNews.mockResolvedValue({ stories: [story], more: false } satisfies NewsPageData);
    commands.summariseNewsStory
      .mockRejectedValueOnce("Another model is loaded: llama-3")
      .mockResolvedValueOnce(summarised);

    renderNews();
    const btn = await screen.findByRole("button", { name: "Write a neutral summary" });
    fireEvent.click(btn);

    expect(await screen.findByText("Another model is loaded: llama-3")).toBeInTheDocument();
    expect(commands.summariseNewsStory).toHaveBeenLastCalledWith(1, false);

    fireEvent.click(screen.getByRole("button", { name: "Unload it and continue" }));
    expect(await screen.findByText("Neutral desktop summary.")).toBeInTheDocument();
    expect(commands.summariseNewsStory).toHaveBeenLastCalledWith(1, true);
  });

  it("shows only the list below 900 px and opens a story with a Back button", async () => {
    commands.listNews.mockResolvedValue({ stories: [makeStory(1)], more: false } satisfies NewsPageData);

    renderNews();
    await screen.findByRole("heading", { name: "Desktop story 1" });

    act(() => {
      resizeCallback?.(
        [{ contentRect: { width: 720 } } as ResizeObserverEntry],
        {} as ResizeObserver,
      );
    });

    await waitFor(() => {
      expect(screen.getByRole("button", { name: "Back" })).toBeInTheDocument();
    });
    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(screen.queryByRole("button", { name: "Back" })).toBeNull();
    expect(screen.getByRole("button", { name: /Desktop story 1/ })).toBeInTheDocument();
  });

  it("renders empty state with Fetch the news action", async () => {
    commands.listNews.mockResolvedValue({ stories: [], more: false } satisfies NewsPageData);

    renderNews();
    expect(await screen.findByText("No stories yet.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Fetch the news" }));

    await waitFor(() => {
      expect(commands.refreshNews).toHaveBeenCalledTimes(1);
    });
  });
});
