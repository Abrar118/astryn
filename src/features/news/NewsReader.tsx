import { useEffect, useRef, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { gooeyToast } from "goey-toast";
import { ArrowLeft, Bookmark, ExternalLink } from "lucide-react";
import { Button } from "@/components/ui/button";
import { otherModelName } from "@/lib/assistantQueries";
import { errorText, summariseNewsStory } from "@/lib/commands";
import {
  LEAN_DISCLAIMER,
  NEWS_TOPIC_LABELS,
  coverageText,
  missingText,
  newestSafeArticleUrl,
  outletLeanLabel,
  outletName,
  safeLink,
  timeAgo,
  type StoryView,
} from "@/lib/newsTypes";
import { NewsThumb, NewsTopicIcon } from "./NewsThumb";

function openExternal(url: string) {
  void openUrl(url).catch(() => gooeyToast.error("Couldn't open the link"));
}

export function NewsReader({
  story,
  narrow,
  onBack,
  onToggleSave,
  onStoryUpdated,
}: {
  story: StoryView;
  narrow: boolean;
  onBack: () => void;
  onToggleSave: (story: StoryView) => void;
  onStoryUpdated: (updated: StoryView) => void;
}) {
  const [writing, setWriting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [otherModelError, setOtherModelError] = useState<string | null>(null);
  const currentIdRef = useRef(story.id);
  currentIdRef.current = story.id;

  useEffect(() => {
    setWriting(false);
    setError(null);
    setOtherModelError(null);
  }, [story.id]);

  const handleSummarise = async (replace: boolean) => {
    if (writing) return;
    const storyId = story.id;
    setWriting(true);
    setError(null);
    setOtherModelError(null);
    try {
      const updated = await summariseNewsStory(storyId, replace);
      onStoryUpdated(updated);
    } catch (err) {
      if (currentIdRef.current !== storyId) return;
      const text = errorText(err);
      if (otherModelName(err)) {
        setOtherModelError(text);
      } else {
        setError(text);
      }
    } finally {
      if (currentIdRef.current === storyId) {
        setWriting(false);
      }
    }
  };

  const primaryUrl = newestSafeArticleUrl(story.articles);
  const hasCurrentSummary = story.summaryCurrent && story.summary !== null;
  const summary = hasCurrentSummary ? story.summary : null;
  const coverageLine = coverageText(story.coverage);
  const missingLine = missingText(story.coverage);

  return (
    <article className="drawer-scrollbar flex h-full min-h-0 flex-col overflow-y-auto bg-background">
      <div className="mx-auto flex w-full max-w-[760px] flex-col gap-5 px-5 pt-4 pb-10">
        {narrow && (
          <div>
            <Button type="button" variant="ghost" size="sm" onClick={onBack}>
              <ArrowLeft className="size-4" aria-hidden />
              Back
            </Button>
          </div>
        )}

        <NewsThumb
          articleId={story.imageArticle}
          hasImage={story.hasImage}
          topic={story.topic}
          eager
          className="aspect-[16/9] max-h-[320px] w-full rounded-xl"
        />

        <div className="flex flex-col gap-3">
          <div className="flex flex-wrap items-center gap-2 text-[12px] text-muted-foreground">
            <span className="inline-flex items-center gap-1.5 rounded-full bg-secondary px-2.5 py-0.5 font-medium text-primary-text">
              <NewsTopicIcon topic={story.topic} className="size-3.5" />
              {NEWS_TOPIC_LABELS[story.topic]}
            </span>
            <time>{timeAgo(story.publishedMs)}</time>
          </div>

          <h2 className="text-[22px] leading-[1.25] font-semibold tracking-tight text-foreground">
            {story.title}
          </h2>

          <div className="flex flex-wrap items-center gap-2">
            <Button
              type="button"
              variant={story.saved ? "secondary" : "outline"}
              size="sm"
              aria-pressed={story.saved}
              onClick={() => onToggleSave(story)}
            >
              <Bookmark
                className={story.saved ? "size-3.5 fill-current text-primary-text" : "size-3.5"}
                aria-hidden
              />
              {story.saved ? "Saved" : "Save"}
            </Button>
            {primaryUrl && (
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={() => openExternal(primaryUrl)}
              >
                <ExternalLink className="size-3.5" aria-hidden />
                Open source
              </Button>
            )}
          </div>
        </div>

        {summary ? (
          <div className="flex flex-col gap-5">
            {summary.summary.trim() && (
              <section aria-label="Neutral summary" className="rounded-xl bg-card p-4">
                <p className="text-[14px] leading-relaxed text-foreground">{summary.summary}</p>
              </section>
            )}

            {summary.agreed.length > 0 && (
              <section aria-label="What sources agree on" className="flex flex-col gap-2">
                <h3 className="text-[12.5px] font-semibold text-muted-foreground">
                  What sources agree on
                </h3>
                <ul className="flex flex-col gap-1.5">
                  {summary.agreed.map((point, idx) => (
                    <li
                      key={idx}
                      className="rounded-lg bg-card px-3.5 py-2.5 text-[13.5px] leading-relaxed text-foreground"
                    >
                      {point}
                    </li>
                  ))}
                </ul>
              </section>
            )}

            {summary.differs.length > 0 && (
              <section aria-label="Where they differ" className="flex flex-col gap-2">
                <h3 className="text-[12.5px] font-semibold text-muted-foreground">
                  Where they differ
                </h3>
                <ul className="flex flex-col gap-1.5">
                  {summary.differs.map((item, idx) => (
                    <li
                      key={idx}
                      className="rounded-lg bg-card px-3.5 py-2.5 text-[13.5px] leading-relaxed text-foreground"
                    >
                      <p>{item.point}</p>
                      {item.outlets.length > 0 && (
                        <p className="mt-1 text-[12px] text-muted-foreground">
                          {item.outlets.map((id) => outletName(story.outlets, id)).join(", ")}
                        </p>
                      )}
                    </li>
                  ))}
                </ul>
              </section>
            )}

            {summary.framing.length > 0 && (
              <section aria-label="How they word it" className="flex flex-col gap-2">
                <h3 className="text-[12.5px] font-semibold text-muted-foreground">
                  How they word it
                </h3>
                <ul className="flex flex-col gap-1.5">
                  {summary.framing.map((item, idx) => (
                    <li
                      key={idx}
                      className="rounded-lg bg-card px-3.5 py-2.5 text-[13.5px] leading-relaxed"
                    >
                      <p className="text-[12px] font-medium text-primary-text">
                        {outletName(story.outlets, item.outlet)}
                      </p>
                      <p className="mt-0.5 italic text-foreground">&ldquo;{item.quote}&rdquo;</p>
                      <p className="mt-0.5 text-[12.5px] text-muted-foreground">{item.note}</p>
                    </li>
                  ))}
                </ul>
              </section>
            )}
          </div>
        ) : (
          <section aria-label="Neutral summary" className="flex flex-col gap-2.5 rounded-xl bg-card p-4">
            <div className="flex flex-wrap items-center gap-2">
              <Button
                type="button"
                size="sm"
                disabled={writing}
                onClick={() => void handleSummarise(false)}
              >
                {writing ? "Writing… this can take a minute." : "Write a neutral summary"}
              </Button>
            </div>
            {otherModelError && (
              <div role="alert" className="flex flex-wrap items-center gap-2 rounded-lg bg-muted px-3 py-2 text-[12.5px] text-foreground">
                <span className="min-w-0 flex-1 break-words">{otherModelError}</span>
                <Button
                  type="button"
                  size="xs"
                  disabled={writing}
                  onClick={() => void handleSummarise(true)}
                >
                  Unload it and continue
                </Button>
              </div>
            )}
            {error && (
              <div role="alert" className="flex flex-wrap items-center gap-2 rounded-lg bg-muted px-3 py-2 text-[12.5px] text-destructive">
                <span className="min-w-0 flex-1 break-words">{error}</span>
                <Button
                  type="button"
                  variant="outline"
                  size="xs"
                  disabled={writing}
                  onClick={() => void handleSummarise(false)}
                >
                  Try again
                </Button>
              </div>
            )}
          </section>
        )}

        <section aria-label="Coverage" className="flex flex-col gap-1.5 rounded-xl bg-card p-4">
          <h3 className="text-[12.5px] font-semibold text-muted-foreground">Coverage</h3>
          {coverageLine && <p className="text-[13.5px] text-foreground">{coverageLine}</p>}
          {missingLine && <p className="text-[13px] text-warning">{missingLine}</p>}
          <p className="text-[12px] text-muted-foreground">{LEAN_DISCLAIMER}</p>
        </section>

        {story.articles.length > 0 && (
          <section aria-label="Read the sources" className="flex flex-col gap-2">
            <h3 className="text-[12.5px] font-semibold text-muted-foreground">Read the sources</h3>
            <ul className="flex flex-col gap-1.5">
              {story.articles.map((article) => {
                const href = safeLink(article.url);
                const sourceName = outletName(story.outlets, article.outlet);
                const lean = outletLeanLabel(story.outlets, article.outlet);
                const age = timeAgo(article.publishedMs);
                const content = (
                  <>
                    <div className="flex items-center justify-between gap-2 text-[12px] text-muted-foreground">
                      <span>
                        <span className="font-medium text-foreground">{sourceName}</span>
                        {` · ${lean}`}
                      </span>
                      <time>{age}</time>
                    </div>
                    <p className="mt-0.5 text-[13.5px] leading-snug text-foreground">
                      {article.title}
                    </p>
                  </>
                );
                return (
                  <li key={article.id}>
                    {href ? (
                      <button
                        type="button"
                        onClick={() => openExternal(href)}
                        className="dash-control w-full rounded-lg bg-card px-3.5 py-2.5 text-left transition-colors hover:bg-accent"
                      >
                        {content}
                      </button>
                    ) : (
                      <div className="rounded-lg bg-card px-3.5 py-2.5">{content}</div>
                    )}
                  </li>
                );
              })}
            </ul>
          </section>
        )}
      </div>
    </article>
  );
}
