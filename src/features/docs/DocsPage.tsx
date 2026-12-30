import { SetupState } from "@/components/SetupState";
import {
  lazy,
  Suspense,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
import {
  Check,
  ChevronDown,
  PanelLeftClose,
  PanelLeftOpen,
  RefreshCw,
  Search,
  Settings2,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { IndicatorLamp, type Lamp } from "@/components/IndicatorLamp";
import { Popover } from "@/components/Popover";
import { useWorkspace } from "@/lib/tabs";
import {
  useDocContent,
  useDocPdf,
  useDocsSources,
  useDocsStatus,
  useDocsRescan,
  useDocsSearch,
  useDocsSync,
  useDocsTree,
} from "@/lib/queries";
import { requestSettingsSection, type SettingsSection } from "@/features/settings/settingsSection";
import type { DocsSource } from "@/lib/commands";
import { buildDocTree, defaultDocPath } from "./docTree";
import { resolveActiveSource, saveActiveSourceId, useStoredSourceId } from "./activeSource";
import { docFormat, sourceDetail, sourceProvider, unavailableReason } from "./docSource";
import { SourceKindIcon } from "./SourceKindIcon";
import { OpenInGoogleDocs } from "./OpenInGoogleDocs";
import { DocsTree } from "./DocsTree";
import { DocViewer, PlainTextViewer } from "./DocViewer";
import { clearDocFocus, requestDocFocus, usePendingDocFocus } from "./docFocus";
import { DocSearchResults } from "./DocSearchResults";
import { DocsProgressBar } from "./DocsProgressBar";
import { useDocsProgress } from "./useDocsProgress";
import { useDebouncedValue } from "./useDebouncedValue";

// pdf.js is large; load it only when a PDF is opened.
const PdfViewer = lazy(() => import("./PdfViewer"));

const SIDEBAR_MIN = 180;
const SIDEBAR_MAX = 560;
const SIDEBAR_DEFAULT = 288; // matches the old w-72
const SIDEBAR_STEP = 16;
const ZOOM_MIN = 0.5;
const ZOOM_MAX = 2;
const ZOOM_STEP = 0.1;

/** Centered empty state for the "no sources" case. */
function DocsEmptyState({
  message,
  action,
  onAction,
}: {
  message: string;
  action: string;
  onAction: () => void;
}) {
  return <SetupState title="Docs" message={message} action={action} onAction={onAction} />;
}

/** A reader-pane state (loading, nothing selected, unreadable): a lamp and one line, top-left like the text it replaces. */
function ReaderMessage({ tone, text }: { tone: Lamp; text: string }) {
  return (
    <p role="status" className="docs-reader flex items-center gap-2.5 text-[13px] text-muted-foreground">
      <IndicatorLamp tone={tone} />
      {text}
    </p>
  );
}

/** Header title that doubles as the source picker. */
function SourcePicker({
  sources,
  active,
  showDriveAccount,
  onSelect,
  onManage,
}: {
  sources: DocsSource[];
  active: DocsSource;
  showDriveAccount: boolean;
  onSelect: (id: string) => void;
  onManage: () => void;
}) {
  return (
    <Popover
      align="start"
      buttonTitle="Switch documentation source"
      buttonClassName="dash-control flex cursor-pointer items-center gap-1.5 rounded-md px-1.5 py-1 text-[15px] font-semibold tracking-tight text-foreground transition-colors hover:bg-accent"
      panelClassName="max-h-[22rem] w-72 overflow-y-auto rounded-lg border border-border bg-popover p-1 shadow-[0_4px_16px_var(--overlay-shadow)]"
      button={
        <>
          <span className="max-w-56 truncate">{active.name}</span>
          <ChevronDown className="size-3.5 shrink-0 text-muted-foreground" />
        </>
      }
    >
      {(close) => (
        <>
          {sources.map((s) => (
            <button
              key={s.id}
              type="button"
              disabled={!s.available}
              onClick={() => {
                onSelect(s.id);
                close();
              }}
              className="flex w-full cursor-pointer items-start gap-2 rounded-md px-2.5 py-1.5 text-left transition-colors hover:bg-accent disabled:cursor-not-allowed disabled:opacity-60 disabled:hover:bg-transparent"
            >
              <span className="flex size-4 shrink-0 items-center justify-center pt-0.5 text-primary">
                {s.id === active.id && <Check className="size-3.5" />}
              </span>
              <span className="flex min-w-0 flex-1 flex-col">
                <span className="flex items-center gap-1.5 text-[13px] text-foreground">
                  <SourceKindIcon kind={s.kind} className="size-3 shrink-0 text-muted-foreground" />
                  <span className="truncate">{s.name}</span>
                </span>
                <span className="truncate text-[12px] text-muted-foreground" title={sourceDetail(s, showDriveAccount)}>
                  {s.available ? sourceDetail(s, showDriveAccount) : unavailableReason(s.kind)}
                </span>
              </span>
            </button>
          ))}
          <div className="my-1 h-px bg-border" />
          <button
            type="button"
            onClick={() => {
              onManage();
              close();
            }}
            className="flex w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 py-1.5 text-left text-[13px] text-foreground transition-colors hover:bg-accent"
          >
            <span className="flex size-4 shrink-0 items-center justify-center text-muted-foreground">
              <Settings2 className="size-3.5" />
            </span>
            Manage sources…
          </button>
        </>
      )}
    </Popover>
  );
}

export function DocsPage({
  docPath,
  docSourceId,
}: { docPath?: string; docSourceId?: string } = {}) {
  const { setActiveView } = useWorkspace();
  const { data: status } = useDocsStatus();
  const tokenPresent = status?.tokenPresent ?? false;
  const { data: sources } = useDocsSources();
  const showDriveAccount =
    (status?.googleDriveAccountCount ?? 0) > 1
    || new Set((sources ?? []).filter((s) => s.kind === "gdrive" && s.accountId).map((s) => s.accountId)).size > 1;

  const openSettingsAt = (section: SettingsSection) => {
    requestSettingsSection(section);
    setActiveView("settings");
  };
  const openSourceSettings = () => openSettingsAt("documentation");

  // Which source this tab shows. A tab opened on a specific doc is pinned to that
  // doc's source; otherwise it follows the persisted default. Resolving lazily
  // (rather than via an effect) means it settles correctly as `sources` loads and
  // falls back on its own when the chosen source is deleted in Settings.
  const storedSourceId = useStoredSourceId();
  const [pinnedSourceId, setPinnedSourceId] = useState<string | null>(docSourceId ?? null);
  const active = resolveActiveSource(sources ?? [], pinnedSourceId ?? storedSourceId);
  const activeId = active?.id ?? null;
  const available = !!active?.available;
  const isLocal = active?.kind === "local";
  // A repository syncs with the GitHub token, a ClickUp Doc with the ClickUp
  // token; a local folder needs neither.
  const provider = active ? sourceProvider(active.kind) : null;
  const providerToken =
    active?.kind === "clickup"
      ? (status?.clickupTokenPresent ?? false)
      : active?.kind === "gdrive"
        ? (status?.googleSignedIn ?? false)
        : tokenPresent;
  const needsToken = !!provider && !!status && !providerToken;
  const canSync = available && (isLocal || providerToken);

  const [selected, setSelected] = useState<string | null>(docPath ?? null);
  // An unavailable source (provider off) is never queried — its commands refuse.
  const {
    data: flat,
    isError: treeError,
    isFetching: treeFetching,
  } = useDocsTree(available ? activeId : null);
  // A repository syncs once when first viewed; a local folder never auto-syncs —
  // its tree query is the one scan, and the button rescans on request.
  const sync = useDocsSync(activeId, canSync && !isLocal);
  const rescan = useDocsRescan();
  const refreshing = isLocal ? treeFetching : sync.isFetching;
  const refresh = () => {
    if (isLocal && activeId) void rescan(activeId);
    else void sync.refetch();
  };
  // ClickUp pages keep their author's order; files and repos sort by name.
  const keepOrder = active?.kind === "clickup";
  const tree = useMemo(() => buildDocTree(flat ?? [], { keepOrder }), [flat, keepOrder]);

  // A selected path belongs to one repo, so drop it whenever the active source
  // actually changes — whether the user picked another one or the current one was
  // deleted in Settings and `resolveActiveSource` fell back. Without this the page
  // would sit on "This document isn't cached" instead of the new README. The
  // null guards keep the initial `docPath` seed intact while sources are loading.
  const shownSource = useRef<string | null>(docSourceId ?? null);
  useEffect(() => {
    if (!activeId) return;
    if (shownSource.current && shownSource.current !== activeId) setSelected(null);
    shownSource.current = activeId;
  }, [activeId]);

  // Auto-select the root README (or first file) once the tree is available.
  useEffect(() => {
    if (!selected && flat && flat.length > 0) {
      const def = defaultDocPath(flat);
      if (def) setSelected(def);
    }
  }, [flat, selected]);

  const selectSource = (id: string) => {
    if (id === activeId) return;
    setPinnedSourceId(id);
    saveActiveSourceId(id); // becomes the default for newly opened Docs tabs
  };

  // Keyword search within the active source; results replace the tree while typing.
  const [search, setSearch] = useState("");
  const searching = search.trim().length > 0;
  const indexing = useDocsProgress();
  const results = useDocsSearch(useDebouncedValue(activeId && available ? search : "", 200), activeId ?? undefined);

  // A search hit asked for this doc at a given line (from here or the palette).
  const pendingFocus = usePendingDocFocus();
  const focusLine =
    pendingFocus && pendingFocus.sourceId === activeId && pendingFocus.path === selected
      ? pendingFocus.line
      : null;

  const selectedName = selected ? (flat?.find((n) => n.path === selected)?.name ?? selected.split("/").pop() ?? "") : "";
  const format = active ? docFormat(active.kind, selectedName) : "markdown";
  const docQuery = useDocContent(activeId, selected, available && format !== "pdf");
  const pdfQuery = useDocPdf(activeId, selected, available && format === "pdf");

  // Resizable left panel: drag the divider (or arrow-key it when focused).
  const rowRef = useRef<HTMLDivElement>(null);
  const resizeCleanup = useRef<(() => void) | null>(null);
  const [sidebarWidth, setSidebarWidth] = useState(SIDEBAR_DEFAULT);
  const [collapsed, setCollapsed] = useState(false);
  // Zoom of the document pane only (CSS zoom), not the rest of the app.
  const [zoom, setZoom] = useState(1);
  const stepZoom = (delta: number) =>
    setZoom((z) => Math.round(Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, z + delta)) * 100) / 100);
  const clampWidth = (px: number) => Math.min(SIDEBAR_MAX, Math.max(SIDEBAR_MIN, px));

  // Tear down an in-flight drag if the page unmounts mid-resize.
  useEffect(() => () => resizeCleanup.current?.(), []);

  const startResize = (e: ReactPointerEvent) => {
    e.preventDefault();
    const move = (ev: globalThis.PointerEvent) => {
      const rect = rowRef.current?.getBoundingClientRect();
      if (!rect) return;
      setSidebarWidth(clampWidth(ev.clientX - rect.left));
    };
    const stop = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", stop);
      window.removeEventListener("pointercancel", stop);
      resizeCleanup.current = null;
    };
    resizeCleanup.current = stop;
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", stop);
    window.addEventListener("pointercancel", stop);
  };

  const onDividerKey = (e: ReactKeyboardEvent) => {
    if (e.key === "ArrowLeft") {
      e.preventDefault();
      setSidebarWidth((w) => clampWidth(w - SIDEBAR_STEP));
    } else if (e.key === "ArrowRight") {
      e.preventDefault();
      setSidebarWidth((w) => clampWidth(w + SIDEBAR_STEP));
    }
  };

  if (sources && sources.length === 0) {
    return (
      <DocsEmptyState
        message="Add a GitHub repository or a folder on this computer in Settings to start browsing."
        action="Add a source"
        onAction={openSourceSettings}
      />
    );
  }

  // When the active source can't show a tree, explain why in place of the reader.
  const notice: { tone: Lamp; message: string; action: string; onAction: () => void } | null = !active
    ? null
    : !available
      ? {
          tone: "warning",
          message: `${unavailableReason(active.kind)}, so this source can't be read. Turn it back on in Settings → Modules.`,
          action: "Open Modules",
          onAction: () => openSettingsAt("modules"),
        }
      : needsToken && provider && (flat?.length ?? 0) === 0
        ? {
            tone: "off",
            message: `Connect your ${provider.name} account to sync this ${active.kind === "clickup" ? "Doc" : active.kind === "gdrive" ? "folder" : "repository"}.`,
            action: `Connect ${provider.name}`,
            onAction: () => openSettingsAt(provider.section),
          }
        : isLocal && treeError
          ? {
              tone: "danger",
              message: "This folder can't be read. It may have been moved, renamed or deleted.",
              action: "Manage sources",
              onAction: openSourceSettings,
            }
          : null;

  const loading = <ReaderMessage tone="off" text="Reading document…" />;
  const unreadable = (message: string) => <ReaderMessage tone="warning" text={message} />;

  let reader;
  if (!selected) {
    reader = <ReaderMessage tone="off" text="Select a document to read." />;
  } else if (format === "pdf") {
    reader = pdfQuery.isError
      ? unreadable("This PDF couldn't be read.")
      : !pdfQuery.data
        ? loading
        : (
          <Suspense fallback={loading}>
            <PdfViewer data={pdfQuery.data} />
          </Suspense>
        );
  } else if (docQuery.isPending || docQuery.data === undefined) {
    reader = loading;
  } else if (docQuery.data === null) {
    reader = unreadable(isLocal ? "This file couldn't be read." : "This document isn't cached.");
  } else if (format === "text") {
    reader = (
      <PlainTextViewer text={docQuery.data} focusLine={focusLine} onFocused={clearDocFocus} />
    );
  } else {
    reader = <DocViewer markdown={docQuery.data} focusLine={focusLine} onFocused={clearDocFocus} />;
  }

  return (
    <main className="flex h-full min-h-0 flex-col">
      <header className="flex shrink-0 items-center justify-between gap-3 border-b border-border bg-background px-3 py-2">
        <div className="flex min-w-0 items-center gap-1.5">
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label={collapsed ? "Show sidebar" : "Hide sidebar"}
            aria-pressed={!collapsed}
            onClick={() => setCollapsed((c) => !c)}
          >
            {collapsed ? <PanelLeftOpen className="size-4" /> : <PanelLeftClose className="size-4" />}
          </Button>
          {active && sources ? (
            <SourcePicker
              sources={sources}
              active={active}
              showDriveAccount={showDriveAccount}
              onSelect={selectSource}
              onManage={openSourceSettings}
            />
          ) : (
            <h1 className="px-1.5 text-[15px] font-semibold tracking-tight text-foreground">Docs</h1>
          )}
          {sync.isError && !isLocal && (
            <span className="flex shrink-0 items-center gap-1.5 pl-1.5 text-[12px] text-foreground">
              <IndicatorLamp tone="warning" />
              Sync failed — showing cached.
            </span>
          )}
          {needsToken && provider && !notice && (
            <span className="flex shrink-0 items-center gap-1.5 pl-1.5 text-[12px] text-foreground">
              <IndicatorLamp tone="warning" />
              {provider.name} not connected — showing cached.
            </span>
          )}
        </div>
        <div className="flex shrink-0 items-center gap-0.5">
        {active?.kind === "gdrive" && activeId && selected && <OpenInGoogleDocs sourceId={activeId} path={selected} />}
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label="Zoom out document"
          title="Zoom out document"
          disabled={zoom <= ZOOM_MIN}
          onClick={() => stepZoom(-ZOOM_STEP)}
        >
          <ZoomOut className="size-4" />
        </Button>
        <button
          type="button"
          aria-label="Reset document zoom"
          title="Reset document zoom"
          onClick={() => setZoom(1)}
          className="h-7 min-w-10 cursor-pointer rounded-md px-1 text-[12px] tabular-nums text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
        >
          {Math.round(zoom * 100)}%
        </button>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label="Zoom in document"
          title="Zoom in document"
          disabled={zoom >= ZOOM_MAX}
          onClick={() => stepZoom(ZOOM_STEP)}
        >
          <ZoomIn className="size-4" />
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={isLocal ? "Rescan folder" : "Refresh"}
          title={isLocal ? "Rescan folder" : "Refresh"}
          disabled={refreshing || !canSync}
          onClick={refresh}
        >
          <RefreshCw className={`size-4 ${refreshing ? "animate-spin" : ""}`} />
        </Button>
        </div>
      </header>

      {notice ? (
        <div className="min-h-0 flex-1 overflow-y-auto">
          <div className="mx-auto w-full max-w-[760px] px-6 pt-8">
            <section className="dash-panel flex flex-wrap items-center gap-x-4 gap-y-3 px-4 py-4">
              <IndicatorLamp tone={notice.tone} />
              <p className="min-w-0 flex-1 text-[13px] text-foreground">{notice.message}</p>
              <Button onClick={notice.onAction}>{notice.action}</Button>
            </section>
          </div>
        </div>
      ) : (
      <div ref={rowRef} className="flex min-h-0 flex-1">
        {!collapsed && (
          <>
            <aside
              style={{ width: sidebarWidth }}
              className="flex shrink-0 flex-col overflow-hidden bg-background"
            >
              <div className="flex shrink-0 items-baseline justify-between px-4 pb-2 pt-3.5">
                <span className="text-[12px] font-medium lowercase text-muted-foreground">Contents</span>
                {(active?.fileCount ?? 0) > 0 && (
                  <span className="text-[12px] tabular-nums text-muted-foreground">
                    {active?.fileCount} file{active?.fileCount === 1 ? "" : "s"}
                  </span>
                )}
              </div>
              {activeId && (
                <div className="flex shrink-0 items-center gap-2 px-4 pb-2">
                  <Search aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
                  <input
                    value={search}
                    onChange={(e) => setSearch(e.target.value)}
                    onKeyDown={(e) => e.key === "Escape" && setSearch("")}
                    aria-label="Search docs"
                    placeholder="Search docs…"
                    className="w-full bg-transparent text-[13px] text-foreground placeholder:text-muted-foreground focus:outline-none"
                  />
                  {search && (
                    <button
                      type="button"
                      aria-label="Clear search"
                      title="Clear search"
                      onClick={() => setSearch("")}
                      className="flex size-5 shrink-0 cursor-pointer items-center justify-center rounded text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                    >
                      <X className="size-3.5" />
                    </button>
                  )}
                </div>
              )}
              {indexing && (
                <div className="shrink-0 px-4 pb-2">
                  <DocsProgressBar progress={indexing} />
                </div>
              )}
              <div className="drawer-scrollbar min-h-0 flex-1 overflow-y-auto pb-4">
                {searching && activeId ? (
                  <DocSearchResults
                    hits={results.data}
                    pending={results.isFetching}
                    selectedPath={selected}
                    onSelect={(h) => {
                      requestDocFocus({ sourceId: h.sourceId, path: h.path, line: h.startLine });
                      setSelected(h.path);
                    }}
                  />
                ) : tree.length === 0 || !activeId ? (
                  <p className="flex items-start gap-2.5 px-4 py-3 text-[13px] text-muted-foreground">
                    <IndicatorLamp tone="off" className="mt-1.5" />
                    {refreshing
                      ? "Loading docs…"
                      : isLocal
                        ? "No Markdown, text or PDF files in this folder."
                        : "No docs cached yet."}
                  </p>
                ) : (
                  // Keyed by source so folder-expansion state doesn't carry across a switch.
                  <DocsTree
                    key={activeId}
                    sourceId={activeId}
                    tree={tree}
                    selectedPath={selected}
                    onSelect={setSelected}
                  />
                )}
              </div>
            </aside>
            <div
              role="separator"
              aria-orientation="vertical"
              aria-label="Resize sidebar"
              aria-valuenow={Math.round(sidebarWidth)}
              aria-valuemin={SIDEBAR_MIN}
              aria-valuemax={SIDEBAR_MAX}
              tabIndex={0}
              onPointerDown={startResize}
              onKeyDown={onDividerKey}
              className="group relative -mx-0.5 w-1 shrink-0 cursor-col-resize outline-none"
            >
              <span className="absolute inset-y-0 left-1/2 w-px -translate-x-1/2 bg-border transition-colors group-hover:bg-muted-foreground group-focus-visible:w-0.5 group-focus-visible:bg-ring" />
            </div>
          </>
        )}
        <div className="drawer-scrollbar min-w-0 flex-1 overflow-y-auto bg-card">
          <div style={zoom === 1 ? undefined : { zoom }}>{reader}</div>
        </div>
      </div>
      )}
    </main>
  );
}
