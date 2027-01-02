import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { buildToolsImage, errorText, toolsStatus } from "@/lib/commands";

const KEY = ["files", "tools-status"] as const;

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
    </section>
  );
}
