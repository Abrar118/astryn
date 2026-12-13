import { useState, type FormEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import { ChevronRight, FolderClosed, Users } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { addGdriveDocsSource, errorText, listGoogleDriveFolders, type GoogleDriveFolder } from "@/lib/commands";
import { useDocsSources } from "@/lib/queries";
import { SettingsZone } from "../SettingsPanel";

const isDrive = (f: GoogleDriveFolder) => f.location.startsWith("drive/");

/**
 * Pick Drive folders (or whole shared drives) as documentation sources. Browses from
 * the top level, drills into folders, or searches by name; each Add makes one Docs source.
 */
export function GoogleDrivePanel() {
  const qc = useQueryClient();
  const { data: sources } = useDocsSources();
  const [trail, setTrail] = useState<GoogleDriveFolder[]>([]);
  const [draft, setDraft] = useState("");
  const [search, setSearch] = useState("");
  const [adding, setAdding] = useState<string | null>(null);
  const parent = trail.length > 0 ? trail[trail.length - 1].location : null;

  const folders = useQuery({
    queryKey: ["google-drive-folders", parent, search],
    queryFn: () => listGoogleDriveFolders(parent, search || null),
    retry: false,
  });
  const picked = new Set((sources ?? []).filter((s) => s.kind === "gdrive").map((s) => s.location));

  const add = async (f: GoogleDriveFolder) => {
    setAdding(f.location);
    try {
      const saved = await addGdriveDocsSource(f.location);
      gooeyToast.success(`Added ${saved.name}`);
      for (const key of ["docs-sources", "docs-status", "docs-index-status"]) void qc.invalidateQueries({ queryKey: [key] });
    } catch (err) {
      gooeyToast.error("Could not add the Drive folder", { description: errorText(err) });
    } finally {
      setAdding(null);
    }
  };

  const submitSearch = (e: FormEvent) => {
    e.preventDefault();
    setTrail([]);
    setSearch(draft.trim());
  };

  const browse = (next: GoogleDriveFolder[]) => {
    setSearch("");
    setDraft("");
    setTrail(next);
  };

  return (
    <SettingsZone
      title="Drive folders"
      hint="Each folder or shared drive you add becomes a documentation source: its Google Docs (and Markdown or text files) are exported and cached for the Docs page."
    >
      <form className="flex gap-2" onSubmit={submitSearch} role="search">
        <Input
          aria-label="Search Drive folders"
          placeholder="Search folders by name"
          autoComplete="off"
          value={draft}
          onChange={(e) => setDraft(e.currentTarget.value)}
        />
        <Button type="submit" variant="outline">
          Search
        </Button>
      </form>

      <nav aria-label="Folder path" className="flex flex-wrap items-center gap-1 text-[13px] text-muted-foreground">
        <button type="button" className="cursor-pointer rounded px-1 hover:text-foreground" onClick={() => browse([])}>
          {search ? `Results for “${search}”` : "Shared drives and My Drive"}
        </button>
        {trail.map((t, i) => (
          <span key={t.location} className="flex items-center gap-1">
            <ChevronRight aria-hidden className="size-3" />
            <button type="button" className="cursor-pointer rounded px-1 hover:text-foreground" onClick={() => browse(trail.slice(0, i + 1))}>
              {t.name}
            </button>
          </span>
        ))}
      </nav>

      {folders.isError ? (
        <p role="alert" className="text-[13px] text-foreground">
          Couldn’t load folders. {errorText(folders.error)}
        </p>
      ) : folders.isPending ? (
        <p role="status" className="text-[13px] text-muted-foreground">
          Loading folders…
        </p>
      ) : folders.data.length === 0 ? (
        <p className="text-[13px] text-muted-foreground">No folders here.</p>
      ) : (
        <ul className="flex flex-col gap-0.5" aria-label="Drive folders">
          {folders.data.map((f) => (
            <li key={f.location} className="flex items-center gap-2 rounded-md px-1 py-0.5">
              {isDrive(f) ? <Users aria-hidden className="size-3.5 shrink-0 text-muted-foreground" /> : <FolderClosed aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />}
              <button
                type="button"
                aria-label={`Open ${f.name}`}
                className="min-w-0 flex-1 cursor-pointer truncate text-left text-[13px] text-foreground hover:underline"
                onClick={() => browse([...trail, f])}
              >
                {f.name}
              </button>
              {picked.has(f.location) ? (
                <span className="text-[12px] text-muted-foreground">Added</span>
              ) : (
                <Button type="button" variant="outline" size="sm" aria-label={`Add ${f.name}`} disabled={adding !== null} onClick={() => void add(f)}>
                  {adding === f.location ? "Adding…" : "Add"}
                </Button>
              )}
            </li>
          ))}
        </ul>
      )}
    </SettingsZone>
  );
}
