import { useEffect, useRef, useState, type MouseEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { PreviewCard } from "@/features/drawer/milkdownPreviewNode";
import { safeExternalUrl } from "@/lib/links";

const OPEN_MS = 300;
/** Long enough to move the pointer from the link onto the card. */
const CLOSE_MS = 200;
const CARD_WIDTH = 360;

/** Shows a preview card under any web link the pointer rests on. */
export function LinkHover({ children }: { children: ReactNode }) {
  const [card, setCard] = useState<{ url: string; left: number; top: number } | null>(null);
  const timer = useRef(0);
  useEffect(() => () => window.clearTimeout(timer.current), []);

  const later = (ms: number, next: typeof card) => {
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setCard(next), ms);
  };

  const over = (event: MouseEvent) => {
    const link = (event.target as HTMLElement).closest("a[href]");
    const url = link && safeExternalUrl(link.getAttribute("href") ?? "");
    if (!link || !url) {
      later(CLOSE_MS, null);
      return;
    }
    const box = link.getBoundingClientRect();
    later(OPEN_MS, {
      url,
      left: Math.max(8, Math.min(box.left, window.innerWidth - CARD_WIDTH - 8)),
      top: box.bottom + 6,
    });
  };

  return (
    <div onMouseOver={over} onMouseLeave={() => later(CLOSE_MS, null)} onWheel={() => later(0, null)}>
      {children}
      {card &&
        createPortal(
          <div
            data-link-hover
            className="astryn-prose fixed z-50 rounded-lg bg-popover shadow-lg"
            style={{ left: card.left, top: card.top, width: CARD_WIDTH }}
            onMouseEnter={() => window.clearTimeout(timer.current)}
            onMouseLeave={() => later(CLOSE_MS, null)}
          >
            <PreviewCard url={card.url} />
          </div>,
          document.body,
        )}
    </div>
  );
}
