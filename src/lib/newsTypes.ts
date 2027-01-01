/** Shared types and pure formatting helpers for News (used by desktop and phone). */

export type NewsLean = "left" | "centre" | "right";

export type NewsTopic =
  | "ai"
  | "llm"
  | "hardware"
  | "quantum"
  | "research"
  | "technology"
  | "bangladesh"
  | "world"
  | "business"
  | "sports"
  | "entertainment";

/** In the order the filter chips show them. */
export const NEWS_TOPICS: readonly NewsTopic[] = [
  "ai",
  "llm",
  "hardware",
  "quantum",
  "research",
  "technology",
  "bangladesh",
  "world",
  "business",
  "sports",
  "entertainment",
];

export const NEWS_TOPIC_LABELS: Record<NewsTopic, string> = {
  ai: "AI",
  llm: "Local LLMs",
  hardware: "Chips",
  quantum: "Quantum",
  research: "Research",
  technology: "Technology",
  bangladesh: "Bangladesh",
  world: "World",
  business: "Business",
  sports: "Sports",
  entertainment: "Entertainment",
};

export interface NewsOutletView {
  id: string;
  name: string;
  lean: NewsLean | null;
  note: string;
}

export interface NewsArticleView {
  id: number;
  outlet: string;
  title: string;
  summary: string;
  url: string;
  publishedMs: number;
}

export interface NewsCoverage {
  left: number;
  centre: number;
  right: number;
  unrated: number;
  missing: NewsLean | null;
}

export interface NewsDiffer {
  point: string;
  outlets: string[];
}

export interface NewsFraming {
  outlet: string;
  note: string;
  quote: string;
}

export interface NewsSummary {
  summary: string;
  agreed: string[];
  differs: NewsDiffer[];
  framing: NewsFraming[];
}

export interface StoryView {
  id: number;
  title: string;
  topic: NewsTopic;
  topics: NewsTopic[];
  publishedMs: number;
  saved: boolean;
  hasImage: boolean;
  imageArticle: number | null;
  outlets: NewsOutletView[];
  articles: NewsArticleView[];
  coverage: NewsCoverage;
  summary: NewsSummary | null;
  summaryCurrent: boolean;
}

export interface NewsPage {
  stories: StoryView[];
  more: boolean;
}

const MINUTE_MS = 60_000;
const HOUR_MS = 60 * MINUTE_MS;
const DAY_MS = 24 * HOUR_MS;

/** Short relative age such as "now", "12m", "3h", or "2d". */
export function timeAgo(publishedMs: number, nowMs: number = Date.now()): string {
  const diff = Math.max(0, nowMs - publishedMs);
  if (diff < MINUTE_MS) {
    return "now";
  }
  if (diff < HOUR_MS) {
    return `${Math.floor(diff / MINUTE_MS)}m`;
  }
  if (diff < DAY_MS) {
    return `${Math.floor(diff / HOUR_MS)}h`;
  }
  return `${Math.floor(diff / DAY_MS)}d`;
}

/** Short outlets summary such as "BBC News" or "BBC News + 4". */
export function outletsText(outlets: ReadonlyArray<Pick<NewsOutletView, "name">>): string {
  if (outlets.length === 0) {
    return "";
  }
  if (outlets.length === 1) {
    return outlets[0].name;
  }
  return `${outlets[0].name} + ${outlets.length - 1}`;
}

/** Human-readable lean counts, e.g. "2 left, 3 centre, 1 right, 2 not rated". */
export function coverageText(
  coverage: Pick<NewsCoverage, "left" | "centre" | "right" | "unrated">,
): string {
  const parts: string[] = [];
  if (coverage.left > 0) parts.push(`${coverage.left} left`);
  if (coverage.centre > 0) parts.push(`${coverage.centre} centre`);
  if (coverage.right > 0) parts.push(`${coverage.right} right`);
  if (coverage.unrated > 0) parts.push(`${coverage.unrated} not rated`);
  return parts.join(", ");
}

/** Warning sentence when one side is absent from coverage, else null. */
export function missingText(coverage: Pick<NewsCoverage, "missing">): string | null {
  if (coverage.missing === "right") {
    return "No right-leaning source has covered this.";
  }
  if (coverage.missing === "left") {
    return "No left-leaning source has covered this.";
  }
  return null;
}

/** Returns the normalized URL string only for valid https links, else null. */
export function safeLink(raw: string | null | undefined): string | null {
  if (!raw) {
    return null;
  }
  try {
    const parsed = new URL(raw);
    return parsed.protocol === "https:" ? parsed.href : null;
  } catch {
    return null;
  }
}

/** Display name for an outlet id within a story, falling back to the id itself. */
export function outletName(
  outlets: ReadonlyArray<Pick<NewsOutletView, "id" | "name">>,
  outletId: string,
): string {
  return outlets.find((o) => o.id === outletId)?.name ?? outletId;
}

/** Lean label for an outlet id within a story, or "not rated". */
export function outletLeanLabel(
  outlets: ReadonlyArray<Pick<NewsOutletView, "id" | "lean">>,
  outletId: string,
): string {
  return outlets.find((o) => o.id === outletId)?.lean ?? "not rated";
}

/** Short preview text: the summary text when present, else the longest article summary. */
export function storySnippet(story: Pick<StoryView, "summary" | "articles">): string {
  const summaryText = story.summary?.summary.trim();
  if (summaryText) {
    return summaryText;
  }
  let longest = "";
  for (const article of story.articles) {
    const text = article.summary.trim();
    if (text.length > longest.length) {
      longest = text;
    }
  }
  return longest;
}

/** Newest article's safe https URL for opening or sharing, else any article's safe https URL. */
export function newestSafeArticleUrl(
  articles: ReadonlyArray<Pick<NewsArticleView, "url" | "publishedMs">>,
): string | null {
  const ordered = [...articles].sort((a, b) => b.publishedMs - a.publishedMs);
  for (const article of ordered) {
    const safe = safeLink(article.url);
    if (safe) {
      return safe;
    }
  }
  return null;
}

export const LEAN_DISCLAIMER =
  "Lean labels are a rough guide by outlet, not a judgement of this story.";
