import { GitBranch, RefreshCw } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useAssistantSessions } from "@/lib/assistantQueries";

function formatDhakaDateTime(iso: string): string {
  const ms = Date.parse(iso);
  if (Number.isNaN(ms)) return iso;
  return new Intl.DateTimeFormat("en-GB", {
    timeZone: "Asia/Dhaka",
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  }).format(new Date(ms));
}

function statusLabel(status: string, exitCode: number | null): string {
  if (status === "ended" && exitCode !== null) {
    return `ended (exit ${exitCode})`;
  }
  return status;
}

export function SessionsTab() {
  const { data: sessions = [], isLoading, isError, isFetching, refetch } = useAssistantSessions();

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 items-center justify-between gap-2 border-b border-border px-4 py-2">
        <span className="text-[12px] text-muted-foreground">
          {sessions.length === 1 ? "1 session" : `${sessions.length} sessions`}
        </span>
        <Button
          type="button"
          variant="ghost"
          size="xs"
          disabled={isFetching}
          aria-label="Refresh sessions"
          onClick={() => void refetch()}
        >
          <RefreshCw className={`size-3.5 ${isFetching ? "animate-spin motion-reduce:animate-none" : ""}`} aria-hidden />
          Refresh
        </Button>
      </div>

      <div className="drawer-scrollbar flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto px-4 py-3">
        {isLoading && sessions.length === 0 && (
          <p className="text-[13px] text-muted-foreground">Loading sessions…</p>
        )}
        {isError && sessions.length === 0 && (
          <p role="alert" className="text-[13px] text-destructive">
            Couldn&apos;t load sessions.
          </p>
        )}
        {!isLoading && !isError && sessions.length === 0 && (
          <p className="text-[13px] text-muted-foreground">No coding sessions started yet.</p>
        )}

        {sessions.length > 0 && (
          <ul aria-label="Sessions" className="flex flex-col gap-2">
            {sessions.map((s) => {
              const failedExit = s.status === "ended" && s.exitCode !== null && s.exitCode !== 0;
              return (
                <li
                  key={s.id}
                  className="flex flex-col gap-1.5 rounded-lg border border-border bg-card p-3"
                >
                  <div className="flex items-start justify-between gap-2">
                    <div className="min-w-0 flex-1">
                      <p className="truncate text-[13px] font-medium text-foreground">
                        {s.projectName}
                      </p>
                      <p className="text-[12px] text-muted-foreground">{s.tool}</p>
                    </div>
                    <span
                      className={`shrink-0 rounded border px-1.5 py-0.5 text-[11px] font-medium tabular-nums ${
                        failedExit
                          ? "border-destructive/40 text-destructive"
                          : s.status === "running"
                            ? "border-border text-foreground"
                            : "border-border text-muted-foreground"
                      }`}
                    >
                      {statusLabel(s.status, s.exitCode)}
                    </span>
                  </div>

                  <div className="flex flex-wrap items-center justify-between gap-2 text-[12px] text-muted-foreground">
                    <span className="tabular-nums">{formatDhakaDateTime(s.startedAt)}</span>
                    <div className="flex items-center gap-2.5">
                      {s.branch && (
                        <span className="flex items-center gap-1 font-mono text-[11px] text-foreground">
                          <GitBranch className="size-3 text-muted-foreground" aria-hidden />
                          {s.branch}
                        </span>
                      )}
                      {s.changedFiles !== null && (
                        <span className="tabular-nums text-[11px]">
                          {s.changedFiles === 1 ? "1 changed file" : `${s.changedFiles} changed files`}
                        </span>
                      )}
                    </div>
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </div>
  );
}
