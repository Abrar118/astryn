import { useEffect, useMemo, useRef, useState } from "react";
import { useQueryClient, type InfiniteData } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import { Bookmark, Newspaper, RefreshCw, Search, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  errorText,
  refreshNews,
  setNewsSaved,
} from "@/lib/commands";
import {
  NEWS_KEYS,
  useNewsEvents,
  useNewsList,
  useNewsStatus,
  useNewsStory,
} from "@/lib/newsQueries";
import {
  outletsText,
  timeAgo,
  type NewsPage,
  type NewsTopic,
  type StoryView,
} from "@/lib/newsTypes";
import { cn } from "@/lib/utils";
import { NewsReader } from "./NewsReader";
import { NewsThumb } from "./NewsThumb";

type FilterId = "all" | NewsTopic | "saved";

const CHIPS: ReadonlyArray<{ id: FilterId; label: string }> = [
  { id: "all", label: "All" },
  { id: "bangladesh", label: "Bangladesh" },
  { id: "world", label: "World" },
  { id: "technology", label: "Technology" },
  { id: "business", label: "Business" },
  { id: "saved", label: "Saved" },
];

const NARROW_BREAKPOINT_PX = 900;

function useDebouncedText(value: string, delayMs: number): string {
  const [debounced, setDebounced] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => setDebounced(value), delayMs);
    return () => clearTimeout(timer);
  }, [value, delayMs]);
  return debounced;
}

function patchStoryInInfiniteData(
  data: InfiniteData<NewsPage> | undefined,
  storyId: number,
  updater: (story: StoryView) => StoryView,
): InfiniteData<NewsPage> | undefined {
  if (!data) return data;
  return {
    ...data,
    pages: data.pages.map((page) => ({
      ...page,
      stories: page.stories.map((story) =>
        story.id === storyId ? updater(story) : story,
      ),
    })),
  };
}

function updatedLabel(iso: string | undefined): string | null {
  if (!iso) return null;
  const ms = Date.parse(iso);
  if (Number.isNaN(ms)) return null;
  const rel = timeAgo(ms);
  return rel === "now" ? "Updated just now" : `Updated ${rel} ago`;
}

export function NewsPage() {
  useNewsEvents();
  const qc = useQueryClient();
  const rootRef = useRef<HTMLDivElement>(null);

  const [filter, setFilter] = useState<FilterId>("all");
  const [searchInput, setSearchInput] = useState("");
  const debouncedQuery = useDebouncedText(searchInput, 250);
  const [selectedId, setSelectedId] = useState<number | null>(null);
  const [containerWidth, setContainerWidth] = useState(1200);
  const [refreshing, setRefreshing] = useState(false);

  const topic: NewsTopic | null =
    filter === "all" || filter === "saved" ? null : filter;
  const savedOnly = filter === "saved";

  const listQuery = useNewsList({
    topic,
    saved: savedOnly,
    query: debouncedQuery,
  });
  const statusQuery = useNewsStatus();
  const storyQuery = useNewsStory(selectedId);

  useEffect(() => {
    const el = rootRef.current;
    if (!el || typeof ResizeObserver === "undefined") {
      return;
    }
    const update = (width: number) => {
      if (width > 0) {
        setContainerWidth(width);
      }
    };
    update(el.clientWidth);
    const observer = new ResizeObserver((entries) => {
      for (const entry of entries) {
        update(entry.contentRect.width);
      }
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  const stories = useMemo(() => {
    const seen = new Set<number>();
    const out: StoryView[] = [];
    for (const page of listQuery.data?.pages ?? []) {
      for (const story of page.stories) {
        if (!seen.has(story.id)) {
          seen.add(story.id);
          out.push(story);
        }
      }
    }
    return out;
  }, [listQuery.data]);

  const narrow = containerWidth < NARROW_BREAKPOINT_PX;

  // On wide panes, auto-select the first story if none is selected.
  useEffect(() => {
    if (narrow || selectedId !== null || stories.length === 0) {
      return;
    }
    setSelectedId(stories[0].id);
  }, [narrow, selectedId, stories]);

  const selectedStory = useMemo(() => {
    if (selectedId === null) return null;
    if (storyQuery.data && storyQuery.data.id === selectedId) {
      return storyQuery.data;
    }
    return stories.find((s) => s.id === selectedId) ?? null;
  }, [selectedId, storyQuery.data, stories]);

  const handleRefresh = async () => {
    if (refreshing || statusQuery.data?.refreshing) return;
    setRefreshing(true);
    try {
      await refreshNews();
      await Promise.all([
        qc.invalidateQueries({ queryKey: NEWS_KEYS.lists }),
        qc.invalidateQueries({ queryKey: NEWS_KEYS.stories }),
        qc.invalidateQueries({ queryKey: NEWS_KEYS.status }),
      ]);
    } catch (err) {
      gooeyToast.error("Couldn't refresh news", { description: errorText(err) });
    } finally {
      setRefreshing(false);
    }
  };

  const handleStoryUpdated = (updated: StoryView) => {
    qc.setQueryData(NEWS_KEYS.story(updated.id), updated);
    qc.setQueriesData<InfiniteData<NewsPage>>(
      { queryKey: NEWS_KEYS.lists },
      (old) => patchStoryInInfiniteData(old, updated.id, () => updated),
    );
  };

  const handleToggleSave = async (story: StoryView) => {
    const nextSaved = !story.saved;
    const optimistic: StoryView = { ...story, saved: nextSaved };
    handleStoryUpdated(optimistic);
    try {
      await setNewsSaved(story.id, nextSaved);
    } catch (err) {
      handleStoryUpdated(story);
      gooeyToast.error("Couldn't update saved state", { description: errorText(err) });
    }
  };

  const isBusyRefreshing = refreshing || Boolean(statusQuery.data?.refreshing);
  const lastReport = statusQuery.data?.last ?? null;
  const updatedText = updatedLabel(lastReport?.at);
  const failedSources = lastReport?.failed ?? [];
  const trimmedSearch = debouncedQuery.trim();

  const showReader = selectedStory !== null;
  const showList = !narrow || !showReader;
  const showReaderPane = !narrow || showReader;

  return (
    <div ref={rootRef} className="flex h-full min-h-0 flex-col bg-background">
      <header className="flex shrink-0 flex-wrap items-center gap-3 px-4 pt-3.5 pb-3">
        <h1 className="text-[20px] font-semibold tracking-tight text-foreground">News</h1>

        <div className="no-scrollbar flex min-w-0 flex-1 items-center gap-1 overflow-x-auto" role="group" aria-label="News topics">
          {CHIPS.map((chip) => {
            const active = filter === chip.id;
            return (
              <button
                key={chip.id}
                type="button"
                aria-pressed={active}
                onClick={() => {
                  setFilter(chip.id);
                  if (narrow) setSelectedId(null);
                }}
                className={cn(
                  "dash-control shrink-0 rounded-full px-3 py-1 text-[12.5px] font-medium transition-colors",
                  active
                    ? "bg-primary text-primary-foreground"
                    : "bg-muted text-muted-foreground hover:bg-accent hover:text-foreground",
                )}
              >
                {chip.label}
              </button>
            );
          })}
        </div>

        <div className="relative w-52 max-w-full shrink-0">
          <Search
            aria-hidden
            className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground"
          />
          <Input
            type="search"
            value={searchInput}
            onChange={(e) => setSearchInput(e.target.value)}
            aria-label="Search news"
            placeholder="Search news…"
            className="h-8 pr-7 pl-8 text-[13px]"
          />
          {searchInput && (
            <button
              type="button"
              aria-label="Clear search"
              onClick={() => setSearchInput("")}
              className="dash-control absolute top-1/2 right-1.5 -translate-y-1/2 rounded p-0.5 text-muted-foreground hover:text-foreground"
            >
              <X className="size-3.5" aria-hidden />
            </button>
          )}
        </div>

        <div className="flex items-center gap-2">
          {updatedText && (
            <span className="text-[12px] text-muted-foreground">{updatedText}</span>
          )}
          {failedSources.length > 0 && (
            <span
              className="text-[12px] text-warning"
              title={failedSources.join(", ")}
            >
              {failedSources.length === 1
                ? "1 source could not be reached"
                : `${failedSources.length} sources could not be reached`}
            </span>
          )}
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={isBusyRefreshing}
            onClick={() => void handleRefresh()}
          >
            <RefreshCw
              aria-hidden
              className={cn(
                "size-3.5",
                isBusyRefreshing && "animate-spin motion-reduce:animate-none",
              )}
            />
            {isBusyRefreshing ? "Refreshing…" : "Refresh"}
          </Button>
        </div>
      </header>

      <div className="flex min-h-0 flex-1 overflow-hidden">
        {showList && (
          <div
            className={cn(
              "drawer-scrollbar flex min-h-0 flex-col overflow-y-auto px-3 pb-6",
              narrow ? "w-full" : "w-[380px] shrink-0",
            )}
          >
            {listQuery.isLoading ? (
              <p role="status" className="px-2 py-6 text-[13px] text-muted-foreground">
                Loading news…
              </p>
            ) : listQuery.isError ? (
              <div className="mx-1 rounded-xl bg-card p-4">
                <p role="alert" className="text-[13px] text-destructive">
                  Couldn&apos;t load news.
                </p>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  className="mt-3"
                  onClick={() => void listQuery.refetch()}
                >
                  Try again
                </Button>
              </div>
            ) : stories.length === 0 ? (
              <div className="mx-1 flex flex-col items-start gap-3 rounded-xl bg-card p-5">
                <Newspaper aria-hidden className="size-6 text-muted-foreground" />
                <p className="text-[13.5px] text-muted-foreground">
                  {trimmedSearch
                    ? "No matching stories."
                    : savedOnly
                      ? "Nothing saved yet."
                      : "No stories yet."}
                </p>
                {!trimmedSearch && !savedOnly && (
                  <Button
                    type="button"
                    size="sm"
                    disabled={isBusyRefreshing}
                    onClick={() => void handleRefresh()}
                  >
                    {isBusyRefreshing ? "Fetching…" : "Fetch the news"}
                  </Button>
                )}
              </div>
            ) : (
              <ul className="flex flex-col gap-1.5" aria-label="News stories">
                {stories.map((story) => {
                  const selected = story.id === selectedId;
                  const outlets = outletsText(story.outlets);
                  return (
                    <li key={story.id}>
                      <button
                        type="button"
                        aria-current={selected ? "true" : undefined}
                        onClick={() => setSelectedId(story.id)}
                        className={cn(
                          "dash-control flex w-full items-start gap-3 rounded-xl p-2 text-left transition-colors",
                          selected ? "bg-card" : "hover:bg-muted/70",
                        )}
                      >
                        <NewsThumb
                          articleId={story.imageArticle}
                          hasImage={story.hasImage}
                          topic={story.topic}
                          className="h-[64px] w-[96px] rounded-lg"
                        />
                        <div className="flex min-w-0 flex-1 flex-col gap-1">
                          <p className="line-clamp-2 text-[13.5px] leading-snug font-medium text-foreground">
                            {story.title}
                          </p>
                          <div className="flex items-center gap-2 text-[11.5px] text-muted-foreground">
                            {outlets && <span className="truncate">{outlets}</span>}
                            <time className="shrink-0">{timeAgo(story.publishedMs)}</time>
                            {story.saved && (
                              <Bookmark
                                aria-label="Saved"
                                className="ml-auto size-3.5 shrink-0 fill-current text-primary-text"
                              />
                            )}
                          </div>
                        </div>
                      </button>
                    </li>
                  );
                })}
              </ul>
            )}

            {listQuery.hasNextPage && (
              <div className="mt-3 flex justify-center">
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={listQuery.isFetchingNextPage}
                  onClick={() => void listQuery.fetchNextPage()}
                >
                  {listQuery.isFetchingNextPage ? "Loading…" : "Load more"}
                </Button>
              </div>
            )}
          </div>
        )}

        {showReaderPane && (
          <div className="min-h-0 min-w-0 flex-1 overflow-hidden">
            {selectedStory ? (
              <NewsReader
                story={selectedStory}
                narrow={narrow}
                onBack={() => setSelectedId(null)}
                onToggleSave={(s) => void handleToggleSave(s)}
                onStoryUpdated={handleStoryUpdated}
              />
            ) : (
              <div className="flex h-full items-center justify-center p-6 text-[13px] text-muted-foreground">
                Select a story to read.
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
