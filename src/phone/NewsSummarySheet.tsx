import { useEffect, useRef, useState } from "react";
import {
  LEAN_DISCLAIMER,
  coverageText,
  missingText,
  outletLeanLabel,
  outletName,
  safeLink,
  timeAgo,
  type StoryView,
} from "../lib/newsTypes";
import { Conflict, SignedOut, summariseNews } from "./api";
import { Sheet, StatusMark } from "./ui";

export interface NewsSummarySheetProps {
  story: StoryView | null;
  onClose: () => void;
  onStoryUpdated: (updated: StoryView) => void;
  onSignedOut: () => void;
}

export function NewsSummarySheet({
  story,
  onClose,
  onStoryUpdated,
  onSignedOut,
}: NewsSummarySheetProps) {
  const [writing, setWriting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const currentIdRef = useRef<number | null>(story?.id ?? null);
  currentIdRef.current = story?.id ?? null;

  useEffect(() => {
    setWriting(false);
    setError(null);
  }, [story?.id]);

  const handleWriteSummary = async () => {
    if (!story || writing) {
      return;
    }
    const storyId = story.id;
    setWriting(true);
    setError(null);
    try {
      const updated = await summariseNews(storyId);
      onStoryUpdated(updated);
    } catch (err) {
      if (currentIdRef.current !== storyId) {
        return;
      }
      if (err instanceof SignedOut) {
        onClose();
        onSignedOut();
        return;
      }
      if (err instanceof Conflict) {
        setError(err.text || "Could not write a summary right now.");
      } else {
        setError(
          err instanceof Error && err.message
            ? err.message
            : "Could not write a summary right now.",
        );
      }
    } finally {
      if (currentIdRef.current === storyId) {
        setWriting(false);
      }
    }
  };

  if (!story) {
    return (
      <Sheet open={false} onClose={onClose} title="Summary">
        {null}
      </Sheet>
    );
  }

  const hasCurrentSummary = story.summaryCurrent && story.summary !== null;
  const summary = hasCurrentSummary ? story.summary : null;
  const coverageLine = coverageText(story.coverage);
  const missingLine = missingText(story.coverage);

  return (
    <Sheet open onClose={onClose} title={story.title}>
      <div className="news-sheet-sections">
        {summary ? (
          <>
            {summary.summary.trim() ? (
              <section className="news-sheet-section" aria-label="Neutral summary">
                <p className="news-sheet-lead">{summary.summary}</p>
              </section>
            ) : null}

            {summary.agreed.length > 0 ? (
              <section className="news-sheet-section" aria-label="What sources agree on">
                <h3>What sources agree on</h3>
                <ul className="news-sheet-list">
                  {summary.agreed.map((point, idx) => (
                    <li key={idx}>{point}</li>
                  ))}
                </ul>
              </section>
            ) : null}

            {summary.differs.length > 0 ? (
              <section className="news-sheet-section" aria-label="Where they differ">
                <h3>Where they differ</h3>
                <ul className="news-sheet-list">
                  {summary.differs.map((item, idx) => (
                    <li key={idx}>
                      <span>{item.point}</span>
                      {item.outlets.length > 0 ? (
                        <span className="news-sheet-outlets">
                          {item.outlets.map((id) => outletName(story.outlets, id)).join(", ")}
                        </span>
                      ) : null}
                    </li>
                  ))}
                </ul>
              </section>
            ) : null}

            {summary.framing.length > 0 ? (
              <section className="news-sheet-section" aria-label="How they word it">
                <h3>How they word it</h3>
                <ul className="news-sheet-list">
                  {summary.framing.map((item, idx) => (
                    <li key={idx}>
                      <span className="news-framing-outlet">
                        {outletName(story.outlets, item.outlet)}
                      </span>
                      <span className="news-framing-quote">&ldquo;{item.quote}&rdquo;</span>
                      <span className="news-framing-note">{item.note}</span>
                    </li>
                  ))}
                </ul>
              </section>
            ) : null}
          </>
        ) : (
          <section className="news-sheet-section" aria-label="Neutral summary">
            <div className="news-summary-cta">
              <button
                type="button"
                className="btn primary block"
                disabled={writing}
                onClick={() => void handleWriteSummary()}
              >
                {writing ? "Writing… this can take a minute." : "Write a neutral summary"}
              </button>
              {error ? (
                <div className="news-inline-err">
                  <p className="err" role="alert">
                    <StatusMark kind="urgent" />
                    <span>{error}</span>
                  </p>
                  <button
                    type="button"
                    className="btn outline block"
                    disabled={writing}
                    onClick={() => void handleWriteSummary()}
                  >
                    Try again
                  </button>
                </div>
              ) : null}
            </div>
          </section>
        )}

        <section className="news-sheet-section" aria-label="Coverage">
          <h3>Coverage</h3>
          {coverageLine ? <p className="news-coverage-line">{coverageLine}</p> : null}
          {missingLine ? <p className="news-coverage-missing">{missingLine}</p> : null}
          <p className="news-coverage-note">{LEAN_DISCLAIMER}</p>
        </section>

        {story.articles.length > 0 ? (
          <section className="news-sheet-section" aria-label="Read the sources">
            <h3>Read the sources</h3>
            <ul className="news-sheet-list">
              {story.articles.map((article) => {
                const href = safeLink(article.url);
                const sourceName = outletName(story.outlets, article.outlet);
                const lean = outletLeanLabel(story.outlets, article.outlet);
                const age = timeAgo(article.publishedMs);
                const body = (
                  <>
                    <span className="news-source-head">
                      <span>
                        <span className="news-source-name">{sourceName}</span>
                        {` · ${lean}`}
                      </span>
                      <time>{age}</time>
                    </span>
                    <span className="news-source-title">{article.title}</span>
                  </>
                );
                return (
                  <li key={article.id}>
                    {href ? (
                      <a
                        className="news-source-link"
                        href={href}
                        target="_blank"
                        rel="noopener noreferrer"
                      >
                        {body}
                      </a>
                    ) : (
                      <div className="news-source-link">{body}</div>
                    )}
                  </li>
                );
              })}
            </ul>
          </section>
        ) : null}
      </div>
    </Sheet>
  );
}
