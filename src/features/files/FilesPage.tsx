import { useState, useSyncExternalStore } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { FolderPlus } from "lucide-react";
import { gooeyToast } from "goey-toast";
import { Button } from "@/components/ui/button";
import { addFileFolder, errorText, listFileFolders, listFiles, removeFileFolder } from "@/lib/commands";
import { draftKey, draftsVersion, getDraft, lastOpen, subscribeDrafts } from "./drafts";
import { FileTree } from "./FileTree";
import { FILE_KEYS, OpenFile } from "./OpenFile";

/** The list is read again this often, so files made elsewhere appear. */
const LIST_MS = 5_000;

const folderName = (path: string) => path.split(/[\\/]/).filter(Boolean).pop() ?? path;

export function FilesPage() {
  const qc = useQueryClient();
  useSyncExternalStore(subscribeDrafts, draftsVersion);
  const folders = useQuery({ queryKey: FILE_KEYS.folders, queryFn: listFileFolders });
  const [pickedFolder, setPickedFolder] = useState(lastOpen.folderId);
  const [path, setPath] = useState(lastOpen.path);
  const [removing, setRemoving] = useState(false);
  const folder = folders.data?.find((f) => f.id === pickedFolder) ?? folders.data?.[0];
  const listing = useQuery({
    queryKey: FILE_KEYS.list(folder?.id ?? 0),
    queryFn: () => listFiles(folder!.id),
    enabled: Boolean(folder),
    refetchInterval: LIST_MS,
  });

  const open = (folderId: number, next: string | null) => {
    lastOpen.folderId = folderId;
    lastOpen.path = next;
    setPickedFolder(folderId);
    setPath(next);
    setRemoving(false);
  };

  const add = async () => {
    try {
      const added = await addFileFolder();
      if (!added) return;
      await qc.invalidateQueries({ queryKey: FILE_KEYS.folders });
      open(added.id, null);
    } catch (err) {
      gooeyToast.error("Couldn't add the folder", { description: errorText(err) });
    }
  };

  const remove = async () => {
    if (!folder) return;
    if (!removing) {
      setRemoving(true);
      return;
    }
    try {
      await removeFileFolder(folder.id);
      open(0, null);
      await qc.invalidateQueries({ queryKey: FILE_KEYS.folders });
    } catch (err) {
      gooeyToast.error("Couldn't remove the folder", { description: errorText(err) });
    }
  };

  if (folders.isLoading) return <p className="p-6 text-[13px] text-muted-foreground">Loading…</p>;
  if (folders.error) {
    return (
      <p role="alert" className="p-6 text-[13px] text-destructive">
        {errorText(folders.error)}
      </p>
    );
  }
  if (!folder) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 p-6 text-center">
        <p className="text-[14px] text-foreground">Pick a folder to work in.</p>
        <p className="max-w-sm text-[13px] text-muted-foreground">
          Markdown, text, LaTeX, PDF, Word, slide and picture files in it open here. The assistant can only reach folders you pick.
        </p>
        <Button type="button" size="sm" onClick={() => void add()}>
          Add folder
        </Button>
      </div>
    );
  }

  const shown = path && listing.data?.nodes.some((n) => n.path === path && n.kind === "blob") ? path : null;

  const beside = shown?.replace(/\.tex$/i, ".pdf");
  const pdfPath = beside !== shown && listing.data?.nodes.some((n) => n.path === beside) ? beside : null;

  return (
    <div className="flex h-full min-h-0">
      <aside aria-label="Folder" className="flex w-64 shrink-0 flex-col gap-2 border-r border-border p-2">
        <div className="flex items-center gap-1.5">
          <select
            aria-label="Folder"
            value={folder.id}
            onChange={(e) => open(Number(e.currentTarget.value), null)}
            className="dash-control min-w-0 flex-1 rounded-md bg-muted px-2 py-1 text-[13px] text-foreground"
          >
            {folders.data!.map((f) => (
              <option key={f.id} value={f.id} title={f.path}>
                {folderName(f.path)}
              </option>
            ))}
          </select>
          <Button type="button" variant="ghost" size="icon-xs" aria-label="Add folder" onClick={() => void add()}>
            <FolderPlus className="size-3.5" aria-hidden />
          </Button>
        </div>
        <div className="min-h-0 flex-1 overflow-y-auto">
          {listing.error && (
            <p role="alert" className="px-2 text-[12px] text-destructive">
              {errorText(listing.error)}
            </p>
          )}
          {listing.data && listing.data.nodes.length === 0 && (
            <p className="px-2 text-[12px] text-muted-foreground">No files that open here.</p>
          )}
          {listing.data && (
            <FileTree
              key={folder.id}
              nodes={listing.data.nodes}
              selected={shown}
              unsaved={(p) => Boolean(getDraft(draftKey(folder.id, p)))}
              onOpen={(p) => open(folder.id, p)}
            />
          )}
          {listing.data?.truncated && (
            <p className="px-2 py-1 text-[12px] text-muted-foreground">Not every file is listed.</p>
          )}
        </div>
        <Button type="button" variant="ghost" size="xs" onClick={() => void remove()} className="self-start">
          {removing ? "Press again to remove" : "Remove folder"}
        </Button>
      </aside>
      <section aria-label="File" className="flex min-w-0 flex-1 flex-col">
        {shown ? (
          <OpenFile folderId={folder.id} path={shown} pdfPath={pdfPath} />
        ) : (
          <p className="m-auto text-[13px] text-muted-foreground">Choose a file.</p>
        )}
      </section>
    </div>
  );
}
