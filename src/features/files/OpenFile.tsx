import { lazy, Suspense, useState, useSyncExternalStore } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { gooeyToast } from "goey-toast";
import { Button } from "@/components/ui/button";
import { errorText, fileFingerprint, readFilePdf, readFileText, saveFileText, type TextFile } from "@/lib/commands";
import { draftKey, draftsVersion, getDraft, setDraft, subscribeDrafts } from "./drafts";
import { fileView } from "./kinds";
import { TextEditor } from "./TextEditor";

const PdfViewer = lazy(() => import("@/features/docs/PdfViewer"));

/** How often the open file is checked for changes made elsewhere. */
const CHECK_MS = 2_000;

export const FILE_KEYS = {
  folders: ["files", "folders"] as const,
  list: (folderId: number) => ["files", "list", folderId] as const,
  text: (folderId: number, path: string) => ["files", "text", folderId, path] as const,
  disk: (folderId: number, path: string) => ["files", "disk", folderId, path] as const,
  pdf: (folderId: number, path: string, version: string) => ["files", "pdf", folderId, path, version] as const,
};

function Notice({ children }: { children: React.ReactNode }) {
  return (
    <div role="status" className="flex flex-wrap items-center gap-2 bg-muted px-3 py-1.5 text-[12px] text-foreground">
      <span aria-hidden className="size-1.5 shrink-0 rounded-full bg-warning" />
      {children}
    </div>
  );
}

function useDisk(folderId: number, path: string) {
  return useQuery({
    queryKey: FILE_KEYS.disk(folderId, path),
    queryFn: () => fileFingerprint(folderId, path),
    refetchInterval: CHECK_MS,
    retry: false,
  });
}

function PdfFile({ folderId, path }: { folderId: number; path: string }) {
  const disk = useDisk(folderId, path);
  const version = disk.data ?? "";
  // Keyed on the version, so a rebuilt PDF shows by itself.
  const pdf = useQuery({
    queryKey: FILE_KEYS.pdf(folderId, path, version),
    queryFn: () => readFilePdf(folderId, path),
    enabled: Boolean(version),
    staleTime: Infinity,
    gcTime: 0,
    placeholderData: (previous) => previous,
  });
  const failed = disk.error ?? pdf.error;
  if (failed) {
    return (
      <p role="alert" className="p-4 text-[13px] text-destructive">
        {errorText(failed)}
      </p>
    );
  }
  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      {pdf.data && (
        <Suspense fallback={<p className="p-4 text-[13px] text-muted-foreground">Loading…</p>}>
          <PdfViewer data={pdf.data} />
        </Suspense>
      )}
    </div>
  );
}

function TextFileView({
  folderId,
  path,
  onSelect,
}: {
  folderId: number;
  path: string;
  onSelect?: (text: string) => void;
}) {
  const qc = useQueryClient();
  const view = fileView(path)!;
  const key = draftKey(folderId, path);
  useSyncExternalStore(subscribeDrafts, draftsVersion);
  const draft = getDraft(key);
  const [preview, setPreview] = useState(false);
  const [saving, setSaving] = useState(false);
  const file = useQuery({
    queryKey: FILE_KEYS.text(folderId, path),
    queryFn: () => readFileText(folderId, path),
    refetchOnMount: "always",
    refetchOnWindowFocus: false,
    retry: false,
  });
  const disk = useDisk(folderId, path);

  if (file.error) {
    return (
      <p role="alert" className="p-4 text-[13px] text-destructive">
        {errorText(file.error)}
      </p>
    );
  }
  if (!file.data) return <p className="p-4 text-[13px] text-muted-foreground">Loading…</p>;

  const content = draft?.content ?? file.data.content;
  const base = draft?.base ?? file.data.fingerprint;
  const changed = Boolean(disk.data && !file.isFetching && disk.data !== base);
  const readOnly = Boolean(file.data.readOnly);

  const onChange = (next: string) => {
    if (next === file.data!.content && base === file.data!.fingerprint) setDraft(key, null);
    else setDraft(key, { content: next, base });
  };

  const save = async () => {
    const current = getDraft(key);
    if (!current || readOnly || saving) return;
    setSaving(true);
    try {
      const fingerprint = await saveFileText(folderId, path, current.content, current.base);
      qc.setQueryData<TextFile>(FILE_KEYS.text(folderId, path), {
        content: current.content,
        fingerprint,
        readOnly: null,
      });
      qc.setQueryData(FILE_KEYS.disk(folderId, path), fingerprint);
      // Anything typed while saving stays unsaved, on top of what was written.
      const now = getDraft(key);
      setDraft(key, now && now.content !== current.content ? { content: now.content, base: fingerprint } : null);
    } catch (err) {
      gooeyToast.error("Couldn't save the file", { description: errorText(err) });
      void disk.refetch();
    } finally {
      setSaving(false);
    }
  };

  const reload = async () => {
    const next = await file.refetch();
    if (next.data) {
      setDraft(key, null);
      qc.setQueryData(FILE_KEYS.disk(folderId, path), next.data.fingerprint);
    }
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 items-center gap-2 px-3 py-1.5">
        <span className="min-w-0 flex-1 truncate text-[12px] text-muted-foreground">{path}</span>
        {view === "markdown" && (
          <Button type="button" variant="ghost" size="xs" aria-pressed={preview} onClick={() => setPreview(!preview)}>
            {preview ? "Edit" : "Preview"}
          </Button>
        )}
        <Button type="button" size="xs" disabled={!draft || readOnly || saving || changed} onClick={() => void save()}>
          Save
        </Button>
      </div>
      {changed && (
        <Notice>
          <span className="min-w-0 flex-1">
            This file changed on disk.{draft ? " Reloading drops your unsaved edits." : ""}
          </span>
          <Button type="button" variant="outline" size="xs" onClick={() => void reload()}>
            Reload
          </Button>
        </Notice>
      )}
      {file.data.readOnly && <Notice>{file.data.readOnly}</Notice>}
      {preview ? (
        <div className="astryn-prose min-h-0 flex-1 overflow-y-auto px-5 py-3">
          <ReactMarkdown remarkPlugins={[remarkGfm]} skipHtml components={{ img: ({ alt }) => <span>{alt ?? ""}</span> }}>
            {content}
          </ReactMarkdown>
        </div>
      ) : (
        <TextEditor
          key={key}
          value={content}
          view={view}
          label={`Text of ${path}`}
          readOnly={readOnly}
          onChange={onChange}
          onSave={() => void save()}
          onSelect={onSelect}
        />
      )}
    </div>
  );
}

export function OpenFile({
  folderId,
  path,
  onSelect,
}: {
  folderId: number;
  path: string;
  onSelect?: (text: string) => void;
}) {
  return fileView(path) === "pdf" ? (
    <PdfFile folderId={folderId} path={path} />
  ) : (
    <TextFileView key={draftKey(folderId, path)} folderId={folderId} path={path} onSelect={onSelect} />
  );
}
