import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type TouchEvent,
} from "react";
import {
  NEWS_TOPIC_LABELS,
  NEWS_TOPICS,
  newestSafeArticleUrl,
  outletsText,
  storySnippet,
  timeAgo,
  type NewsTopic,
  type StoryView,
} from "../lib/newsTypes";
import {
  SignedOut,
  Unreachable,
  getNews,
  refreshNews,
  saveNews,
} from "./api";
import { NewsSummarySheet } from "./NewsSummarySheet";
import { Icon, StatusMark, type IconName } from "./ui";

export type NewsFilter = "all" | NewsTopic | "saved";

const FILTER_CHIPS: ReadonlyArray<{ id: NewsFilter; label: string }> = [
  { id: "all", label: "All" },
  ...NEWS_TOPICS.map((id) => ({ id, label: NEWS_TOPIC_LABELS[id] })),
  { id: "saved", label: "Saved" },
];

const REFRESH_SPINNER_MAX_MS = 60_000;
const PULL_THRESHOLD_PX = 64;
const PREFETCH_FROM_END = 5;
const IMAGE_WINDOW = 2;

function topicIcon(topic: NewsTopic): IconName {
  switch (topic) {
    case "bangladesh":
      return "flag";
    case "world":
      return "world";
    case "technology":
      return "screen";
    case "ai":
      return "spark";
    case "llm":
      return "bot";
    case "hardware":
      return "cpu";
    case "quantum":
      return "atom";
    case "research":
      return "flask";
    case "sports":
      return "trophy";
    case "entertainment":
      return "film";
    case "business":
      return "briefcase";
  }
}

function hasSpeechSynthesis(): boolean {
  return (
    typeof window !== "undefined" &&
    "speechSynthesis" in window &&
    typeof window.speechSynthesis?.speak === "function" &&
    typeof SpeechSynthesisUtterance !== "undefined"
  );
}

function prefersReducedMotion(): boolean {
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

function mergeUniqueStories(existing: StoryView[], incoming: StoryView[]): StoryView[] {
  const seen = new Set(existing.map((s) => s.id));
  const merged = [...existing];
  for (const story of incoming) {
    if (!seen.has(story.id)) {
      seen.add(story.id);
      merged.push(story);
    }
  }
  return merged;
}

function filterToQuery(filter: NewsFilter): { topic: NewsTopic | null; saved: boolean } {
  if (filter === "all") {
    return { topic: null, saved: false };
  }
  if (filter === "saved") {
    return { topic: null, saved: true };
  }
  return { topic: filter, saved: false };
}

async function copyTextToClipboard(text: string): Promise<void> {
  if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
    await navigator.clipboard.writeText(text);
    return;
  }
  const textarea = document.createElement("textarea");
  textarea.value = text;
  textarea.setAttribute("readonly", "true");
  document.body.appendChild(textarea);
  textarea.select();
  try {
    document.execCommand("copy");
  } finally {
    textarea.remove();
  }
}

export interface NewsProps {
  filter: NewsFilter;
  onFilterChange: (next: NewsFilter) => void;
  newsVersion: number;
  onSignedOut: () => void;
  onToast: (message: string) => void;
}

export function News({
  filter,
  onFilterChange,
  newsVersion,
  onSignedOut,
  onToast,
}: NewsProps) {
  const [stories, setStories] = useState<StoryView[]>([]);
  const [more, setMore] = useState(false);
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<"unreachable" | string | null>(null);
  const [activeIndex, setActiveIndex] = useState(0);
  const [failedImages, setFailedImages] = useState<Set<number>>(() => new Set());
  const [refreshing, setRefreshing] = useState(false);
  const [hasNewStories, setHasNewStories] = useState(false);
  const [sheetStoryId, setSheetStoryId] = useState<number | null>(null);
  const [speakingId, setSpeakingId] = useState<number | null>(null);

  const scrollerRef = useRef<HTMLDivElement>(null);
  const reqSeqRef = useRef(0);
  const loadingMoreRef = useRef(false);
  const refreshTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const touchStartYRef = useRef<number | null>(null);
  const lastVersionRef = useRef(newsVersion);
  // Kept in a ref: a parent passing a new function must not reload the list.
  const signedOutRef = useRef(onSignedOut);
  signedOutRef.current = onSignedOut;
  const speechAvailable = hasSpeechSynthesis();

  const stopSpeech = useCallback(() => {
    if (hasSpeechSynthesis()) {
      try {
        window.speechSynthesis.cancel();
      } catch {
        // Ignore speech synthesis cancellation errors.
      }
    }
    setSpeakingId(null);
  }, []);

  const stopRefreshSpinner = useCallback(() => {
    if (refreshTimerRef.current !== null) {
      clearTimeout(refreshTimerRef.current);
      refreshTimerRef.current = null;
    }
    setRefreshing(false);
  }, []);

  useEffect(() => {
    return () => {
      stopRefreshSpinner();
      stopSpeech();
    };
  }, [stopRefreshSpinner, stopSpeech]);

  useEffect(() => {
    const onVisibility = () => {
      if (document.visibilityState === "hidden") {
        stopSpeech();
      }
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [stopSpeech]);

  const loadFirstPage = useCallback(
    async (targetFilter: NewsFilter) => {
      const seq = ++reqSeqRef.current;
      loadingMoreRef.current = false;
      setLoading(true);
      setLoadingMore(false);
      setError(null);
      setHasNewStories(false);
      setActiveIndex(0);
      stopSpeech();
      if (scrollerRef.current) {
        scrollerRef.current.scrollTop = 0;
      }

      const { topic, saved } = filterToQuery(targetFilter);
      try {
        const page = await getNews(topic, saved, 0);
        if (reqSeqRef.current !== seq) {
          return;
        }
        setStories(mergeUniqueStories([], page.stories));
        setMore(page.more);
      } catch (err) {
        if (reqSeqRef.current !== seq) {
          return;
        }
        if (err instanceof SignedOut) {
          signedOutRef.current();
          return;
        }
        if (err instanceof Unreachable) {
          setError("unreachable");
          return;
        }
        setError(
          err instanceof Error && err.message ? err.message : "Could not load the news.",
        );
      } finally {
        if (reqSeqRef.current === seq) {
          setLoading(false);
        }
      }
    },
    [stopSpeech],
  );

  useEffect(() => {
    void loadFirstPage(filter);
  }, [filter, loadFirstPage]);

  // Keep reading position when the SSE "news" event arrives.
  useEffect(() => {
    if (newsVersion === lastVersionRef.current) {
      return;
    }
    lastVersionRef.current = newsVersion;
    stopRefreshSpinner();
    if (stories.length === 0) {
      void loadFirstPage(filter);
    } else {
      setHasNewStories(true);
    }
  }, [newsVersion, stories.length, filter, loadFirstPage, stopRefreshSpinner]);

  const loadNextPage = useCallback(async () => {
    if (!more || loading || loadingMoreRef.current) {
      return;
    }
    const seq = reqSeqRef.current;
    loadingMoreRef.current = true;
    setLoadingMore(true);
    const { topic, saved } = filterToQuery(filter);
    try {
      const page = await getNews(topic, saved, stories.length);
      if (reqSeqRef.current !== seq) {
        return;
      }
      setStories((prev) => mergeUniqueStories(prev, page.stories));
      setMore(page.more);
    } catch (err) {
      if (reqSeqRef.current !== seq) {
        return;
      }
      if (err instanceof SignedOut) {
        onSignedOut();
        return;
      }
      onToast(
        err instanceof Error && err.message ? err.message : "Could not load more stories.",
      );
    } finally {
      if (reqSeqRef.current === seq) {
        loadingMoreRef.current = false;
        setLoadingMore(false);
      }
    }
  }, [filter, loading, more, onSignedOut, onToast, stories.length]);

  useEffect(() => {
    if (stories.length > 0 && more && activeIndex >= stories.length - PREFETCH_FROM_END) {
      void loadNextPage();
    }
  }, [activeIndex, loadNextPage, more, stories.length]);

  const triggerRefresh = useCallback(async () => {
    if (refreshing) {
      return;
    }
    setRefreshing(true);
    if (refreshTimerRef.current !== null) {
      clearTimeout(refreshTimerRef.current);
    }
    refreshTimerRef.current = setTimeout(() => {
      refreshTimerRef.current = null;
      setRefreshing(false);
    }, REFRESH_SPINNER_MAX_MS);

    try {
      await refreshNews();
    } catch (err) {
      stopRefreshSpinner();
      if (err instanceof SignedOut) {
        onSignedOut();
        return;
      }
      onToast(
        err instanceof Error && err.message ? err.message : "Could not refresh the news.",
      );
    }
  }, [onSignedOut, onToast, refreshing, stopRefreshSpinner]);

  const moveBy = useCallback(
    (delta: number) => {
      if (stories.length === 0) {
        return;
      }
      const next = Math.max(0, Math.min(stories.length - 1, activeIndex + delta));
      if (next === activeIndex) {
        return;
      }
      setActiveIndex(next);
      stopSpeech();
      const scroller = scrollerRef.current;
      if (scroller) {
        const cardHeight = scroller.clientHeight;
        if (cardHeight > 0) {
          const behavior: ScrollBehavior = prefersReducedMotion() ? "auto" : "smooth";
          if (typeof scroller.scrollTo === "function") {
            scroller.scrollTo({ top: next * cardHeight, behavior });
          } else {
            scroller.scrollTop = next * cardHeight;
          }
        }
      }
    },
    [activeIndex, stopSpeech, stories.length],
  );

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (sheetStoryId !== null || document.querySelector('[role="dialog"]')) {
        return;
      }
      const target = event.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.tagName === "SELECT" ||
          target.isContentEditable)
      ) {
        return;
      }
      if (event.key === "ArrowDown" || event.key === "PageDown") {
        event.preventDefault();
        moveBy(1);
      } else if (event.key === "ArrowUp" || event.key === "PageUp") {
        event.preventDefault();
        moveBy(-1);
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [moveBy, sheetStoryId]);

  const handleScroll = () => {
    const scroller = scrollerRef.current;
    if (!scroller || scroller.clientHeight <= 0) {
      return;
    }
    const nextIdx = Math.max(
      0,
      Math.min(stories.length - 1, Math.round(scroller.scrollTop / scroller.clientHeight)),
    );
    if (nextIdx !== activeIndex) {
      setActiveIndex(nextIdx);
      stopSpeech();
    }
  };

  const handleTouchStart = (event: TouchEvent<HTMLDivElement>) => {
    const scroller = scrollerRef.current;
    if (scroller && scroller.scrollTop <= 0 && event.touches.length === 1) {
      touchStartYRef.current = event.touches[0].clientY;
    } else {
      touchStartYRef.current = null;
    }
  };

  const handleTouchEnd = (event: TouchEvent<HTMLDivElement>) => {
    const startY = touchStartYRef.current;
    touchStartYRef.current = null;
    if (startY === null || event.changedTouches.length !== 1) {
      return;
    }
    const deltaY = event.changedTouches[0].clientY - startY;
    if (deltaY >= PULL_THRESHOLD_PX) {
      void triggerRefresh();
    }
  };

  const handleToggleSave = async (story: StoryView) => {
    const nextSaved = !story.saved;
    setStories((prev) =>
      prev.map((item) => (item.id === story.id ? { ...item, saved: nextSaved } : item)),
    );
    try {
      await saveNews(story.id, nextSaved);
    } catch (err) {
      setStories((prev) =>
        prev.map((item) => (item.id === story.id ? { ...item, saved: story.saved } : item)),
      );
      if (err instanceof SignedOut) {
        onSignedOut();
        return;
      }
      onToast(
        err instanceof Error && err.message ? err.message : "Could not save this story.",
      );
    }
  };

  const handleShare = async (story: StoryView) => {
    const url = newestSafeArticleUrl(story.articles);
    if (!url) {
      onToast("No link available to share.");
      return;
    }
    if (typeof navigator !== "undefined" && typeof navigator.share === "function") {
      try {
        await navigator.share({ title: story.title, url });
      } catch (err) {
        if (err instanceof Error && err.name === "AbortError") {
          return;
        }
        onToast("Could not share this story.");
      }
      return;
    }
    try {
      await copyTextToClipboard(url);
      onToast("Link copied");
    } catch {
      onToast("Could not copy the link.");
    }
  };

  const handleListen = (story: StoryView) => {
    if (!speechAvailable) {
      return;
    }
    if (speakingId === story.id) {
      stopSpeech();
      return;
    }
    stopSpeech();
    const snippet = storySnippet(story);
    const text = snippet ? `${story.title}. ${snippet}` : story.title;
    try {
      const utterance = new SpeechSynthesisUtterance(text);
      utterance.onend = () => {
        setSpeakingId((prev) => (prev === story.id ? null : prev));
      };
      utterance.onerror = () => {
        setSpeakingId((prev) => (prev === story.id ? null : prev));
      };
      setSpeakingId(story.id);
      window.speechSynthesis.speak(utterance);
    } catch {
      setSpeakingId(null);
    }
  };

  const handleStoryUpdated = useCallback((updated: StoryView) => {
    setStories((prev) => prev.map((item) => (item.id === updated.id ? updated : item)));
  }, []);

  const handleImageError = (articleId: number) => {
    setFailedImages((prev) => {
      if (prev.has(articleId)) {
        return prev;
      }
      const next = new Set(prev);
      next.add(articleId);
      return next;
    });
  };

  const sheetStory =
    sheetStoryId !== null ? stories.find((s) => s.id === sheetStoryId) ?? null : null;

  return (
    <section className="news-page" aria-label="News">
      <div className="news-chrome">
        <div className="news-chips glass" role="group" aria-label="News topics">
          {FILTER_CHIPS.map((chip) => (
            <button
              key={chip.id}
              type="button"
              className="news-chip"
              aria-pressed={filter === chip.id}
              onClick={() => {
                if (filter === chip.id) {
                  void loadFirstPage(chip.id);
                } else {
                  onFilterChange(chip.id);
                }
              }}
            >
              {chip.label}
            </button>
          ))}
        </div>
        <button
          type="button"
          className="news-refresh-btn glass"
          aria-label="Refresh news"
          disabled={refreshing}
          onClick={() => void triggerRefresh()}
        >
          <Icon name="refresh" className={refreshing ? "news-spin" : undefined} />
        </button>
      </div>

      {hasNewStories ? (
        <div className="news-pill-wrap">
          <button
            type="button"
            className="news-pill"
            onClick={() => void loadFirstPage(filter)}
          >
            New stories
          </button>
        </div>
      ) : null}

      {loading ? (
        <div className="news-scroller" aria-label="Loading news" role="status">
          <div className="news-card">
            <div className="news-media no-img">
              <div className="news-skel-media" />
            </div>
            <div className="news-panel">
              <div className="news-skel-line tiny" />
              <div className="news-skel-line title" />
              <div className="news-skel-line short" />
              <div className="news-skel-line" />
            </div>
          </div>
          <span className="sr">Loading news…</span>
        </div>
      ) : error === "unreachable" ? (
        <div className="news-state">
          <StatusMark kind="off" />
          <h3>Your PC is off, asleep or not on Tailscale</h3>
          <p>News comes from your PC. Try again once it can be reached.</p>
          <button
            type="button"
            className="btn primary"
            onClick={() => void loadFirstPage(filter)}
          >
            Try again
          </button>
        </div>
      ) : error ? (
        <div className="news-state">
          <StatusMark kind="urgent" />
          <h3>Could not load news</h3>
          <p role="alert">{error}</p>
          <button
            type="button"
            className="btn primary"
            onClick={() => void loadFirstPage(filter)}
          >
            Try again
          </button>
        </div>
      ) : stories.length === 0 ? (
        <div className="news-state">
          <Icon name="news" />
          <p>
            {filter === "saved"
              ? "Nothing saved yet."
              : "No stories yet. Pull down to fetch the news."}
          </p>
          {filter !== "saved" ? (
            <button
              type="button"
              className="btn primary"
              disabled={refreshing}
              onClick={() => void triggerRefresh()}
            >
              {refreshing ? "Fetching…" : "Refresh news"}
            </button>
          ) : null}
        </div>
      ) : (
        <div
          ref={scrollerRef}
          className="news-scroller"
          tabIndex={0}
          aria-label="Stories"
          onScroll={handleScroll}
          onTouchStart={handleTouchStart}
          onTouchEnd={handleTouchEnd}
        >
          {stories.map((story, idx) => {
            const canShowImage =
              story.hasImage &&
              story.imageArticle !== null &&
              !failedImages.has(story.imageArticle);
            const nearActive = Math.abs(idx - activeIndex) <= IMAGE_WINDOW;
            const snippet = storySnippet(story);
            const outletsLabel = outletsText(story.outlets);
            const isSpeaking = speakingId === story.id;
            const label = NEWS_TOPIC_LABELS[story.topic];

            return (
              <article
                key={story.id}
                className={canShowImage ? "news-card" : "news-card no-img"}
                aria-label={story.title}
              >
                {canShowImage && nearActive ? (
                  // The same picture, blurred, fills the screen behind it.
                  <img
                    src={`/api/news/image/${story.imageArticle}`}
                    alt=""
                    aria-hidden="true"
                    className="news-backdrop"
                  />
                ) : null}

                <div className={canShowImage ? "news-media" : "news-media no-img"}>
                  {canShowImage && nearActive && story.imageArticle !== null ? (
                    <img
                      src={`/api/news/image/${story.imageArticle}`}
                      loading="lazy"
                      decoding="async"
                      alt=""
                      className="news-media-img"
                      onError={() => handleImageError(story.imageArticle!)}
                    />
                  ) : !canShowImage ? (
                    <>
                      <Icon name={topicIcon(story.topic)} />
                      <span>{label}</span>
                    </>
                  ) : null}
                </div>

                <div className="news-panel">
                  <div className="news-meta">
                    <span className="news-topic">
                      <Icon name={topicIcon(story.topic)} />
                      {label}
                    </span>
                    <time>{timeAgo(story.publishedMs)}</time>
                  </div>

                  <h2 className="news-title">{story.title}</h2>

                  {snippet ? <p className="news-snippet">{snippet}</p> : null}

                  {outletsLabel ? (
                    <button
                      type="button"
                      className="news-outlets-btn"
                      onClick={() => setSheetStoryId(story.id)}
                    >
                      {outletsLabel}
                    </button>
                  ) : null}
                </div>

                <div className="news-rail" role="group" aria-label="Story actions">
                  <button
                    type="button"
                    className="news-action primary"
                    onClick={() => setSheetStoryId(story.id)}
                  >
                    <span className="news-action-dot">
                      <Icon name="note" />
                    </span>
                    <span>Summary</span>
                  </button>

                  {speechAvailable ? (
                    <button
                      type="button"
                      className="news-action"
                      aria-pressed={isSpeaking}
                      onClick={() => handleListen(story)}
                    >
                      <span className="news-action-dot">
                        <Icon name={isSpeaking ? "stop" : "volume"} />
                      </span>
                      <span>{isSpeaking ? "Stop" : "Listen"}</span>
                    </button>
                  ) : null}

                  <button
                    type="button"
                    className="news-action"
                    aria-pressed={story.saved}
                    onClick={() => void handleToggleSave(story)}
                  >
                    <span className="news-action-dot">
                      <Icon name={story.saved ? "bookmarkFilled" : "bookmark"} />
                    </span>
                    <span>{story.saved ? "Saved" : "Save"}</span>
                  </button>

                  <button
                    type="button"
                    className="news-action"
                    onClick={() => void handleShare(story)}
                  >
                    <span className="news-action-dot">
                      <Icon name="share" />
                    </span>
                    <span>Share</span>
                  </button>
                </div>
              </article>
            );
          })}
          {loadingMore ? (
            <p className="news-loading-more" role="status">
              Loading more stories…
            </p>
          ) : null}
        </div>
      )}

      <NewsSummarySheet
        story={sheetStory}
        onClose={() => setSheetStoryId(null)}
        onStoryUpdated={handleStoryUpdated}
        onSignedOut={onSignedOut}
      />
    </section>
  );
}
