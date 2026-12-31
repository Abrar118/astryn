import { useEffect, useRef, useState, type KeyboardEvent, type MouseEvent } from "react";
import { Plus, SquareSplitHorizontal } from "lucide-react";
import type { ScreenId } from "@/lib/commands";
import {
  VIEW_META,
  placeForView,
  visibleViews,
  useModules,
  type IsActive,
  type NavPlace,
  type NavView,
} from "@/lib/modules";
import type { ViewKind } from "@/lib/paneModel";
import { cn } from "@/lib/utils";

/** Stable tab id pairing a pane's group tab with its tabpanel's `aria-labelledby`. */
export function paneGroupTabId(paneId: string, view: NavView): string {
  return `pane-${paneId}-group-tab-${view}`;
}

/** Active screens for `activeView`'s place when more than one is on; otherwise null (no switcher row). */
export function paneGroupViews(
  activeView: ViewKind,
  isActive: IsActive,
  disabledScreens: readonly ScreenId[] = [],
): { place: NavPlace; views: NavView[] } | null {
  const place = placeForView(activeView);
  if (!place) return null;
  const visible = visibleViews(isActive, disabledScreens);
  const views = place.views.filter((v) => visible.includes(v));
  return views.length > 1 ? { place, views } : null;
}

/**
 * Compact shared switcher at the top of a pane when the active place has more
 * than one screen on. Implements WAI-ARIA tabs with roving tabindex and arrow /
 * Home / End navigation. Renders nothing when a place has only one screen on.
 */
export function PaneGroupTabs({
  paneId,
  activeView,
  panelId,
  onSelect,
  onOpenNewTab,
  onOpenRightSplit,
}: {
  paneId: string;
  activeView: ViewKind;
  panelId: string;
  onSelect: (view: NavView) => void;
  onOpenNewTab?: (view: NavView) => void;
  onOpenRightSplit?: (view: NavView) => void;
}) {
  const { isActive, disabledScreens } = useModules();
  const tabRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const [menu, setMenu] = useState<{ view: NavView; x: number; y: number } | null>(null);

  useEffect(() => {
    if (!menu) return;
    const close = () => setMenu(null);
    const onKey = (e: globalThis.KeyboardEvent) => {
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

  const group = paneGroupViews(activeView, isActive, disabledScreens);
  if (!group) return null;

  const { place, views } = group;

  const onKeyDown = (e: KeyboardEvent<HTMLButtonElement>, index: number) => {
    const next =
      e.key === "ArrowRight" ? (index + 1) % views.length
      : e.key === "ArrowLeft" ? (index - 1 + views.length) % views.length
      : e.key === "Home" ? 0
      : e.key === "End" ? views.length - 1
      : -1;
    if (next < 0) return;
    e.preventDefault();
    const target = views[next];
    onSelect(target);
    tabRefs.current[next]?.focus();
  };

  const onContextMenu = (view: NavView, e: MouseEvent) => {
    if (!onOpenNewTab && !onOpenRightSplit) return;
    e.preventDefault();
    e.stopPropagation();
    setMenu({ view, x: e.clientX, y: e.clientY });
  };

  return (
    <>
      <div
        role="tablist"
        aria-label={`${place.label} views`}
        className="no-scrollbar flex shrink-0 items-center gap-1 overflow-x-auto border-b border-border bg-background px-3 py-1.5"
      >
        {views.map((view, index) => {
          const { label, icon: Icon } = VIEW_META[view];
          const selected = view === activeView;
          return (
            <button
              key={view}
              ref={(el) => {
                tabRefs.current[index] = el;
              }}
              type="button"
              role="tab"
              id={paneGroupTabId(paneId, view)}
              aria-selected={selected}
              aria-controls={panelId}
              tabIndex={selected ? 0 : -1}
              onClick={() => onSelect(view)}
              onKeyDown={(e) => onKeyDown(e, index)}
              onContextMenu={(e) => onContextMenu(view, e)}
              className={cn(
                "dash-control relative flex h-7 shrink-0 items-center gap-1.5 rounded-md px-2.5 text-[12px] transition-colors motion-reduce:transition-none",
                selected
                  ? "bg-accent font-medium text-foreground"
                  : "text-muted-foreground hover:bg-accent hover:text-foreground",
              )}
            >
              <Icon aria-hidden className="size-3.5 shrink-0" />
              <span>{label}</span>
              {selected && (
                <span aria-hidden="true" className="absolute inset-x-2 bottom-0 h-0.5 rounded-full bg-primary" />
              )}
            </button>
          );
        })}
      </div>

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
          {onOpenNewTab && (
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                onOpenNewTab(menu.view);
                setMenu(null);
              }}
              className="dash-control flex w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-[13px] text-foreground transition-colors hover:bg-accent motion-reduce:transition-none"
            >
              <Plus aria-hidden className="size-3.5 text-muted-foreground" />
              Open {VIEW_META[menu.view].label} in new tab
            </button>
          )}
          {onOpenRightSplit && (
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                onOpenRightSplit(menu.view);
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
