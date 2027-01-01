import { useId, useLayoutEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { ChevronDown, ChevronRight } from "lucide-react";
import { BriefText } from "@/lib/BriefText";
import { errorText, runAssistantBrief } from "@/lib/commands";
import { ASSISTANT_KEYS, otherModelName, useBrief } from "@/lib/assistantQueries";
import { formatDhakaTime } from "./assistantItems";

const COLLAPSED_KEY = "astryn.briefCollapsed";

function loadCollapsed(): boolean {
  try {
    return localStorage.getItem(COLLAPSED_KEY) === "true";
  } catch {
    return false;
  }
}

function saveCollapsed(collapsed: boolean) {
  try {
    localStorage.setItem(COLLAPSED_KEY, String(collapsed));
  } catch {
    // Storage unavailable: keep the toggle working in memory.
  }
}

export function BriefPanel() {
  const headingId = useId();
  const bodyId = useId();
  const qc = useQueryClient();
  const briefQuery = useBrief();
  const [collapsed, setCollapsed] = useState(loadCollapsed);
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [otherModel, setOtherModel] = useState<string | null>(null);

  const brief = briefQuery.data ?? null;
  const [full, setFull] = useState(false);
  const [clipped, setClipped] = useState(false);
  const textRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = textRef.current;
    if (el && !full) setClipped(el.scrollHeight > el.clientHeight);
  }, [brief?.content, collapsed, full]);
  const timeLabel = brief ? formatDhakaTime(brief.createdAt) : "";

  const toggleCollapsed = () => {
    setCollapsed((prev) => {
      const next = !prev;
      saveCollapsed(next);
      return next;
    });
  };

  const run = async (replace: boolean) => {
    setRunning(true);
    setError(null);
    setOtherModel(null);
    try {
      await runAssistantBrief(replace);
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.brief });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.attention });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.status });
    } catch (err) {
      const other = otherModelName(err);
      if (other) {
        setOtherModel(other);
      } else {
        setError(errorText(err));
      }
    } finally {
      setRunning(false);
    }
  };

  return (
    <section aria-labelledby={headingId} className="dash-panel p-1">
      <div className="px-4 py-2">
        <header className="flex min-w-0 items-center justify-between gap-3">
          <div className="flex min-w-0 items-baseline gap-2.5">
            <h2 id={headingId} className="text-[15px] font-semibold tracking-tight text-foreground">
              Brief
            </h2>
            {timeLabel && (
              <span className="font-mono text-[12px] tabular-nums text-muted-foreground">{timeLabel}</span>
            )}
          </div>
          <div className="flex shrink-0 items-center gap-1.5">
            <button
              type="button"
              disabled={running}
              onClick={() => void run(false)}
              className="dash-control rounded-lg bg-muted px-2.5 py-1 text-[12px] font-medium text-foreground transition-colors hover:bg-accent disabled:cursor-not-allowed disabled:opacity-50"
            >
              {running ? "Working…" : "Update"}
            </button>
            <button
              type="button"
              aria-expanded={!collapsed}
              aria-controls={bodyId}
              aria-label={collapsed ? "Expand brief" : "Collapse brief"}
              onClick={toggleCollapsed}
              className="dash-control flex size-7 items-center justify-center rounded-lg text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
            >
              {collapsed ? <ChevronRight className="size-3.5" /> : <ChevronDown className="size-3.5" />}
            </button>
          </div>
        </header>
        {otherModel && (
          <div className="mt-2 flex flex-wrap items-center gap-2 text-[12px] text-foreground">
            <span>{otherModel} is loaded. Replace it?</span>
            <button
              type="button"
              disabled={running}
              onClick={() => void run(true)}
              className="dash-control rounded-lg bg-muted px-2.5 py-1 font-medium text-foreground transition-colors hover:bg-accent disabled:cursor-not-allowed disabled:opacity-50"
            >
              Replace
            </button>
            <button
              type="button"
              onClick={() => setOtherModel(null)}
              className="dash-control rounded-lg px-2 py-1 text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
            >
              Keep it
            </button>
          </div>
        )}
        {error && (
          <p role="alert" className="mt-2 text-[12px] text-destructive">
            {error}
          </p>
        )}
        {!collapsed && (
          <div id={bodyId} className="mt-1 max-w-[80ch] text-[13px]">
            {brief?.content.trim() ? (
              <>
                <div ref={textRef} className={full ? "astryn-prose break-words" : "astryn-prose max-h-24 overflow-hidden break-words"}>
                  <BriefText content={brief.content} />
                </div>
                {clipped && (
                  <button
                    type="button"
                    aria-expanded={full}
                    onClick={() => setFull((v) => !v)}
                    className="dash-control mt-1 rounded-md text-[12px] font-medium text-foreground underline-offset-4 hover:underline"
                  >
                    {full ? "Show less" : "Show more"}
                  </button>
                )}
              </>
            ) : (
              <p className="text-[13px] text-muted-foreground">No brief yet.</p>
            )}
          </div>
        )}
      </div>
    </section>
  );
}
