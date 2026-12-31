import { useEffect, useState, type FormEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import { ChevronRight, FolderClosed, Users } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  addGdriveDocsSource,
  errorText,
  listGoogleDriveFolders,
  type GoogleAccountStatus,
  type GoogleDriveFolder,
} from "@/lib/commands";
import { refreshDocsSource, useDocsSources } from "@/lib/queries";
import { SettingsZone } from "../SettingsPanel";

const isDrive = (f: GoogleDriveFolder) => f.location.startsWith("drive/");

/**
 * Pick Drive folders (or whole shared drives) as documentation sources. When
 * more than one Google account serves Drive, asks which account to browse.
 */
export function GoogleDrivePanel({ accounts }: { accounts: GoogleAccountStatus[] }) {
  const qc = useQueryClient();
  const { data: sources } = useDocsSources();
  const [selectedAccountId, setSelectedAccountId] = useState<string>(() => accounts[0]?.id ?? "");
  const [trail, setTrail] = useState<GoogleDriveFolder[]>([]);
  const [draft, setDraft] = useState("");
  const [search, setSearch] = useState("");
  const [adding, setAdding] = useState<string | null>(null);

  // Keep selectedAccountId valid if an account is removed or added.
  const activeAccount = accounts.find((a) => a.id === selectedAccountId) ?? accounts[0];
  const accountId = activeAccount?.id ?? null;

  useEffect(() => {
    if (accountId && accountId !== selectedAccountId) {
      setSelectedAccountId(accountId);
      setTrail([]);
      setDraft("");
      setSearch("");
    }
  }, [accountId, selectedAccountId]);

  const parent = trail.length > 0 ? trail[trail.length - 1].location : null;

  const folders = useQuery({
    queryKey: ["google-drive-folders", accountId, parent, search],
    queryFn: () => listGoogleDriveFolders(accountId, parent, search || null),
    enabled: !!accountId,
    retry: false,
  });
  const picked = new Set(
    (sources ?? []).filter((s) => s.kind === "gdrive" && s.accountId).map((s) => s.location),
  );

  const switchAccount = (nextId: string) => {
    setSelectedAccountId(nextId);
    setTrail([]);
    setDraft("");
    setSearch("");
  };

  const add = async (f: GoogleDriveFolder) => {
    if (!accountId) return;
    setAdding(f.location);
    try {
      const saved = await addGdriveDocsSource(accountId, f.location);
      gooeyToast.success(`Added ${saved.name}. Syncing it now.`);
      for (const key of ["docs-sources", "docs-status", "docs-index-status"]) void qc.invalidateQueries({ queryKey: [key] });
      void refreshDocsSource(qc, saved.id).catch((err) => {
        gooeyToast.error(`Couldn't sync ${saved.name}`, {
          description: `${errorText(err)} Open it in Docs to try again.`,
        });
      });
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
      hint="Each folder or shared drive you add becomes a documentation source: its Google Docs and Slides (and Markdown or text files) are exported and cached for the Docs page. Slides give their text only, no pictures."
    >
      {accounts.length > 1 && (
        <div className="flex flex-wrap items-center gap-2">
          <Label htmlFor="google-drive-account" className="text-[12px] text-muted-foreground">
            Account
          </Label>
          <select
            id="google-drive-account"
            aria-label="Google Drive account"
            value={accountId ?? ""}
            onChange={(e) => switchAccount(e.currentTarget.value)}
            className="dash-control h-8 rounded-lg border-0 bg-muted px-2.5 text-[13px] text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            {accounts.map((a) => (
              <option key={a.id} value={a.id}>
                {a.email ?? a.id}
              </option>
            ))}
          </select>
        </div>
      )}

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
        <ul className="flex flex-col gap-1" aria-label="Drive folders">
          {folders.data.map((f) => (
            <li key={f.location} className="-mx-1.5 flex items-center gap-2 rounded-lg px-1.5 py-1 transition-colors hover:bg-foreground/[0.04]">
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
