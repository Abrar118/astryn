import { useEffect, useRef, useState } from "react";
import {
  Atom,
  Bot,
  Briefcase,
  Clapperboard,
  Cpu,
  Flag,
  FlaskConical,
  Globe,
  Monitor,
  Sparkles,
  Trophy,
} from "lucide-react";
import { useNewsImage } from "@/lib/newsQueries";
import type { NewsTopic } from "@/lib/newsTypes";
import { cn } from "@/lib/utils";

export function NewsTopicIcon({
  topic,
  className,
}: {
  topic: NewsTopic;
  className?: string;
}) {
  switch (topic) {
    case "bangladesh":
      return <Flag aria-hidden className={className} />;
    case "world":
      return <Globe aria-hidden className={className} />;
    case "technology":
      return <Monitor aria-hidden className={className} />;
    case "ai":
      return <Sparkles aria-hidden className={className} />;
    case "llm":
      return <Bot aria-hidden className={className} />;
    case "hardware":
      return <Cpu aria-hidden className={className} />;
    case "quantum":
      return <Atom aria-hidden className={className} />;
    case "research":
      return <FlaskConical aria-hidden className={className} />;
    case "sports":
      return <Trophy aria-hidden className={className} />;
    case "entertainment":
      return <Clapperboard aria-hidden className={className} />;
    case "business":
      return <Briefcase aria-hidden className={className} />;
  }
}

export function NewsThumb({
  articleId,
  hasImage,
  topic,
  eager = false,
  className,
}: {
  articleId: number | null;
  hasImage: boolean;
  topic: NewsTopic;
  eager?: boolean;
  className?: string;
}) {
  const containerRef = useRef<HTMLDivElement>(null);
  const [visible, setVisible] = useState(
    () => eager || typeof IntersectionObserver === "undefined",
  );
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    setFailed(false);
  }, [articleId]);

  useEffect(() => {
    if (eager || visible || typeof IntersectionObserver === "undefined") {
      return;
    }
    const el = containerRef.current;
    if (!el) {
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          setVisible(true);
          observer.disconnect();
        }
      },
      { rootMargin: "120px" },
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, [eager, visible]);

  const shouldLoad = hasImage && articleId !== null && visible && !failed;
  const { data: src } = useNewsImage(articleId, shouldLoad);

  return (
    <div
      ref={containerRef}
      className={cn(
        "flex shrink-0 items-center justify-center overflow-hidden bg-muted text-muted-foreground",
        className,
      )}
    >
      {shouldLoad && src ? (
        <img
          src={src}
          alt=""
          loading="lazy"
          decoding="async"
          onError={() => setFailed(true)}
          className="h-full w-full object-cover"
        />
      ) : (
        <NewsTopicIcon topic={topic} className={eager ? "size-8 opacity-60" : "size-5 opacity-60"} />
      )}
    </div>
  );
}
