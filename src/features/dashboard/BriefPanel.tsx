import { useId, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { ChevronDown, ChevronRight } from "lucide-react";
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
    <section aria-labelledby={headingId} className="dash-zone px-4 py-3">
      <header className="flex min-w-0 items-center justify-between gap-3">
        <div className="flex min-w-0 items-baseline gap-2">
          <h2 id={headingId} className="text-[15px] font-semibold tracking-tight text-foreground">
            Brief
          </h2>
          {timeLabel && (
            <span className="text-[12px] tabular-nums text-muted-foreground">{timeLabel}</span>
          )}
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          <button
            type="button"
            disabled={running}
            onClick={() => void run(false)}
            className="dash-control rounded-md border border-border px-2 py-0.5 text-[12px] font-medium text-foreground transition-colors hover:bg-accent disabled:cursor-not-allowed disabled:opacity-50"
          >
            {running ? "Working…" : "Update"}
          </button>
          <button
            type="button"
            aria-expanded={!collapsed}
            aria-controls={bodyId}
            aria-label={collapsed ? "Expand brief" : "Collapse brief"}
            onClick={toggleCollapsed}
            className="dash-control flex size-6 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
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
            className="dash-control rounded-md border border-border px-2 py-0.5 font-medium text-foreground transition-colors hover:bg-accent disabled:cursor-not-allowed disabled:opacity-50"
          >
            Replace
          </button>
          <button
            type="button"
            onClick={() => setOtherModel(null)}
            className="dash-control rounded-md px-2 py-0.5 text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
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
        <div id={bodyId} className="mt-2">
          {brief ? (
            <p className="whitespace-pre-line text-[13px] leading-relaxed text-foreground">
              {brief.content}
            </p>
          ) : (
            <p className="text-[13px] text-muted-foreground">No brief yet.</p>
          )}
        </div>
      )}
    </section>
  );
}
