import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import { Button } from "@/components/ui/button";
import { addFileNote, deleteFileNote, errorText, listFileNotes, setFileNoteDone } from "@/lib/commands";

const notesKey = (folderId: number, path: string) => ["files", "notes", folderId, path] as const;

export function useFileNotes(folderId: number, path: string) {
  return useQuery({ queryKey: notesKey(folderId, path), queryFn: () => listFileNotes(folderId, path) });
}

/** Comments on highlighted text. Open ones go with a chat message about the file. */
export function Notes({
  folderId,
  path,
  selection,
  page = null,
}: {
  folderId: number;
  path: string;
  selection: string;
  /** The PDF page the highlight is on. */
  page?: number | null;
}) {
  const qc = useQueryClient();
  const notes = useFileNotes(folderId, path);
  /** The highlight the note being written is about. */
  const [quote, setQuote] = useState<{ text: string; page: number | null } | null>(null);
  const [comment, setComment] = useState("");

  const run = async (action: () => Promise<void>) => {
    try {
      await action();
      await qc.invalidateQueries({ queryKey: notesKey(folderId, path) });
      return true;
    } catch (err) {
      gooeyToast.error("Couldn't save the note", { description: errorText(err) });
      return false;
    }
  };

  const add = async () => {
    if (!quote || !comment.trim()) return;
    if (await run(() => addFileNote(folderId, path, quote.page, quote.text, comment))) {
      setQuote(null);
      setComment("");
    }
  };

  const list = notes.data ?? [];
  if (!selection && !quote && list.length === 0) return null;

  return (
    <div className="flex max-h-48 shrink-0 flex-col gap-1.5 overflow-y-auto border-t border-border px-3 py-2">
      {quote ? (
        <form
          className="flex items-center gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            void add();
          }}
        >
          <input
            autoFocus
            aria-label="Note on the highlighted text"
            placeholder="What should change here?"
            value={comment}
            maxLength={1000}
            onChange={(e) => setComment(e.currentTarget.value)}
            onKeyDown={(e) => e.key === "Escape" && setQuote(null)}
            className="dash-control min-w-0 flex-1 rounded-md bg-muted px-2 py-1 text-[13px] text-foreground"
          />
          <Button type="submit" size="xs" disabled={!comment.trim()}>
            Save note
          </Button>
          <Button type="button" variant="ghost" size="xs" onClick={() => setQuote(null)}>
            Cancel
          </Button>
        </form>
      ) : (
        selection && (
          <Button type="button" variant="outline" size="xs" className="self-start" onClick={() => setQuote({ text: selection, page })}>
            Add note on highlight
          </Button>
        )
      )}
      {list.length > 0 && (
        <ul aria-label="Notes" className="flex flex-col gap-1">
          {list.map((note) => (
            <li key={note.id} className="flex items-baseline gap-2 text-[12px]">
              <span className="min-w-0 flex-1 truncate" title={`${note.quote}\n\n${note.comment}`}>
                <span className={note.status === "done" ? "text-muted-foreground line-through" : "text-foreground"}>
                  {note.comment}
                </span>
                <span className="text-muted-foreground">
                  {" "}
                  {note.page ? `p. ${note.page}, ` : ""}on “{note.quote}”
                </span>
              </span>
              <Button
                type="button"
                variant="ghost"
                size="xs"
                onClick={() => void run(() => setFileNoteDone(note.id, note.status !== "done"))}
              >
                {note.status === "done" ? "Reopen" : "Done"}
              </Button>
              <Button type="button" variant="ghost" size="xs" onClick={() => void run(() => deleteFileNote(note.id))}>
                Delete
              </Button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
