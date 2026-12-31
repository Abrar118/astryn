// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { NewsPage, StoryView } from "../lib/newsTypes";
import { News, type NewsFilter } from "./News";
import { useState } from "react";

function jsonResponse(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

function makeStory(id: number, overrides: Partial<StoryView> = {}): StoryView {
  const now = Date.now();
  return {
    id,
    title: `Story headline ${id}`,
    topic: "world",
    topics: ["world"],
    publishedMs: now - id * 60_000,
    saved: false,
    hasImage: true,
    imageArticle: id * 10,
    outlets: [
      { id: "bbc", name: "BBC News", lean: "centre", note: "UK" },
      { id: "wsj", name: "WSJ", lean: "right", note: "US" },
      { id: "guardian", name: "The Guardian", lean: "left", note: "UK" },
    ],
    articles: [
      {
        id: id * 10,
        outlet: "bbc",
        title: `BBC report ${id}`,
        summary: `BBC summary for story ${id}.`,
        url: `https://example.com/bbc/${id}`,
        publishedMs: now - id * 60_000,
      },
      {
        id: id * 10 + 1,
        outlet: "wsj",
        title: `WSJ report ${id}`,
        summary: `WSJ longer summary text for story ${id}.`,
        url: `http://insecure.example.com/wsj/${id}`,
        publishedMs: now - (id + 1) * 60_000,
      },
    ],
    coverage: { left: 1, centre: 1, right: 1, unrated: 0, missing: null },
    summary: null,
    summaryCurrent: false,
    ...overrides,
  };
}

function NewsHarness({
  initialFilter = "all",
  newsVersion = 0,
  onSignedOut = () => {},
  onToast = () => {},
}: {
  initialFilter?: NewsFilter;
  newsVersion?: number;
  onSignedOut?: () => void;
  onToast?: (msg: string) => void;
}) {
  const [filter, setFilter] = useState<NewsFilter>(initialFilter);
  return (
    <News
      filter={filter}
      onFilterChange={setFilter}
      newsVersion={newsVersion}
      onSignedOut={onSignedOut}
      onToast={onToast}
    />
  );
}

describe("phone News", () => {
  const fetchMock = vi.fn<typeof fetch>();

  beforeEach(() => {
    fetchMock.mockReset();
    vi.stubGlobal("fetch", fetchMock);
  });

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });

  it("switches topic chips and reloads from the first page", async () => {
    fetchMock.mockImplementation((input) => {
      const url = String(input);
      if (url.includes("topic=technology")) {
        return Promise.resolve(
          jsonResponse(200, { stories: [makeStory(2, { topic: "technology", topics: ["technology"], title: "Tech chip launch" })], more: false }),
        );
      }
      if (url.includes("saved=1")) {
        return Promise.resolve(jsonResponse(200, { stories: [], more: false }));
      }
      return Promise.resolve(jsonResponse(200, { stories: [makeStory(1)], more: false }));
    });

    render(<NewsHarness />);
    expect(await screen.findByText("Story headline 1")).toBeInTheDocument();

    const techChip = screen.getByRole("button", { name: "Technology" });
    expect(techChip).toHaveAttribute("aria-pressed", "false");
    fireEvent.click(techChip);

    expect(techChip).toHaveAttribute("aria-pressed", "true");
    expect(await screen.findByText("Tech chip launch")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Saved" }));
    expect(await screen.findByText("Nothing saved yet.")).toBeInTheDocument();
  });

  it("loads the next page near the end without duplicate stories and keeps image windowing", async () => {
    const firstBatch = Array.from({ length: 6 }, (_, i) => makeStory(i + 1));
    const secondBatch = [makeStory(6), makeStory(7)];

    fetchMock.mockImplementation((input) => {
      const url = String(input);
      if (url.includes("offset=6")) {
        return Promise.resolve(jsonResponse(200, { stories: secondBatch, more: false } satisfies NewsPage));
      }
      return Promise.resolve(jsonResponse(200, { stories: firstBatch, more: true } satisfies NewsPage));
    });

    const { container } = render(<NewsHarness />);
    expect(await screen.findByText("Story headline 1")).toBeInTheDocument();

    // Only cards 0, 1, 2 (within 2 of active index 0) render an <img>.
    expect(container.querySelectorAll("img.news-media-img")).toHaveLength(3);

    // Move to index 1 (6 - 5 = 1) to trigger prefetch.
    fireEvent.keyDown(document, { key: "ArrowDown" });
    expect(await screen.findByText("Story headline 7")).toBeInTheDocument();
    expect(screen.getAllByText("Story headline 6")).toHaveLength(1);
  });

  it("rolls back save optimistically and shows an error toast on failure", async () => {
    const onToast = vi.fn();
    fetchMock.mockImplementation((input) => {
      const url = String(input);
      if (url.endsWith("/save")) {
        return Promise.resolve(jsonResponse(500, { error: "Could not save." }));
      }
      return Promise.resolve(jsonResponse(200, { stories: [makeStory(1, { saved: false })], more: false }));
    });

    render(<NewsHarness onToast={onToast} />);
    await screen.findByText("Story headline 1");

    const saveBtn = screen.getByRole("button", { name: "Save" });
    fireEvent.click(saveBtn);

    const card = within(screen.getByRole("article"));
    expect(card.getByRole("button", { name: "Saved" })).toHaveAttribute("aria-pressed", "true");
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "Save" })).toHaveAttribute("aria-pressed", "false");
    });
    expect(onToast).toHaveBeenCalledWith("Could not save.");
  });

  it("opens Summary sheet with full neutral sections and safe https-only source links", async () => {
    const story = makeStory(1, {
      coverage: { left: 1, centre: 1, right: 0, unrated: 1, missing: "right" },
      summaryCurrent: true,
      summary: {
        summary: "Neutral recap sentence.",
        agreed: ["Both confirmed the date."],
        differs: [{ point: "Estimated cost", outlets: ["bbc", "wsj"] }],
        framing: [{ outlet: "bbc", quote: "major shift", note: "Highlights policy impact." }],
      },
    });
    fetchMock.mockResolvedValue(jsonResponse(200, { stories: [story], more: false }));

    render(<NewsHarness />);
    await screen.findByText("Story headline 1");
    fireEvent.click(screen.getByRole("button", { name: "Summary" }));

    const dialog = await screen.findByRole("dialog", { name: "Story headline 1" });
    expect(dialog).toHaveTextContent("Neutral recap sentence.");
    expect(dialog).toHaveTextContent("What sources agree on");
    expect(dialog).toHaveTextContent("Both confirmed the date.");
    expect(dialog).toHaveTextContent("Where they differ");
    expect(dialog).toHaveTextContent("BBC News, WSJ");
    expect(dialog).toHaveTextContent("How they word it");
    expect(dialog).toHaveTextContent("“major shift”");
    expect(dialog).toHaveTextContent("1 left, 1 centre, 1 not rated");
    expect(dialog).toHaveTextContent("No right-leaning source has covered this.");
    expect(dialog).toHaveTextContent("Lean labels are a rough guide by outlet, not a judgement of this story.");

    // HTTPS article is a safe external link; HTTP article is rendered without <a>.
    const links = dialog.querySelectorAll("a[href]");
    expect(links).toHaveLength(1);
    expect(links[0]).toHaveAttribute("href", "https://example.com/bbc/1");
    expect(links[0]).toHaveAttribute("rel", "noopener noreferrer");
    expect(dialog).toHaveTextContent("WSJ report 1");
  });

  it("shows sources immediately when summary is missing and calls summariseNews only on tap", async () => {
    const story = makeStory(1, { summary: null, summaryCurrent: false });
    const updated = makeStory(1, {
      summaryCurrent: true,
      summary: {
        summary: "Written summary.",
        agreed: [],
        differs: [],
        framing: [],
      },
    });

    let resolveSummary = (_resp: Response) => {};
    let summaryCalls = 0;
    fetchMock.mockImplementation((input) => {
      const url = String(input);
      if (url.endsWith("/summary")) {
        summaryCalls += 1;
        if (summaryCalls === 1) {
          return new Promise<Response>((resolve) => {
            resolveSummary = resolve;
          });
        }
        return Promise.resolve(jsonResponse(200, updated));
      }
      return Promise.resolve(jsonResponse(200, { stories: [story], more: false }));
    });

    render(<NewsHarness />);
    await screen.findByText("Story headline 1");
    fireEvent.click(screen.getByRole("button", { name: "Summary" }));

    expect(await screen.findByText("BBC report 1")).toBeInTheDocument();
    expect(summaryCalls).toBe(0);

    fireEvent.click(screen.getByRole("button", { name: "Write a neutral summary" }));
    expect(screen.getByRole("button", { name: "Writing… this can take a minute." })).toBeDisabled();

    await act(async () => {
      resolveSummary(jsonResponse(409, { error: "Another model is loaded on your PC." }));
    });
    expect(await screen.findByText("Another model is loaded on your PC.")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await within(screen.getByRole("dialog")).findByText("Written summary.")).toBeInTheDocument();
  });

  it("renders a calm fallback surface when a story has no picture or image loading fails", async () => {
    const noImg = makeStory(1, { hasImage: false, imageArticle: null });
    const brokenImg = makeStory(2, { hasImage: true, imageArticle: 22 });
    fetchMock.mockResolvedValue(jsonResponse(200, { stories: [noImg, brokenImg], more: false }));

    const { container } = render(<NewsHarness />);
    await screen.findByText("Story headline 1");

    const imgs = container.querySelectorAll("img.news-media-img");
    expect(imgs).toHaveLength(1);
    fireEvent.error(imgs[0]);

    await waitFor(() => {
      expect(container.querySelectorAll("img.news-media-img")).toHaveLength(0);
    });
  });

  it("shows the New stories pill on news event without reordering and reloads on tap", async () => {
    let callCount = 0;
    fetchMock.mockImplementation(() => {
      callCount += 1;
      const stories = callCount === 1 ? [makeStory(1)] : [makeStory(99, { title: "Breaking update" })];
      return Promise.resolve(jsonResponse(200, { stories, more: false }));
    });

    const { rerender } = render(<NewsHarness newsVersion={0} />);
    expect(await screen.findByText("Story headline 1")).toBeInTheDocument();

    rerender(<NewsHarness newsVersion={1} />);
    const pill = await screen.findByRole("button", { name: "New stories" });
    expect(screen.getByText("Story headline 1")).toBeInTheDocument();

    fireEvent.click(pill);
    expect(await screen.findByText("Breaking update")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "New stories" })).toBeNull();
  });
});
