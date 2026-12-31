import {
  createContext,
  lazy,
  Suspense,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { useNavigate } from "react-router-dom";
import { useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import { invalidateWorkspaceQueries, reportSyncError } from "@/lib/queries";
import { useWorkspace } from "@/lib/tabs";
import { useModules } from "@/lib/modules";
import { useAssistantStatus } from "@/lib/assistantQueries";
import { useAssistantPanel } from "@/lib/assistantPanel";
import { syncIssues } from "@/lib/commands";
import { shouldOpenCreateShortcut } from "./shortcuts";

const PaletteDialog = lazy(() =>
  import("./PaletteDialog").then((m) => ({ default: m.PaletteDialog })),
);
const CreateIssueModal = lazy(() =>
  import("./CreateIssueModal").then((m) => ({ default: m.CreateIssueModal })),
);

/** Pre-link a new issue to an existing one: created as its sub-issue, as its new
 *  parent, or as an issue blocked by it (wired after create). */
export type CreateSeed = {
  relation: "sub" | "parent" | "blocked";
  issue: { id: string; identifier: string; teamId: string | null };
};

type Ctx = { openPalette: () => void; openCreate: (seed?: CreateSeed) => void };
const PaletteCtx = createContext<Ctx | null>(null);

export function useCommandPalette(): Ctx {
  const ctx = useContext(PaletteCtx);
  if (!ctx) throw new Error("useCommandPalette must be used within CommandPaletteProvider");
  return ctx;
}

/** Is the user currently typing in a field? Used to gate single-key shortcuts. */
function isEditableTarget(el: EventTarget | null): boolean {
  const t = el as HTMLElement | null;
  if (!t) return false;
  const tag = t.tagName;
  return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || t.isContentEditable;
}

export function CommandPaletteProvider({ children }: { children: ReactNode }) {
  const [mode, setMode] = useState<null | "palette" | "create">(null);
  const [createSeed, setCreateSeed] = useState<CreateSeed | null>(null);
  const { addTab, closeTab, active } = useWorkspace();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const { hasCapability, isActive } = useModules();
  const { data: assistantStatus } = useAssistantStatus();
  const assistant = isActive("llm") && Boolean(assistantStatus?.enabled);
  const { setOpen: setAssistantOpen, toggle: toggleAssistant } = useAssistantPanel();
  const tracker = hasCapability("tracker");
  // Create and resync are Linear actions (its create modal and sync), not every tracker's.
  const linear = isActive("linear");

  const resync = useCallback(
    (full: boolean) => {
      gooeyToast.info(full ? "Full resync started…" : "Syncing…");
      syncIssues(full)
        .then(() => gooeyToast.success(full ? "Full resync complete" : "Synced"))
        .catch((e) => reportSyncError(e, true))
        .finally(() => invalidateWorkspaceQueries(qc));
    },
    [qc],
  );

  // A single stable keydown listener reads the latest handlers via this ref, so
  // the global shortcuts never re-subscribe on every render.
  const handlers = useRef({
    mode,
    addTab,
    navigate,
    resync,
    closeTab,
    activeId: active.id,
    tracker,
    linear,
    assistant,
    toggleAssistant,
  });
  handlers.current = {
    mode,
    addTab,
    navigate,
    resync,
    closeTab,
    activeId: active.id,
    tracker,
    linear,
    assistant,
    toggleAssistant,
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      // Cmd/Ctrl+K toggles the palette from anywhere.
      if (mod && (e.key === "k" || e.key === "K")) {
        e.preventDefault();
        setMode((m) => (m === "palette" ? null : "palette"));
        return;
      }
      // Cmd/Ctrl+J toggles the assistant drawer only while llm and the assistant are on.
      if (mod && !e.altKey && (e.key === "j" || e.key === "J")) {
        if (!handlers.current.assistant) return;
        e.preventDefault();
        handlers.current.toggleAssistant();
        return;
      }
      // Cmd/Ctrl+T opens a new tab (calendar when a tracker is on, else the dashboard).
      if (mod && !e.altKey && (e.key === "t" || e.key === "T")) {
        e.preventDefault();
        handlers.current.addTab(handlers.current.tracker ? "calendar" : "dashboard");
        return;
      }
      // Cmd/Ctrl+W closes the active tab (NOT the window/app). The macOS native
      // "Close Window" item is removed in lib.rs so this reaches the webview.
      if (mod && !e.altKey && (e.key === "w" || e.key === "W")) {
        e.preventDefault();
        handlers.current.closeTab(handlers.current.activeId);
        return;
      }
      // Cmd/Ctrl+[ navigates back.
      if (mod && e.key === "[") {
        e.preventDefault();
        handlers.current.navigate(-1);
        return;
      }
      // Cmd/Ctrl+R resyncs the workspace; add Shift for a full resync. No tracker, nothing to sync.
      if (mod && (e.key === "r" || e.key === "R")) {
        e.preventDefault();
        if (handlers.current.linear) handlers.current.resync(e.shiftKey);
        return;
      }
      // Bare "c" opens the create modal, unless typing or an overlay is open (or no tracker is on).
      if (handlers.current.linear && shouldOpenCreateShortcut({
        key: e.key,
        editable: isEditableTarget(e.target),
        overlayOpen: !!handlers.current.mode || !!document.querySelector("[data-command-shortcut-blocker], [data-popover-open]"),
        metaKey: e.metaKey,
        ctrlKey: e.ctrlKey,
        altKey: e.altKey,
      })) {
        e.preventDefault();
        setCreateSeed(null);
        setMode("create");
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, []);

  const value = useMemo<Ctx>(
    () => ({
      openPalette: () => setMode("palette"),
      openCreate: (seed?: CreateSeed) => {
        setCreateSeed(seed ?? null);
        setMode("create");
      },
    }),
    [],
  );

  return (
    <PaletteCtx.Provider value={value}>
      {children}
      {mode === "palette" && (
        <Suspense fallback={null}>
          <PaletteDialog
            onClose={() => setMode(null)}
            onCreate={() => value.openCreate()}
            resync={resync}
            onOpenAssistant={assistant ? () => setAssistantOpen(true) : undefined}
          />
        </Suspense>
      )}
      {/* Clear the seed on close so it can't leak into a later plain create. */}
      {mode === "create" && (
        <Suspense fallback={null}>
          <CreateIssueModal seed={createSeed} onClose={() => { setMode(null); setCreateSeed(null); }} />
        </Suspense>
      )}
    </PaletteCtx.Provider>
  );
}
