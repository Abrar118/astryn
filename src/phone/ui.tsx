import { useEffect, useId, useRef, type ReactNode, type RefObject } from "react";

export type IconName =
  | "send"
  | "stop"
  | "close"
  | "back"
  | "chevron"
  | "plus"
  | "main"
  | "today"
  | "chat"
  | "check"
  | "more"
  | "edit"
  | "note"
  | "trash"
  | "out"
  | "share"
  | "news"
  | "bookmark"
  | "bookmarkFilled"
  | "volume"
  | "refresh"
  | "world"
  | "cpu"
  | "briefcase"
  | "flag"
  | "screen"
  | "spark"
  | "bot"
  | "flask"
  | "atom"
  | "work"
  | "trophy"
  | "film"
  | "external";

export type StatusKind = "urgent" | "normal" | "wait" | "off" | "ok";

export type TabId = "today" | "work" | "news" | "chat" | "approvals" | "more";

function renderIconPath(name: IconName): ReactNode {
  switch (name) {
    case "send":
      return <path d="M12 19V5M6 11l6-6 6 6" />;
    case "stop":
      return <rect x="7" y="7" width="10" height="10" rx="2" fill="currentColor" />;
    case "close":
      return <path d="M6 6l12 12M18 6 6 18" />;
    case "back":
      return <path d="m15 5-7 7 7 7" />;
    case "chevron":
      return <path d="m9 6 6 6-6 6" />;
    case "plus":
      return <path d="M12 5v14M5 12h14" />;
    case "main":
      return <path d="M4 11.5 12 5l8 6.5M6.5 10v9h11v-9" />;
    case "today":
      return (
        <>
          <rect x="4" y="5" width="16" height="15" rx="3" />
          <path d="M4 10h16M9 3v4M15 3v4" />
        </>
      );
    case "chat":
      return (
        <path d="M5 5h14a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1h-8l-5 4v-4H5a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1z" />
      );
    case "check":
      return (
        <>
          <circle cx="12" cy="12" r="8.5" />
          <path d="m8.5 12.2 2.4 2.4 4.6-5" />
        </>
      );
    case "more":
      return (
        <>
          <circle cx="6" cy="12" r="1.3" fill="currentColor" />
          <circle cx="12" cy="12" r="1.3" fill="currentColor" />
          <circle cx="18" cy="12" r="1.3" fill="currentColor" />
        </>
      );
    case "edit":
      return <path d="M5 19h4L19 9l-4-4L5 15zM13 7l4 4" />;
    case "note":
      return <path d="M5 7h14M5 12h14M5 17h8" />;
    case "trash":
      return <path d="M5 7h14M10 7V5h4v2M7 7l1 12h8l1-12" />;
    case "out":
      return <path d="M14 5h-8v14h8M11 12h9m-3-3.5 3.5 3.5-3.5 3.5" />;
    case "share":
      return <path d="M12 3v12M8 7l4-4 4 4M5 13v6a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-6" />;
    case "news":
      return (
        <>
          <path d="M4 5h12a1 1 0 0 1 1 1v12a2 2 0 0 0 2 2H6a2 2 0 0 1-2-2V5z" />
          <path d="M17 9h2a1 1 0 0 1 1 1v8a2 2 0 0 1-2 2" />
          <path d="M8 9h5M8 13h5M8 17h3" />
        </>
      );
    case "bookmark":
      return <path d="M6 4h12v16l-6-4-6 4V4z" />;
    case "bookmarkFilled":
      return <path d="M6 4h12v16l-6-4-6 4V4z" fill="currentColor" />;
    case "volume":
      return (
        <>
          <path d="M11 5 6 9H3v6h3l5 4V5z" />
          <path d="M15.5 8.5a5 5 0 0 1 0 7M18.5 5.5a9 9 0 0 1 0 13" />
        </>
      );
    case "refresh":
      return (
        <>
          <path d="M20 12a8 8 0 1 1-2.3-5.7" />
          <path d="M20 4v4h-4" />
        </>
      );
    case "world":
      return (
        <>
          <circle cx="12" cy="12" r="9" />
          <path d="M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18" />
        </>
      );
    case "cpu":
      return (
        <>
          <rect x="7" y="7" width="10" height="10" rx="2" />
          <path d="M10 3v4M14 3v4M10 17v4M14 17v4M3 10h4M3 14h4M17 10h4M17 14h4" />
        </>
      );
    case "briefcase":
      return (
        <>
          <rect x="3" y="7" width="18" height="13" rx="2" />
          <path d="M9 7V5a2 2 0 0 1 2-2h2a2 2 0 0 1 2 2v2M3 12h18" />
        </>
      );
    case "flag":
      return <path d="M5 21V4m0 1h12l-2.5 4.5L17 14H5" />;
    case "screen":
      return <path d="M4 5h16v11H4zM9 20h6M12 16v4" />;
    case "spark":
      return <path d="M12 3l2 6 6 2-6 2-2 6-2-6-6-2 6-2zM19 4v3M20.5 5.5h-3" />;
    case "bot":
      return <path d="M6 9h12v10H6zM12 9V5M10 5h4M9.5 13v1M14.5 13v1M3 13v3M21 13v3" />;
    case "work":
      return <path d="M4 5h16v15H4zM8 12l3 3 5-6" />;
    case "atom":
      return (
        <>
          <circle cx="12" cy="12" r="1.5" fill="currentColor" />
          <ellipse cx="12" cy="12" rx="9" ry="3.5" />
          <ellipse cx="12" cy="12" rx="9" ry="3.5" transform="rotate(60 12 12)" />
          <ellipse cx="12" cy="12" rx="9" ry="3.5" transform="rotate(120 12 12)" />
        </>
      );
    case "flask":
      return <path d="M9 3h6M10 3v6l-5 9a2 2 0 0 0 2 3h10a2 2 0 0 0 2-3l-5-9V3M7.5 15h9" />;
    case "trophy":
      return <path d="M7 4h10v5a5 5 0 0 1-10 0zM7 6H4a3 3 0 0 0 3 4M17 6h3a3 3 0 0 1-3 4M12 14v4M8 21h8M10 18h4v3h-4z" />;
    case "film":
      return <path d="M4 9h16v11H4zM4 9l-.5-4 15-2 .5 4zM8 4.5 11 8M13.5 4l3 3.500" />;
    case "external":
      return <path d="M14 4h6v6M20 4l-9 9M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5" />;
  }
}

export function Icon({ name, className }: { name: IconName; className?: string }) {
  return (
    <svg
      className={className ? `i ${className}` : "i"}
      viewBox="0 0 24 24"
      aria-hidden="true"
    >
      {renderIconPath(name)}
    </svg>
  );
}

export function StatusMark({ kind }: { kind: StatusKind }) {
  return (
    <svg className={`st st-${kind}`} viewBox="0 0 16 16" aria-hidden="true">
      {kind === "urgent" && (
        <>
          <rect x="1" y="1" width="14" height="14" rx="4" fill="currentColor" />
          <path
            d="M8 4.4v4.4M8 11.3v.2"
            stroke="var(--card)"
            strokeWidth="2"
            strokeLinecap="round"
          />
        </>
      )}
      {kind === "normal" && (
        <>
          <rect x="2" y="9" width="3" height="5" rx="1" fill="currentColor" />
          <rect x="6.5" y="6" width="3" height="8" rx="1" fill="currentColor" />
          <rect x="11" y="3" width="3" height="11" rx="1" fill="currentColor" opacity=".3" />
        </>
      )}
      {kind === "wait" && (
        <>
          <circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" strokeWidth="1.6" />
          <path
            d="M8 4.8V8l2.2 1.6"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.6"
            strokeLinecap="round"
          />
        </>
      )}
      {kind === "off" && (
        <>
          <circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" strokeWidth="1.6" />
          <path d="m4 12 8-8" stroke="currentColor" strokeWidth="1.6" />
        </>
      )}
      {kind === "ok" && (
        <>
          <circle cx="8" cy="8" r="7" fill="currentColor" />
          <path
            d="m4.9 8.2 2.2 2.1 4-4.3"
            fill="none"
            stroke="var(--card)"
            strokeWidth="1.8"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </>
      )}
    </svg>
  );
}

const FOCUSABLE_SELECTOR = [
  "a[href]",
  "button:not([disabled])",
  "input:not([disabled])",
  "textarea:not([disabled])",
  "select:not([disabled])",
  '[tabindex]:not([tabindex="-1"])',
].join(",");

function getFocusable(container: HTMLElement): HTMLElement[] {
  return Array.from(container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).filter(
    (el) => !el.hasAttribute("hidden") && el.getAttribute("aria-hidden") !== "true",
  );
}

export interface SheetProps {
  open: boolean;
  onClose: () => void;
  title: string;
  children: ReactNode;
  footer?: ReactNode;
  bodyClassName?: string;
  initialFocusRef?: RefObject<HTMLElement | null>;
  layerIndex?: 0 | 1 | 2;
}

/** How far a sheet is pulled before letting go closes it. */
const SHEET_DISMISS_PX = 80;

export function Sheet({
  open,
  onClose,
  title,
  children,
  footer,
  bodyClassName,
  initialFocusRef,
  layerIndex = 0,
}: SheetProps) {
  const titleId = useId();
  const dialogRef = useRef<HTMLDivElement>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  const dragFrom = useRef<number | null>(null);

  const pull = (y: number) => {
    const dialog = dialogRef.current;
    if (dragFrom.current === null || !dialog) {
      return;
    }
    dialog.style.transition = "none";
    dialog.style.transform = `translateY(${Math.max(0, y - dragFrom.current)}px)`;
  };

  const release = (y: number | null) => {
    const from = dragFrom.current;
    dragFrom.current = null;
    const dialog = dialogRef.current;
    if (from === null || !dialog) {
      return;
    }
    if (y !== null && y - from >= SHEET_DISMISS_PX) {
      onCloseRef.current();
      return;
    }
    dialog.style.transition = "";
    dialog.style.transform = "";
  };

  useEffect(() => {
    if (!open) {
      return;
    }
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const dialog = dialogRef.current;

    if (dialog) {
      const target =
        initialFocusRef?.current && dialog.contains(initialFocusRef.current)
          ? initialFocusRef.current
          : getFocusable(dialog)[0] ?? dialog;
      target.focus({ preventScroll: true });
    }

    const handleKeyDown = (event: KeyboardEvent) => {
      const currentDialog = dialogRef.current;
      if (!currentDialog) {
        return;
      }
      if (event.key === "Escape") {
        event.stopPropagation();
        event.preventDefault();
        onCloseRef.current();
        return;
      }
      if (event.key === "Tab") {
        const items = getFocusable(currentDialog);
        if (items.length === 0) {
          event.preventDefault();
          currentDialog.focus({ preventScroll: true });
          return;
        }
        const first = items[0];
        const last = items[items.length - 1];
        const active = document.activeElement;
        if (event.shiftKey) {
          if (active === first || !currentDialog.contains(active)) {
            event.preventDefault();
            last.focus({ preventScroll: true });
          }
        } else if (active === last || !currentDialog.contains(active)) {
          event.preventDefault();
          first.focus({ preventScroll: true });
        }
      }
    };

    document.addEventListener("keydown", handleKeyDown);
    return () => {
      document.removeEventListener("keydown", handleKeyDown);
      if (opener && opener.isConnected) {
        opener.focus({ preventScroll: true });
      }
    };
  }, [open, initialFocusRef]);

  if (!open) {
    return null;
  }

  const layerClass =
    layerIndex === 2
      ? "layer sheet-layer sheet-layer-2"
      : layerIndex === 1
        ? "layer sheet-layer sheet-layer-1"
        : "layer sheet-layer";

  return (
    <div className={layerClass}>
      <button
        type="button"
        className="scrim enter"
        tabIndex={-1}
        aria-hidden="true"
        onClick={onClose}
      />
      <div
        ref={dialogRef}
        className="sheet glass enter"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
      >
        {/* Pulling this down closes the sheet. */}
        <div
          className="sheet-drag"
          onTouchStart={(e) => {
            dragFrom.current = e.touches[0].clientY;
          }}
          onTouchMove={(e) => pull(e.touches[0].clientY)}
          onTouchEnd={(e) => release(e.changedTouches[0].clientY)}
          onTouchCancel={() => release(null)}
        >
          <div className="sheet-grip" aria-hidden="true" />
          <div className="sheet-head">
            <h2 id={titleId}>{title}</h2>
            <button type="button" className="icon-btn" aria-label="Close" onClick={onClose}>
              <Icon name="close" />
            </button>
          </div>
        </div>
        <div className={bodyClassName ? `sheet-body ${bodyClassName}` : "sheet-body"}>
          {children}
        </div>
        {footer ? <div className="sheet-foot">{footer}</div> : null}
      </div>
    </div>
  );
}

export interface SegmentedOption<T extends string> {
  value: T;
  label: string;
}

export interface SegmentedProps<T extends string> {
  label: string;
  options: readonly SegmentedOption<T>[];
  value: T;
  onChange: (value: T) => void;
}

export function Segmented<T extends string>({
  label,
  options,
  value,
  onChange,
}: SegmentedProps<T>) {
  return (
    <div className="seg" role="group" aria-label={label}>
      {options.map((opt) => (
        <button
          key={opt.value}
          type="button"
          aria-pressed={opt.value === value}
          onClick={() => onChange(opt.value)}
        >
          {opt.label}
        </button>
      ))}
    </div>
  );
}

const TABS: ReadonlyArray<{ id: TabId; icon: IconName; label: string }> = [
  { id: "today", icon: "today", label: "Today" },
  { id: "work", icon: "work", label: "Work" },
  { id: "news", icon: "news", label: "News" },
  { id: "chat", icon: "chat", label: "Chat" },
  { id: "approvals", icon: "check", label: "Approvals" },
  { id: "more", icon: "more", label: "More" },
];

export interface TabBarProps {
  active: TabId;
  onSelect: (tab: TabId) => void;
  pendingApprovals?: number;
  hasUnreadChat?: boolean;
  showNews?: boolean;
}

export function TabBar({
  active,
  onSelect,
  pendingApprovals = 0,
  hasUnreadChat = false,
  showNews = false,
}: TabBarProps) {
  const tabs = showNews ? TABS : TABS.filter((t) => t.id !== "news");
  return (
    <div className="botbar">
      <nav
        className={tabs.length === 6 ? "tabbar glass six" : "tabbar glass five"}
        aria-label="Sections"
      >
        {tabs.map((tab) => {
          const isCurrent = active === tab.id;
          return (
            <button
              key={tab.id}
              type="button"
              aria-current={isCurrent ? "page" : undefined}
              onClick={() => onSelect(tab.id)}
            >
              <Icon name={tab.icon} />
              <span>{tab.label}</span>
              {tab.id === "approvals" && pendingApprovals > 0 ? (
                <span className="badge">
                  {pendingApprovals}
                  <span className="sr"> waiting</span>
                </span>
              ) : null}
              {tab.id === "chat" && hasUnreadChat ? (
                <>
                  <span className="pin" aria-hidden="true" />
                  <span className="sr">, unread messages</span>
                </>
              ) : null}
            </button>
          );
        })}
      </nav>
    </div>
  );
}
