import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { buildToolsImage, errorText, getWebTools, setWebTools, toolsStatus } from "@/lib/commands";

const KEY = ["files", "tools-status"] as const;

const WEB_KEY = ["files", "web-tools"] as const;

/** Web search and page reading for the assistant, off until turned on here. */
function WebToolsRow() {
  const qc = useQueryClient();
  const web = useQuery({ queryKey: WEB_KEY, queryFn: getWebTools });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const change = async (on: boolean) => {
    setBusy(true);
    setError(null);
    try {
      qc.setQueryData(WEB_KEY, await setWebTools(on));
    } catch (err) {
      setError(errorText(err));
      await qc.invalidateQueries({ queryKey: WEB_KEY });
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="mt-4 border-t border-border pt-3">
      <h3 className="text-[13px] font-semibold text-foreground">Web search and page reading</h3>
      <p className="mt-1 text-[13px] text-muted-foreground">
        While working on a file, the assistant can search the web and read pages you typed or it found. Search words
        leave this computer. Search runs in a Docker container that only this computer can reach.
      </p>
      {web.data?.on && web.data.search !== "running" && (
        <p className="mt-1 text-[13px] text-muted-foreground">
          Page reading is on. Search isn't running; check Docker, then turn this off and on.
        </p>
      )}
      {error && (
        <p role="alert" className="mt-2 text-[13px] text-destructive">
          {error}
        </p>
      )}
      <Button
        type="button"
        variant="outline"
        size="sm"
        className="mt-2"
        disabled={busy || !web.data}
        aria-pressed={Boolean(web.data?.on)}
        onClick={() => void change(!web.data?.on)}
      >
        {busy ? "Working…" : web.data?.on ? "Turn off" : "Turn on"}
      </Button>
    </div>
  );
}

/** The container behind Word files, slides, diagrams and previews. */
export function FilesToolsPanel() {
  const qc = useQueryClient();
  const status = useQuery({ queryKey: KEY, queryFn: toolsStatus });
  const [building, setBuilding] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const build = async () => {
    setBuilding(true);
    setError(null);
    try {
      await buildToolsImage();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBuilding(false);
      await qc.invalidateQueries({ queryKey: KEY });
    }
  };

  const text =
    status.data?.docker === "missing"
      ? "Docker isn't installed. Install Docker or OrbStack to make Word files, slides and diagrams."
      : status.data?.docker === "stopped"
        ? "Docker isn't running. Start it, then check again."
        : status.data?.image
          ? "The tools container is built."
          : status.data
            ? "The tools container isn't built yet. Building downloads a few hundred megabytes."
            : "Checking Docker…";

  return (
    <section aria-label="File tools" className="rounded-xl border border-border bg-card p-4">
      <h2 className="text-[14px] font-semibold text-foreground">File tools</h2>
      <p className="mt-1 text-[13px] text-muted-foreground">{text}</p>
      {error && (
        <p role="alert" className="mt-2 text-[13px] text-destructive">
          {error}
        </p>
      )}
      <div className="mt-3 flex gap-2">
        {status.data?.docker === "ready" && (
          <Button type="button" size="sm" disabled={building} onClick={() => void build()}>
            {building ? "Building…" : status.data.image ? "Rebuild" : "Build"}
          </Button>
        )}
        <Button type="button" variant="outline" size="sm" onClick={() => void status.refetch()}>
          Check again
        </Button>
      </div>
      <WebToolsRow />
    </section>
  );
}
