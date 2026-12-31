import { useEffect, useState, type MouseEvent, type ReactNode } from "react";
import { MessageSquare, PanelLeftClose, PanelLeftOpen, Plus, RefreshCw, SquareSplitHorizontal } from "lucide-react";
import { useWorkspace } from "@/lib/tabs";
import { VIEW_META, sidebarEntries, visibleViews, useModules, type NavView } from "@/lib/modules";
import { useApprovals, useAssistantStatus } from "@/lib/assistantQueries";
import { useAssistantPanel } from "@/lib/assistantPanel";
import { resolvePlaceView } from "@/lib/placeMemory";
import { cn } from "@/lib/utils";

export const SIDEBAR_COLLAPSED_KEY = "astryn.sidebarCollapsed";
const LEGACY_DOCK_HIDDEN_KEY = "astryn.dockHidden";
/** Auto-collapse below this viewport width (minimum window is 800px wide). */
export const NARROW_WINDOW_PX = 960;

/** Read persisted collapse preference, migrating the legacy `astryn.dockHidden` key once. */
export function readSidebarCollapsed(): boolean {
  try {
    const stored = localStorage.getItem(SIDEBAR_COLLAPSED_KEY);
    if (stored === "1") return true;
    if (stored === "0") return false;
    const legacy = localStorage.getItem(LEGACY_DOCK_HIDDEN_KEY);
    if (legacy !== null) {
      const collapsed = legacy === "1";
      localStorage.setItem(SIDEBAR_COLLAPSED_KEY, collapsed ? "1" : "0");
      localStorage.removeItem(LEGACY_DOCK_HIDDEN_KEY);
      return collapsed;
    }
    return false;
  } catch {
    return false;
  }
}

function isNarrowWindow(): boolean {
  return typeof window !== "undefined" && window.innerWidth < NARROW_WINDOW_PX;
}

function SidebarTooltip({ children }: { children: ReactNode }) {
  return (
    <span
      aria-hidden="true"
      className="pointer-events-none absolute left-full top-1/2 z-40 ml-2 -translate-y-1/2 whitespace-nowrap rounded-md border border-border bg-popover px-2 py-1 text-[11px] font-medium text-foreground opacity-0 shadow-[0_4px_16px_var(--overlay-shadow)] transition-opacity duration-150 motion-reduce:transition-none group-hover:opacity-100 group-focus-visible:opacity-100"
    >
      {children}
    </span>
  );
}

function SidebarButton({
  label,
  ariaLabel,
  active,
  collapsed,
  onClick,
  onContextMenu,
  ariaExpanded,
  badge,
  icon,
}: {
  label: string;
  ariaLabel?: string;
  active?: boolean;
  collapsed: boolean;
  onClick: () => void;
  onContextMenu?: (e: MouseEvent) => void;
  ariaExpanded?: boolean;
  badge?: number;
  icon: ReactNode;
}) {
  const accessibleLabel = ariaLabel ?? label;
  const highlighted = active || ariaExpanded;
  return (
    <button
      type="button"
      onClick={onClick}
      onContextMenu={onContextMenu}
      aria-label={accessibleLabel}
      aria-current={active ? "page" : undefined}
      aria-expanded={ariaExpanded}
      className={cn(
        "dash-control group relative flex h-8 w-full items-center rounded-md text-[13px] transition-colors motion-reduce:transition-none",
        collapsed ? "justify-center px-0" : "gap-2.5 px-2.5 text-left",
        highlighted
          ? "bg-card font-medium text-foreground"
          : "text-muted-foreground hover:bg-sidebar-accent hover:text-foreground",
      )}
    >
      <span className={cn("flex size-4 shrink-0 items-center justify-center", active && "text-primary")}>
        {icon}
      </span>
      {!collapsed && <span className="min-w-0 flex-1 truncate">{label}</span>}
      {!collapsed && badge !== undefined && badge > 0 && (
        <span
          aria-hidden="true"
          className="shrink-0 rounded-md bg-secondary px-1.5 py-0.5 text-[11px] font-medium tabular-nums text-foreground"
        >
          {badge}
        </span>
      )}
      {collapsed && badge !== undefined && badge > 0 && (
        <span
          aria-hidden="true"
          className="absolute top-0.5 right-0.5 flex min-w-3.5 items-center justify-center rounded-full bg-secondary px-1 text-[10px] font-medium leading-3.5 tabular-nums text-foreground"
        >
          {badge}
        </span>
      )}
      {collapsed && <SidebarTooltip>{accessibleLabel}</SidebarTooltip>}
    </button>
  );
}

export function Sidebar({ isSyncing, refresh }: { isSyncing: boolean; refresh: () => void }) {
  const { active, setActiveView, addTab, openViewInRightSplit } = useWorkspace();
  const { isActive, disabledScreens } = useModules();
  const { data: assistantStatus } = useAssistantStatus();
  const assistantOn = isActive("llm") && Boolean(assistantStatus?.enabled);
  const { data: approvals } = useApprovals();
  const { open: assistantOpen, toggle: toggleAssistant } = useAssistantPanel();
  const pendingApprovals = assistantOn
    ? (approvals ?? []).filter((a) => a.status === "pending").length
    : 0;
  const assistantAriaLabel = pendingApprovals > 0 ? `Assistant, ${pendingApprovals} waiting` : "Assistant";
  const [userCollapsed, setUserCollapsed] = useState(readSidebarCollapsed);
  const [narrow, setNarrow] = useState(isNarrowWindow);
  const [narrowOverride, setNarrowOverride] = useState<boolean | null>(null);
  const [menu, setMenu] = useState<{ view: NavView; x: number; y: number } | null>(null);

  const collapsed = narrow ? (narrowOverride ?? true) : userCollapsed;

  useEffect(() => {
    const onResize = () => {
      const next = isNarrowWindow();
      setNarrow((prev) => {
        if (prev !== next) setNarrowOverride(null);
        return next;
      });
    };
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  useEffect(() => {
    if (!menu) return;
    const close = () => setMenu(null);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setMenu(null);
    };
    window.addEventListener("click", close);
    window.addEventListener("keydown", onKey);
    window.addEventListener("resize", close);
    return () => {
      window.removeEventListener("click", close);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("resize", close);
    };
  }, [menu]);

  const toggleCollapsed = () => {
    const next = !collapsed;
    if (narrow) {
      setNarrowOverride(next);
      return;
    }
    setUserCollapsed(next);
    try {
      localStorage.setItem(SIDEBAR_COLLAPSED_KEY, next ? "1" : "0");
    } catch {
      /* storage unavailable: keep in-memory state only */
    }
  };

  const entries = sidebarEntries(visibleViews(isActive, disabledScreens));
  const mainEntries = entries.filter((e) => e.place.section === "main");
  const footerEntries = entries.filter((e) => e.place.section === "footer");

  const openContextMenu = (view: NavView, e: MouseEvent) => {
    e.preventDefault();
    setMenu({ view, x: e.clientX, y: e.clientY });
  };

  const renderPlace = (entry: (typeof entries)[number]) => {
    const current = entry.views.includes(active.view as NavView) ? (active.view as NavView) : null;
    const target = current ?? resolvePlaceView(entry.place.id, entry.views);
    const Icon = entry.place.icon;
    return (
      <SidebarButton
        key={entry.place.id}
        label={entry.place.label}
        active={current !== null}
        collapsed={collapsed}
        onClick={() => setActiveView(target)}
        onContextMenu={(e) => openContextMenu(target, e)}
        icon={<Icon aria-hidden className="size-4" />}
      />
    );
  };

  const toggleLabel = collapsed ? "Expand sidebar" : "Collapse sidebar";

  return (
    <>
      <aside
        aria-label="Primary navigation"
        data-collapsed={collapsed ? "true" : "false"}
        className={cn(
          "relative z-20 flex h-full shrink-0 flex-col bg-sidebar py-2 transition-[width] duration-150 ease-out motion-reduce:transition-none",
          collapsed ? "w-12 px-2" : "w-44 px-2",
        )}
      >
        <div className={cn("mb-2 flex items-center", collapsed ? "justify-center" : "justify-end")}>
          <button
            type="button"
            onClick={toggleCollapsed}
            aria-label={toggleLabel}
            aria-expanded={!collapsed}
            className="dash-control group relative flex size-8 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-sidebar-accent hover:text-foreground motion-reduce:transition-none"
          >
            {collapsed ? <PanelLeftOpen aria-hidden className="size-4" /> : <PanelLeftClose aria-hidden className="size-4" />}
            {collapsed && <SidebarTooltip>{toggleLabel}</SidebarTooltip>}
          </button>
        </div>

        <nav aria-label="Workspace" className="flex flex-1 flex-col gap-0.5">
          {mainEntries.map(renderPlace)}
        </nav>

        <div className="mt-auto flex flex-col gap-0.5 border-t border-sidebar-border pt-2">
          {assistantOn && (
            <SidebarButton
              label="Assistant"
              ariaLabel={assistantAriaLabel}
              ariaExpanded={assistantOpen}
              badge={pendingApprovals}
              collapsed={collapsed}
              onClick={toggleAssistant}
              icon={<MessageSquare aria-hidden className="size-4" />}
            />
          )}
          <SidebarButton
            label={isSyncing ? "Syncing…" : "Refresh"}
            collapsed={collapsed}
            onClick={refresh}
            icon={<RefreshCw aria-hidden className={cn("size-4", isSyncing && "animate-spin motion-reduce:animate-none")} />}
          />
          {footerEntries.map(renderPlace)}
        </div>
      </aside>

      {menu && (
        <div
          role="menu"
          data-command-shortcut-blocker
          className="fixed z-40 min-w-48 rounded-lg border border-border bg-popover p-1 shadow-[0_4px_16px_var(--overlay-shadow)]"
          style={{
            left: Math.min(menu.x, window.innerWidth - 210),
            top: Math.min(menu.y, window.innerHeight - 92),
          }}
          onClick={(e) => e.stopPropagation()}
        >
          <button
            type="button"
            role="menuitem"
            onClick={() => {
              addTab(menu.view);
              setMenu(null);
            }}
            className="dash-control flex w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-[13px] text-foreground transition-colors hover:bg-accent motion-reduce:transition-none"
          >
            <Plus aria-hidden className="size-3.5 text-muted-foreground" />
            Open {VIEW_META[menu.view].label} in new tab
          </button>
          {openViewInRightSplit && (
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                openViewInRightSplit(menu.view);
                setMenu(null);
              }}
              className="dash-control flex w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-[13px] text-foreground transition-colors hover:bg-accent motion-reduce:transition-none"
            >
              <SquareSplitHorizontal aria-hidden className="size-3.5 text-muted-foreground" />
              Open {VIEW_META[menu.view].label} in right split
            </button>
          )}
        </div>
      )}
    </>
  );
}
