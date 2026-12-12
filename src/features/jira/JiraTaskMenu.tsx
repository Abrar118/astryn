import { useEffect, useRef } from "react";
import { useSearchParams } from "react-router-dom";
import { openUrl } from "@tauri-apps/plugin-opener";
import { gooeyToast } from "goey-toast";
import { Copy, ExternalLink, Maximize2, PanelRight, SquareSplitHorizontal } from "lucide-react";
import type { Task } from "@/lib/tracker";
import { useWorkspace } from "@/lib/tabs";

const ITEM =
  "lt-focus flex w-full cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-left text-[13px] text-foreground hover:bg-accent focus-visible:bg-accent";

/** Right-click menu for a Jira ticket: navigation and links only, since Jira tasks are read-only here. */
export function JiraTaskMenu({ task, x, y, onClose }: { task: Task; x: number; y: number; onClose: () => void }) {
  const [, setParams] = useSearchParams();
  const { openIssueTab, openIssueInRightSplit } = useWorkspace();
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    ref.current?.querySelector<HTMLElement>("button")?.focus();
    const onDoc = (e: MouseEvent) => ref.current && !ref.current.contains(e.target as Node) && onClose();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        const items = [...(ref.current?.querySelectorAll<HTMLElement>("button") ?? [])];
        const i = items.indexOf(document.activeElement as HTMLElement);
        items[(i + (e.key === "ArrowDown" ? 1 : -1) + items.length) % items.length]?.focus();
        e.preventDefault();
      }
    };
    document.addEventListener("mousedown", onDoc);
    document.addEventListener("keydown", onKey);
    window.addEventListener("resize", onClose);
    return () => {
      document.removeEventListener("mousedown", onDoc);
      document.removeEventListener("keydown", onKey);
      window.removeEventListener("resize", onClose);
    };
  }, [onClose]);

  const run = (fn: () => void) => () => {
    fn();
    onClose();
  };

  return (
    <div
      ref={ref}
      role="menu"
      aria-label={`${task.identifier} actions`}
      className="lt-overlay fixed z-50 w-56 rounded-lg border border-border bg-popover p-1"
      style={{ left: Math.min(x, window.innerWidth - 232), top: Math.min(y, window.innerHeight - 190) }}
    >
      <button type="button" className={ITEM} onClick={run(() => setParams({ issue: task.id }))}>
        <PanelRight className="size-4 text-muted-foreground" /> Open
      </button>
      <button type="button" className={ITEM} onClick={run(() => openIssueTab(task.id))}>
        <Maximize2 className="size-4 text-muted-foreground" /> Open in new tab
      </button>
      <button type="button" className={ITEM} onClick={run(() => openIssueInRightSplit(task.id))}>
        <SquareSplitHorizontal className="size-4 text-muted-foreground" /> Open to the side
      </button>
      <div className="my-1 h-px bg-border" />
      <button
        type="button"
        className={ITEM}
        onClick={run(() => void openUrl(task.url).catch(() => gooeyToast.error("Couldn't open the link")))}
      >
        <ExternalLink className="size-4 text-muted-foreground" /> Open in Jira
      </button>
      <button
        type="button"
        className={ITEM}
        onClick={run(() => void navigator.clipboard?.writeText(task.identifier).catch(() => undefined))}
      >
        <Copy className="size-4 text-muted-foreground" /> Copy key
      </button>
    </div>
  );
}
