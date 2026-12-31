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

function toolLabel(tool: string): string {
  const normalized = tool.toLowerCase();
  if (normalized === "claude") return "Claude Code";
  if (normalized === "antigravity") return "Antigravity";
  return tool;
}

function statusLabel(status: string, exitCode: number | null): string {
  if (status === "ended") {
    if (exitCode !== null && exitCode !== 0) {
      return "Stopped with an error";
    }
    return "Finished";
  }
  return status;
}

export function SessionsTab() {
  const { data: sessions = [], isLoading, isError, isFetching, refetch } = useAssistantSessions();

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 items-center justify-between gap-2 px-4 pt-1 pb-2">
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

      <div className="drawer-scrollbar flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto px-3 pb-3">
        {isLoading && sessions.length === 0 && (
          <p className="px-1 text-[13px] text-muted-foreground">Loading sessions…</p>
        )}
        {isError && sessions.length === 0 && (
          <p role="alert" className="px-1 text-[13px] text-destructive">
            Couldn&apos;t load sessions.
          </p>
        )}
        {!isLoading && !isError && sessions.length === 0 && (
          <p className="px-1.5 py-2 text-[13px] text-muted-foreground">No coding sessions started yet.</p>
        )}

        {sessions.length > 0 && (
          <ul aria-label="Sessions" className="flex flex-col gap-2">
            {sessions.map((s) => {
              const failedExit = s.status === "ended" && s.exitCode !== null && s.exitCode !== 0;
              const dotClass = failedExit
                ? "bg-destructive"
                : s.status === "running"
                  ? "bg-info"
                  : s.status === "ended"
                    ? "bg-success"
                    : "bg-muted-foreground";
              return (
                <li
                  key={s.id}
                  className="flex flex-col gap-2 rounded-xl bg-card p-3.5 shadow-[0_1px_2px_var(--overlay-shadow)] dark:bg-muted dark:shadow-none"
                >
                  <div className="flex items-start justify-between gap-2">
                    <div className="min-w-0 flex-1">
                      <p className="truncate text-[14px] font-semibold text-foreground">
                        {s.projectName}
                      </p>
                      <p className="text-[12px] text-muted-foreground">{toolLabel(s.tool)}</p>
                    </div>
                    <span
                      className={`inline-flex shrink-0 items-center gap-1.5 text-[12px] ${
                        failedExit
                          ? "text-destructive"
                          : s.status === "running"
                            ? "text-foreground"
                            : "text-muted-foreground"
                      }`}
                    >
                      <span aria-hidden className={`size-[7px] rounded-full ${dotClass}`} />
                      {statusLabel(s.status, s.exitCode)}
                    </span>
                  </div>

                  <div className="flex flex-wrap items-center justify-between gap-2 pt-1 text-[12px] text-muted-foreground">
                    <span className="tabular-nums">{formatDhakaDateTime(s.startedAt)}</span>
                    <div className="flex items-center gap-2.5">
                      {s.branch && (
                        <span className="flex items-center gap-1 font-mono text-[11.5px] text-foreground">
                          <GitBranch className="size-3 text-muted-foreground" aria-hidden />
                          {s.branch}
                        </span>
                      )}
                      {s.changedFiles !== null && (
                        <span className="tabular-nums text-[11.5px]">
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
