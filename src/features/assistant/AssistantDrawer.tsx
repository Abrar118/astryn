import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useApprovals } from "@/lib/assistantQueries";
import { useAssistantPanel } from "@/lib/assistantPanel";
import { cn } from "@/lib/utils";
import { ApprovalsTab } from "./ApprovalsTab";
import { ChatTab } from "./ChatTab";
import { RemindersTab } from "./RemindersTab";
import { SessionsTab } from "./SessionsTab";

type AssistantTabId = "chat" | "approvals" | "reminders" | "sessions";

const TAB_ORDER: readonly AssistantTabId[] = ["chat", "approvals", "reminders", "sessions"];

export function AssistantDrawer() {
  const { open, setOpen } = useAssistantPanel();
  const { data: approvals } = useApprovals();
  const pendingCount = (approvals ?? []).filter((a) => a.status === "pending").length;

  const [tab, setTab] = useState<AssistantTabId>("chat");
  const baseId = useId();
  const tabRefs = useRef<Partial<Record<AssistantTabId, HTMLButtonElement | null>>>({});
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const prevOpenRef = useRef(false);
  const pendingFocusRef = useRef(false);

  // When opening, reset to Chat and queue focus for the message box once visible.
  useEffect(() => {
    const wasOpen = prevOpenRef.current;
    prevOpenRef.current = open;
    if (open && !wasOpen) {
      pendingFocusRef.current = true;
      setTab("chat");
    } else if (!open) {
      pendingFocusRef.current = false;
    }
  }, [open]);

  useEffect(() => {
    if (open && tab === "chat" && pendingFocusRef.current) {
      pendingFocusRef.current = false;
      inputRef.current?.focus();
    }
  }, [open, tab]);

  const tabId = (id: AssistantTabId) => `${baseId}-tab-${id}`;
  const panelId = (id: AssistantTabId) => `${baseId}-panel-${id}`;

  const onTabKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const currentIndex = TAB_ORDER.indexOf(tab);
    let nextIndex = -1;
    if (e.key === "ArrowRight") nextIndex = (currentIndex + 1) % TAB_ORDER.length;
    else if (e.key === "ArrowLeft") nextIndex = (currentIndex - 1 + TAB_ORDER.length) % TAB_ORDER.length;
    else if (e.key === "Home") nextIndex = 0;
    else if (e.key === "End") nextIndex = TAB_ORDER.length - 1;
    if (nextIndex < 0) return;
    e.preventDefault();
    const nextTab = TAB_ORDER[nextIndex];
    setTab(nextTab);
    tabRefs.current[nextTab]?.focus();
  };

  const onAsideKeyDown = (e: KeyboardEvent<HTMLElement>) => {
    if (e.key === "Escape" && !e.defaultPrevented && !e.nativeEvent.isComposing) {
      e.preventDefault();
      e.stopPropagation();
      setOpen(false);
    }
  };

  return (
    <aside
      aria-label="Assistant"
      aria-hidden={!open}
      inert={!open ? true : undefined}
      onKeyDown={onAsideKeyDown}
      className={cn(
        "flex h-full w-[420px] max-w-full flex-col border-l border-border bg-background transition-transform duration-200 ease-out motion-reduce:transition-none",
        open
          ? "fixed top-0 right-0 bottom-0 z-30 translate-x-0 shadow-[0_8px_24px_var(--overlay-shadow)] min-[1100px]:relative min-[1100px]:inset-auto min-[1100px]:z-auto min-[1100px]:shrink-0 min-[1100px]:shadow-none"
          : "pointer-events-none invisible fixed top-0 right-0 bottom-0 z-30 translate-x-full",
      )}
    >
      <header className="flex shrink-0 items-center justify-between gap-2 border-b border-border px-4 py-2.5">
        <h2 className="text-[15px] font-semibold tracking-tight text-foreground">Assistant</h2>
        <Button
          type="button"
          variant="ghost"
          size="icon-sm"
          aria-label="Close assistant"
          onClick={() => setOpen(false)}
        >
          <X className="size-4" aria-hidden />
        </Button>
      </header>

      <div
        role="tablist"
        aria-label="Assistant sections"
        onKeyDown={onTabKeyDown}
        className="flex shrink-0 gap-1 border-b border-border bg-sidebar px-3 py-1.5"
      >
        {TAB_ORDER.map((id) => {
          const selected = tab === id;
          return (
            <button
              key={id}
              ref={(el) => {
                tabRefs.current[id] = el;
              }}
              id={tabId(id)}
              type="button"
              role="tab"
              aria-selected={selected}
              aria-controls={panelId(id)}
              tabIndex={selected ? 0 : -1}
              onClick={() => setTab(id)}
              className={cn(
                "dash-control flex items-center gap-1.5 rounded-md px-2.5 py-1 text-[13px] transition-colors motion-reduce:transition-none",
                selected
                  ? "bg-card font-medium text-foreground"
                  : "text-muted-foreground hover:bg-sidebar-accent hover:text-foreground",
              )}
            >
              {id === "chat" && "Chat"}
              {id === "approvals" && (
                <>
                  <span>Approvals</span>
                  {pendingCount > 0 && (
                    <span className="tabular-nums text-[12px] text-muted-foreground">
                      ({pendingCount})
                    </span>
                  )}
                </>
              )}
              {id === "reminders" && "Reminders"}
              {id === "sessions" && "Sessions"}
            </button>
          );
        })}
      </div>

      {/* Keep ChatTab mounted so streaming text and drafts survive tab switches. */}
      <div
        id={panelId("chat")}
        role="tabpanel"
        aria-labelledby={tabId("chat")}
        hidden={tab !== "chat"}
        className="flex min-h-0 flex-1 flex-col"
      >
        <ChatTab inputRef={inputRef} visible={open && tab === "chat"} />
      </div>

      {open && tab === "approvals" && (
        <div
          id={panelId("approvals")}
          role="tabpanel"
          aria-labelledby={tabId("approvals")}
          className="flex min-h-0 flex-1 flex-col"
        >
          <ApprovalsTab />
        </div>
      )}

      {open && tab === "reminders" && (
        <div
          id={panelId("reminders")}
          role="tabpanel"
          aria-labelledby={tabId("reminders")}
          className="flex min-h-0 flex-1 flex-col"
        >
          <RemindersTab />
        </div>
      )}

      {open && tab === "sessions" && (
        <div
          id={panelId("sessions")}
          role="tabpanel"
          aria-labelledby={tabId("sessions")}
          className="flex min-h-0 flex-1 flex-col"
        >
          <SessionsTab />
        </div>
      )}
    </aside>
  );
}
