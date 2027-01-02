import { useState } from "react";
import { Button } from "@/components/ui/button";
import type { FileEdits } from "@/lib/commands";

/** Shown over a file the assistant changed, until the owner accepts or undoes. */
export function EditsBar({
  edits,
  onAccept,
  onUndo,
}: {
  edits: FileEdits;
  onAccept: () => Promise<void>;
  onUndo: (all: boolean) => Promise<void>;
}) {
  const [busy, setBusy] = useState(false);
  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    try {
      await action();
    } finally {
      setBusy(false);
    }
  };
  const what = edits.created
    ? "Astryn made this file."
    : edits.original === null
      ? "Astryn changed this file."
      : edits.count === 1
      ? "Astryn made a change. The marks show it."
      : `Astryn made ${edits.count} changes. The marks show them.`;
  return (
    <div role="status" className="flex flex-wrap items-center gap-2 bg-muted px-3 py-1.5 text-[12px] text-foreground">
      <span aria-hidden className="size-1.5 shrink-0 rounded-full bg-primary" />
      <span className="min-w-0 flex-1">{what}</span>
      <Button type="button" size="xs" disabled={busy} onClick={() => void run(onAccept)}>
        Accept
      </Button>
      {edits.count > 1 && (
        <Button type="button" variant="outline" size="xs" disabled={busy} onClick={() => void run(() => onUndo(false))}>
          Undo last
        </Button>
      )}
      <Button type="button" variant="outline" size="xs" disabled={busy} onClick={() => void run(() => onUndo(true))}>
        {edits.count > 1 ? "Undo all" : "Undo"}
      </Button>
    </div>
  );
}
