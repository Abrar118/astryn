import { lazy, Suspense, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { gooeyToast } from "goey-toast";
import { Button } from "@/components/ui/button";
import {
  acceptFileEdits,
  buildLatex,
  errorText,
  fileFingerprint,
  listFileEdits,
  previewFile,
  readFileImage,
  readFilePdf,
  readFileText,
  saveFileText,
  undoFileEdits,
  type TextFile,
} from "@/lib/commands";
import { draftKey, draftsVersion, getDraft, setDraft, subscribeDrafts } from "./drafts";
import { EditsBar } from "./EditsBar";
import { fileView } from "./kinds";
import { Notes, useFileNotes } from "./Notes";
import { setOpenContext } from "./openContext";
import { TextEditor } from "./TextEditor";

const PdfViewer = lazy(() => import("@/features/docs/PdfViewer"));

/** How often the open file is checked for changes made elsewhere. */
const CHECK_MS = 2_000;

export const FILE_KEYS = {
  folders: ["files", "folders"] as const,
  list: (folderId: number) => ["files", "list", folderId] as const,
  text: (folderId: number, path: string) => ["files", "text", folderId, path] as const,
  disk: (folderId: number, path: string) => ["files", "disk", folderId, path] as const,
  edits: (folderId: number, path: string) => ["files", "edits", folderId, path] as const,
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
  const notes = useFileNotes(folderId, path);
  const marks = useMemo(
    () => (notes.data ?? []).filter((n) => n.status === "open"),
    [notes.data],
  );
  const [selected, setSelected] = useState<{ page: number; text: string } | null>(null);
  const failed = disk.error ?? pdf.error;
  if (failed) {
    return (
      <p role="alert" className="p-4 text-[13px] text-destructive">
        {errorText(failed)}
      </p>
    );
  }
  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col">
      <div className="min-h-0 flex-1 overflow-y-auto">
        {pdf.data && (
          <Suspense fallback={<p className="p-4 text-[13px] text-muted-foreground">Loading…</p>}>
            <PdfViewer data={pdf.data} marks={marks} onSelect={(page, text) => setSelected({ page, text })} />
          </Suspense>
        )}
      </div>
      <Notes folderId={folderId} path={path} selection={selected?.text ?? ""} page={selected?.page} />
    </div>
  );
}

/** The Build button's state for one .tex file. */
function useBuild(folderId: number, beforeBuild: () => Promise<void>) {
  const qc = useQueryClient();
  const [building, setBuilding] = useState(false);
  const [errors, setErrors] = useState<string | null>(null);
  const [inTheWay, setInTheWay] = useState<string | null>(null);
  const [built, setBuilt] = useState(false);

  const build = async (path: string, replace: boolean) => {
    setBuilding(true);
    setErrors(null);
    setInTheWay(null);
    try {
      await beforeBuild();
      const outcome = await buildLatex(folderId, path, replace);
      if (outcome.status === "failed") setErrors(outcome.errors);
      else if (outcome.status === "needsConfirm") setInTheWay(outcome.pdf);
      else setBuilt(true);
      await qc.invalidateQueries({ queryKey: ["files"] });
    } catch (err) {
      setErrors(errorText(err));
    } finally {
      setBuilding(false);
    }
  };

  return { building, errors, inTheWay, built, build, dismiss: () => (setErrors(null), setInTheWay(null)) };
}

function TextFileView({ folderId, path, pdfPath }: { folderId: number; path: string; pdfPath: string | null }) {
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
  const edits = useEdits(folderId, path);
  const [selection, setSelection] = useState("");

  const { building, errors, inTheWay, built, build, dismiss } = useBuild(folderId, () => saveRef.current());
  const [showPdf, setShowPdf] = useState<boolean | null>(null);

  // The chat reads the newest save function, so it is kept in a ref.
  const saveRef = useRef<() => Promise<void>>(async () => {});
  useEffect(() => {
    setOpenContext({ folderId, path, selection, save: () => saveRef.current() });
    return () => setOpenContext(null);
  }, [folderId, path, selection]);

  if (file.error) {
    return (
      <p role="alert" className="p-4 text-[13px] text-destructive">
        {errorText(file.error)}
      </p>
    );
  }
  if (!file.data) return <p className="p-4 text-[13px] text-muted-foreground">Loading…</p>;

  const canBuild = path.toLowerCase().endsWith(".tex");
  // Shown on request, and by itself after a build made it.
  const pdfShown = Boolean(pdfPath) && (showPdf ?? built);
  const content = draft?.content ?? file.data.content;
  const base = draft?.base ?? file.data.fingerprint;
  const changed = Boolean(disk.data && !file.isFetching && disk.data !== base);
  const readOnly = Boolean(file.data.readOnly);

  const onChange = (next: string) => {
    if (next === file.data!.content && base === file.data!.fingerprint) setDraft(key, null);
    else setDraft(key, { content: next, base });
  };

  /** Writes unsaved typing. Rejects when the file can't be written. */
  const write = async () => {
    const current = getDraft(key);
    if (!current || readOnly) return;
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
  };
  saveRef.current = write;

  const save = async () => {
    if (!getDraft(key) || readOnly || saving) return;
    setSaving(true);
    try {
      await write();
    } catch (err) {
      gooeyToast.error("Couldn't save the file", { description: errorText(err) });
      void disk.refetch();
    } finally {
      setSaving(false);
    }
  };

  const undo = async (all: boolean) => {
    if (draft) {
      gooeyToast.error("Save or reload your typing first");
      return;
    }
    await edits.undo(all);
  };

  /** Keeps unsaved typing after the file changed, so that saving writes it. */
  const keepMine = () => {
    if (draft && disk.data) setDraft(key, { content: draft.content, base: disk.data });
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
        {canBuild && pdfPath && (
          <Button type="button" variant="ghost" size="xs" aria-pressed={pdfShown} onClick={() => setShowPdf(!pdfShown)}>
            {pdfShown ? "Hide PDF" : "Show PDF"}
          </Button>
        )}
        {canBuild && (
          <Button
            type="button"
            variant="outline"
            size="xs"
            disabled={building || changed}
            onClick={() => {
              setShowPdf(null);
              void build(path, false);
            }}
          >
            {building ? "Building…" : "Build"}
          </Button>
        )}
        <Button type="button" size="xs" disabled={!draft || readOnly || saving || changed} onClick={() => void save()}>
          Save
        </Button>
      </div>
      {inTheWay && (
        <Notice>
          <span className="min-w-0 flex-1">There is already a {inTheWay} that Astryn didn't make.</span>
          <Button type="button" variant="outline" size="xs" onClick={() => void build(path, true)}>
            Replace it
          </Button>
          <Button type="button" variant="ghost" size="xs" onClick={dismiss}>
            Keep it
          </Button>
        </Notice>
      )}
      {errors && (
        <div role="alert" className="flex max-h-40 shrink-0 gap-2 overflow-y-auto bg-muted px-3 py-1.5">
          <pre className="min-w-0 flex-1 whitespace-pre-wrap text-[12px] text-destructive">{errors}</pre>
          <Button type="button" variant="ghost" size="xs" onClick={dismiss}>
            Dismiss
          </Button>
        </div>
      )}
      {changed && (
        <Notice>
          <span className="min-w-0 flex-1">
            This file changed on disk.{draft ? " Reloading drops your unsaved edits." : ""}
          </span>
          {draft && (
            <Button type="button" variant="outline" size="xs" onClick={keepMine}>
              Keep my text
            </Button>
          )}
          <Button type="button" variant="outline" size="xs" onClick={() => void reload()}>
            Reload
          </Button>
        </Notice>
      )}
      {file.data.readOnly && <Notice>{file.data.readOnly}</Notice>}
      {edits.data && (
        <EditsBar
          edits={edits.data}
          onAccept={edits.accept}
          onUndo={undo}
        />
      )}
      <div className="flex min-h-0 flex-1">
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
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
          onSelect={setSelection}
          original={edits.data?.original ?? null}
        />
      )}
      </div>
      {pdfShown && pdfPath && (
        <div className="flex min-h-0 min-w-0 flex-1 border-l border-border">
          <PdfFile key={pdfPath} folderId={folderId} path={pdfPath} />
        </div>
      )}
      </div>
      <Notes folderId={folderId} path={path} selection={selection} />
    </div>
  );
}

/** The assistant's changes to one file, with accept and undo. */
function useEdits(folderId: number, path: string) {
  const qc = useQueryClient();
  const edits = useQuery({
    queryKey: FILE_KEYS.edits(folderId, path),
    queryFn: () => listFileEdits(folderId, path),
    refetchOnMount: "always",
  });
  const close = async (action: () => Promise<unknown>) => {
    try {
      await action();
    } catch (err) {
      gooeyToast.error("Couldn't undo", { description: errorText(err) });
    }
    await qc.invalidateQueries({ queryKey: ["files"] });
  };
  return {
    data: edits.data,
    accept: () => close(() => acceptFileEdits(folderId, path)),
    undo: (all: boolean) => close(() => undoFileEdits(folderId, path, all)),
  };
}

const MIME: Record<string, string> = { svg: "image/svg+xml", jpg: "image/jpeg", jpeg: "image/jpeg", png: "image/png" };

function base64(bytes: ArrayBuffer): string {
  let text = "";
  const view = new Uint8Array(bytes);
  for (let i = 0; i < view.length; i += 0x8000) text += String.fromCharCode(...view.subarray(i, i + 0x8000));
  return btoa(text);
}

/** A picture or a Word file or deck, which are looked at here and edited elsewhere. */
function MadeFile({ folderId, path }: { folderId: number; path: string }) {
  const disk = useDisk(folderId, path);
  const edits = useEdits(folderId, path);
  const image = fileView(path) === "image";
  const version = disk.data ?? "";
  const [previewing, setPreviewing] = useState(false);
  const shown = useQuery({
    queryKey: ["files", "made", folderId, path, version],
    queryFn: async () => (image ? readFileImage(folderId, path) : previewFile(folderId, path)),
    // A preview runs the container, so it waits to be asked for.
    enabled: Boolean(version) && (image || previewing),
    staleTime: Infinity,
    retry: false,
  });
  const failed = disk.error ?? shown.error;
  const ending = path.slice(path.lastIndexOf(".") + 1).toLowerCase();

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 items-center gap-2 px-3 py-1.5">
        <span className="min-w-0 flex-1 truncate text-[12px] text-muted-foreground">{path}</span>
        {!image && !previewing && (
          <Button type="button" size="xs" onClick={() => setPreviewing(true)}>
            Preview
          </Button>
        )}
      </div>
      {edits.data && <EditsBar edits={edits.data} onAccept={edits.accept} onUndo={edits.undo} />}
      {failed ? (
        <p role="alert" className="whitespace-pre-wrap p-4 text-[13px] text-destructive">
          {errorText(failed)}
        </p>
      ) : (
        <div className="min-h-0 flex-1 overflow-auto">
          {!image && !previewing && (
            <p className="p-4 text-[13px] text-muted-foreground">
              Preview shows the pages. Animations only play in PowerPoint.
            </p>
          )}
          {(image || previewing) && !shown.data && (
            <p className="p-4 text-[13px] text-muted-foreground">Loading…</p>
          )}
          {shown.data && image && (
            // As an <img>, so a script inside an SVG never runs.
            <img
              alt={path}
              src={`data:${MIME[ending]};base64,${base64(shown.data)}`}
              className="mx-auto max-w-full bg-white p-4"
            />
          )}
          {shown.data && !image && (
            <Suspense fallback={<p className="p-4 text-[13px] text-muted-foreground">Loading…</p>}>
              <PdfViewer data={shown.data} />
            </Suspense>
          )}
        </div>
      )}
    </div>
  );
}

export function OpenFile({
  folderId,
  path,
  pdfPath = null,
}: {
  folderId: number;
  path: string;
  /** The PDF beside a .tex file, when there is one. */
  pdfPath?: string | null;
}) {
  const view = fileView(path);
  if (view === "office" || view === "image") {
    return <MadeFile key={draftKey(folderId, path)} folderId={folderId} path={path} />;
  }
  return view === "pdf" ? (
    <PdfFile folderId={folderId} path={path} />
  ) : (
    <TextFileView key={draftKey(folderId, path)} folderId={folderId} path={path} pdfPath={pdfPath} />
  );
}
