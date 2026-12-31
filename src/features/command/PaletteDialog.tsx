import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import { openUrl } from "@tauri-apps/plugin-opener";
import { gooeyToast } from "goey-toast";
import {
  ArrowLeft,
  ArrowLeftRight,
  Copy,
  ExternalLink,
  FileText,
  Link2,
  MessageSquare,
  Plus,
  RefreshCw,
  RotateCcw,
  Search,
  SquareSplitHorizontal,
} from "lucide-react";
import { useDocsSearch } from "@/lib/queries";
import { useDebouncedValue } from "@/features/docs/useDebouncedValue";
import { requestDocFocus } from "@/features/docs/docFocus";
import { useTasks } from "@/lib/taskQueries";
import { useWorkspace, type ViewKind } from "@/lib/tabs";
import { VIEW_META, visibleViews, useModules } from "@/lib/modules";
import type { DocHit, IssueListItem } from "@/lib/commands";
import { IndicatorLamp } from "@/components/IndicatorLamp";
import { StatusIcon } from "@/features/drawer/issueGlyphs";

// Platform-aware shortcut hints shown in the palette (must match the global bindings in CommandPalette.tsx).
const IS_MAC = typeof navigator !== "undefined" && /Mac|iP(hone|ad)/.test(navigator.platform || navigator.userAgent || "");
const HINT = {
  newTab: IS_MAC ? "⌘T" : "Ctrl+T",
  back: IS_MAC ? "⌘[" : "Ctrl+[",
  sync: IS_MAC ? "⌘R" : "Ctrl+R",
  fullSync: IS_MAC ? "⇧⌘R" : "Ctrl+Shift+R",
  assistant: IS_MAC ? "⌘J" : "Ctrl+J",
};

async function copyText(text: string, label: string) {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    const ta = document.createElement("textarea");
    ta.value = text;
    document.body.appendChild(ta);
    ta.select();
    try {
      document.execCommand("copy");
    } finally {
      ta.remove();
    }
  }
  gooeyToast.success(`${label} copied`);
}

type Command = {
  key: string;
  section: string;
  icon: ReactNode;
  label: string;
  hint?: string;
  onSelect: () => void;
};

export function PaletteDialog({
  onClose,
  onCreate,
  resync,
  onOpenAssistant,
}: {
  onClose: () => void;
  onCreate: () => void;
  resync: (full: boolean) => void;
  onOpenAssistant?: () => void;
}) {
  const { data: issues } = useTasks({});
  const navigate = useNavigate();
  const [, setParams] = useSearchParams();
  const { panes, active, openIssueInRightSplit, setActiveView, addTab, openDocTab, splitTabRight, swapPanes } = useWorkspace();
  const isSplit = (panes?.length ?? 1) === 2;
  const { isActive, hasCapability, disabledScreens } = useModules();
  const tracker = hasCapability("tracker");
  const linear = isActive("linear");
  const views = visibleViews(isActive, disabledScreens);
  const modulesKey = `${views.join()}|${tracker}|${linear}|${isSplit}|${Boolean(onOpenAssistant)}|${active?.id ?? ""}`;
  const [target, setTarget] = useState<"drawer" | "rightSplit">("drawer");
  const [q, setQ] = useState("");
  const [sel, setSel] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => inputRef.current?.focus(), []);

  const openIssue = (id: string) => {
    if (target === "rightSplit") openIssueInRightSplit(id);
    else setParams({ issue: id });
    onClose();
  };

  const goTo = (view: ViewKind) => {
    setActiveView(view);
    onClose();
  };

  const goCommands: Command[] = views.map((view) => {
    const { label, icon: Icon } = VIEW_META[view];
    return { key: `go-${view}`, section: "Go to", icon: <Icon className="size-4" />, label: `Go to ${label}`, onSelect: () => goTo(view) };
  });

  const commands: Command[] = useMemo(
    () => [
      ...(linear ? [{ key: "create", section: "Create", icon: <Plus className="size-4" />, label: "Create new issue", hint: "C", onSelect: onCreate }] : []),
      ...(onOpenAssistant
        ? [{
            key: "open-assistant",
            section: "Assistant",
            icon: <MessageSquare className="size-4" />,
            label: "Open assistant",
            hint: HINT.assistant,
            onSelect: () => {
              onClose();
              onOpenAssistant();
            },
          }]
        : []),
      ...goCommands,
      { key: "new-tab", section: "Navigation", icon: <Plus className="size-4" />, label: "Open new tab", hint: HINT.newTab, onSelect: () => { addTab(tracker ? "calendar" : "dashboard"); onClose(); } },
      ...(!isSplit
        ? [{ key: "split-pane-right", section: "Navigation", icon: <SquareSplitHorizontal className="size-4" />, label: "Split pane right", onSelect: () => { splitTabRight(active.id); onClose(); } }]
        : []),
      ...(isSplit
        ? [{ key: "swap-panes", section: "Navigation", icon: <ArrowLeftRight className="size-4" />, label: "Swap panes", onSelect: () => { swapPanes(); onClose(); } }]
        : []),
      { key: "back", section: "Navigation", icon: <ArrowLeft className="size-4" />, label: "Go back", hint: HINT.back, onSelect: () => { navigate(-1); onClose(); } },
      ...(tracker
        ? [{ key: "split-right", section: "Navigation", icon: <SquareSplitHorizontal className="size-4" />, label: "Open issue in right split", onSelect: () => { setTarget("rightSplit"); setQ(""); } }]
        : []),
      ...(linear
        ? [
            { key: "sync", section: "Workspace", icon: <RefreshCw className="size-4" />, label: "Resync workspace", hint: HINT.sync, onSelect: () => { onClose(); resync(false); } },
            { key: "full-sync", section: "Workspace", icon: <RotateCcw className="size-4" />, label: "Full resync", hint: HINT.fullSync, onSelect: () => { onClose(); resync(true); } },
          ]
        : []),
    ],
    // handlers are stable enough for this overlay's lifetime
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [modulesKey],
  );

  const term = q.trim().toLowerCase();
  const filteredCommands = target === "rightSplit"
    ? []
    : term
      ? commands.filter((c) => c.label.toLowerCase().includes(term))
      : commands;

  // Issue search: rank identifier-prefix matches first, then any substring.
  const matchedIssues = useMemo(() => {
    const all = issues ?? [];
    if (!term) return all.slice(0, 6);
    const scored = all
      .map((i) => {
        const id = i.identifier.toLowerCase();
        const title = i.title.toLowerCase();
        let score = -1;
        if (id.startsWith(term)) score = 0;
        else if (id.includes(term)) score = 1;
        else if (title.includes(term)) score = 2;
        return { i, score };
      })
      .filter((x) => x.score >= 0)
      .sort((a, b) => a.score - b.score);
    return scored.slice(0, 8).map((x) => x.i);
  }, [issues, term]);

  // Docs: files whose text matches, from the search index (not while picking an issue).
  const docTerm = useDebouncedValue(target === "rightSplit" ? "" : term, 200);
  const docQuery = useDocsSearch(docTerm);
  const matchedDocs = useMemo(
    () => (docTerm && docQuery.data ? docQuery.data.slice(0, 5) : []),
    [docTerm, docQuery.data],
  );

  // Flatten command + issue + doc selections so arrow keys traverse the whole list.
  const items = useMemo(
    () => [
      ...filteredCommands.map((c) => ({ kind: "cmd" as const, cmd: c })),
      ...matchedIssues.map((i) => ({ kind: "issue" as const, issue: i })),
      ...matchedDocs.map((d) => ({ kind: "doc" as const, doc: d })),
    ],
    [filteredCommands, matchedIssues, matchedDocs],
  );

  useEffect(() => setSel(0), [term]);
  useEffect(() => {
    if (sel >= items.length) setSel(Math.max(0, items.length - 1));
  }, [items.length, sel]);

  const activate = (idx: number) => {
    const it = items[idx];
    if (!it) return;
    if (it.kind === "cmd") it.cmd.onSelect();
    else if (it.kind === "doc") {
      requestDocFocus({ sourceId: it.doc.sourceId, path: it.doc.path, line: it.doc.startLine });
      openDocTab(it.doc.sourceId, it.doc.path);
      onClose();
    } else openIssue(it.issue.id);
  };

  const onKey = (e: React.KeyboardEvent) => {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setSel((s) => Math.min(items.length - 1, s + 1));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setSel((s) => Math.max(0, s - 1));
    } else if (e.key === "Enter") {
      e.preventDefault();
      activate(sel);
    } else if (e.key === "Escape") {
      e.preventDefault();
      if (target === "rightSplit") {
        setTarget("drawer");
        setQ("");
      } else {
        onClose();
      }
    }
  };

  // Keep the selected row in view as the user arrows through.
  useEffect(() => {
    const el = listRef.current?.querySelector<HTMLElement>(`[data-idx="${sel}"]`);
    el?.scrollIntoView({ block: "nearest" });
  }, [sel]);

  // Section dividers: render a heading when the section changes.
  let lastSection = "";

  return (
    <div className="fixed inset-0 z-50 flex items-start justify-center bg-black/50 pt-[12vh]" onMouseDown={onClose}>
      <div
        role="dialog"
        aria-modal="true"
        aria-label="Command palette"
        className="issues-overlay flex w-[min(640px,92vw)] flex-col overflow-hidden rounded-lg border border-border bg-popover"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="flex items-center gap-3 border-b border-border px-4 py-3">
          {target === "rightSplit" ? (
            <button
              type="button"
              aria-label="Back"
              onClick={() => {
                setTarget("drawer");
                setQ("");
              }}
              className="dash-control -m-1 flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
            >
              <ArrowLeft className="size-4" />
            </button>
          ) : (
            <Search className="size-4 shrink-0 text-muted-foreground" />
          )}
          <input
            ref={inputRef}
            value={q}
            onChange={(e) => setQ(e.target.value)}
            onKeyDown={onKey}
            aria-label={target === "rightSplit" ? "Pick an issue to open in the right split" : "Command or issue"}
            placeholder={target === "rightSplit" ? "Open in right split — pick an issue…" : "Type a command or search…"}
            className="w-full bg-transparent text-[15px] text-foreground placeholder:text-muted-foreground focus:outline-none"
          />
        </div>

        <div ref={listRef} className="drawer-scrollbar max-h-[52vh] overflow-y-auto p-1.5">
          {items.length === 0 && (
            <div className="flex items-center gap-3 px-2.5 py-4 text-[13px] text-muted-foreground">
              <IndicatorLamp tone="off" />
              No results
            </div>
          )}
          {items.map((it, idx) => {
            const section = it.kind === "cmd" ? it.cmd.section : it.kind === "doc" ? "Docs" : "Issues";
            const heading = section !== lastSection ? section : null;
            lastSection = section;
            const selected = idx === sel;
            return (
              <div key={it.kind === "cmd" ? `c-${it.cmd.key}` : it.kind === "doc" ? `d-${it.doc.sourceId}:${it.doc.path}` : `i-${it.issue.id}`}>
                {heading && (
                  <div className="px-2.5 pb-1 pt-2.5 text-[12px] font-medium lowercase text-muted-foreground">
                    {heading}
                  </div>
                )}
                {it.kind === "cmd" ? (
                  <button
                    type="button"
                    data-idx={idx}
                    onMouseMove={() => setSel(idx)}
                    onClick={() => activate(idx)}
                    className={`flex w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 py-2 text-left text-[13px] text-foreground ${
                      selected ? "bg-accent" : ""
                    }`}
                  >
                    <SelectionLamp on={selected} />
                    <span className="flex size-4 shrink-0 items-center justify-center text-muted-foreground">{it.cmd.icon}</span>
                    <span className="flex-1 truncate">{it.cmd.label}</span>
                    {it.cmd.hint && (
                      <kbd className="font-sans text-[12px] tabular-nums text-muted-foreground">{it.cmd.hint}</kbd>
                    )}
                  </button>
                ) : it.kind === "doc" ? (
                  <DocRow hit={it.doc} idx={idx} selected={selected} onSelect={setSel} onOpen={() => activate(idx)} />
                ) : (
                  <IssueRow issue={it.issue} idx={idx} selected={selected} onSelect={setSel} onOpen={() => activate(idx)} />
                )}
              </div>
            );
          })}
        </div>

        {/* Keyboard legend, read like the lowercase legends on the faceplate */}
        <div aria-hidden className="flex items-center gap-4 border-t border-border px-4 py-2 text-[12px] text-muted-foreground">
          <span><kbd className="font-sans text-foreground">↑↓</kbd> move</span>
          <span><kbd className="font-sans text-foreground">↵</kbd> open</span>
          <span><kbd className="font-sans text-foreground">esc</kbd> {target === "rightSplit" ? "back" : "close"}</span>
        </div>
      </div>
    </div>
  );
}

/** The selected row's indicator: a lit lamp in the signal key; unselected rows keep the slot dark. */
function SelectionLamp({ on }: { on: boolean }) {
  return <span aria-hidden className={`dash-lamp ${on ? "dash-lamp-lit bg-primary" : ""}`} />;
}

function DocRow({
  hit,
  idx,
  selected,
  onSelect,
  onOpen,
}: {
  hit: DocHit;
  idx: number;
  selected: boolean;
  onSelect: (idx: number) => void;
  onOpen: () => void;
}) {
  return (
    <button
      type="button"
      data-idx={idx}
      onMouseMove={() => onSelect(idx)}
      onClick={onOpen}
      className={`flex w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 py-1.5 text-left text-[13px] ${selected ? "bg-accent" : ""}`}
    >
      <SelectionLamp on={selected} />
      <span className="flex size-4 shrink-0 items-center justify-center text-muted-foreground">
        <FileText className="size-4" />
      </span>
      <span className="flex min-w-0 flex-1 flex-col">
        <span className="truncate text-foreground">
          {hit.title}
          {hit.headingPath && <span className="text-muted-foreground"> · {hit.headingPath}</span>}
        </span>
        <span className="truncate text-[12px] text-muted-foreground">{hit.snippet}</span>
      </span>
    </button>
  );
}

function IssueRow({
  issue,
  idx,
  selected,
  onSelect,
  onOpen,
}: {
  issue: IssueListItem;
  idx: number;
  selected: boolean;
  onSelect: (idx: number) => void;
  onOpen: () => void;
}) {
  return (
    <div
      data-idx={idx}
      onMouseMove={() => onSelect(idx)}
      className={`group flex items-center gap-2.5 rounded-md px-2.5 py-1.5 text-[13px] ${selected ? "bg-accent" : ""}`}
    >
      <SelectionLamp on={selected} />
      <span className="flex size-4 shrink-0 items-center justify-center">
        <StatusIcon type={issue.stateType} color={issue.stateColor} />
      </span>
      <button type="button" onClick={onOpen} className="flex min-w-0 flex-1 cursor-pointer items-center gap-2.5 py-0.5 text-left">
        <span className="w-[4.5rem] shrink-0 font-mono text-xs text-muted-foreground">{issue.identifier}</span>
        <span className="truncate text-foreground">{issue.title}</span>
      </button>
      <div className={`flex shrink-0 items-center gap-0.5 ${selected ? "" : "opacity-0 group-hover:opacity-100 group-focus-within:opacity-100"}`}>
        <IconBtn title="Copy ID" onClick={() => copyText(issue.identifier, "ID")}>
          <Copy className="size-3.5" />
        </IconBtn>
        <IconBtn title="Copy link" onClick={() => copyText(issue.url, "Link")}>
          <Link2 className="size-3.5" />
        </IconBtn>
        <IconBtn title="Open in Linear" onClick={() => openUrl(issue.url).catch(() => gooeyToast.error("Couldn't open the link"))}>
          <ExternalLink className="size-3.5" />
        </IconBtn>
      </div>
    </div>
  );
}

function IconBtn({ title, onClick, children }: { title: string; onClick: () => void; children: ReactNode }) {
  return (
    <button
      type="button"
      title={title}
      aria-label={title}
      onClick={onClick}
      className="dash-control flex size-6 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-popover hover:text-foreground"
    >
      {children}
    </button>
  );
}
