import {
  useEffect,
  useId,
  useRef,
  useState,
  type KeyboardEvent,
  type PointerEvent,
} from "react";
import { useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import { X } from "lucide-react";
import { IndicatorLamp, type Lamp } from "@/components/IndicatorLamp";
import { Popover } from "@/components/Popover";
import { Button } from "@/components/ui/button";
import {
  ASSISTANT_KEYS,
  useApprovals,
  useAssistantStatus,
  useModelServerStatus,
} from "@/lib/assistantQueries";
import { useAssistantPanel } from "@/lib/assistantPanel";
import { desktopReadout } from "@/lib/desktopModel";
import {
  errorText,
  loadServerModel,
  startModelServer,
  stopModelServer,
  unloadServerModel,
  type ModelServerStatus,
} from "@/lib/commands";
import { cn } from "@/lib/utils";
import { ApprovalsTab } from "./ApprovalsTab";
import { ChatTab } from "./ChatTab";
import { RemindersTab } from "./RemindersTab";
import { SessionsTab } from "./SessionsTab";

type AssistantTabId = "chat" | "approvals" | "reminders" | "sessions";

const TAB_ORDER: readonly AssistantTabId[] = ["chat", "approvals", "reminders", "sessions"];

export const ASSISTANT_WIDTH_KEY = "astryn.assistantWidth";
export const ASSISTANT_DEFAULT_WIDTH = 420;
export const ASSISTANT_MIN_WIDTH = 320;
const ASSISTANT_MAX_WIDTH = 900;
const ASSISTANT_MAX_RATIO = 0.7;
const ASSISTANT_RESIZE_STEP = 20;
const MOBILE_BREAKPOINT = 640;

function getViewportWidth(): number {
  return typeof window === "undefined" ? 1280 : window.innerWidth;
}

function maxWidthFor(viewportWidth: number): number {
  return Math.max(
    ASSISTANT_MIN_WIDTH,
    Math.min(ASSISTANT_MAX_WIDTH, Math.floor(viewportWidth * ASSISTANT_MAX_RATIO)),
  );
}

function clampWidth(width: number, viewportWidth: number): number {
  const max = maxWidthFor(viewportWidth);
  return Math.min(max, Math.max(ASSISTANT_MIN_WIDTH, Math.round(width)));
}

function readStoredWidth(viewportWidth: number): number {
  try {
    const raw = window.localStorage.getItem(ASSISTANT_WIDTH_KEY);
    if (raw === null || raw.trim() === "") {
      return clampWidth(ASSISTANT_DEFAULT_WIDTH, viewportWidth);
    }
    const parsed = Number(raw);
    if (!Number.isFinite(parsed)) {
      return clampWidth(ASSISTANT_DEFAULT_WIDTH, viewportWidth);
    }
    return clampWidth(parsed, viewportWidth);
  } catch {
    return clampWidth(ASSISTANT_DEFAULT_WIDTH, viewportWidth);
  }
}

function saveStoredWidth(width: number): void {
  try {
    window.localStorage.setItem(ASSISTANT_WIDTH_KEY, String(Math.round(width)));
  } catch {
    /* ignore storage failures */
  }
}

function ModelStatusPopover() {
  const qc = useQueryClient();
  const { data: status } = useAssistantStatus();
  const { data: serverStatus } = useModelServerStatus();
  const [busy, setBusy] = useState(false);

  const serverState =
    serverStatus?.state ??
    (status?.router === "ready"
      ? "outside"
      : status?.router === "down"
        ? "off"
        : undefined);
  const serverSetUp = Boolean(serverStatus?.programSet && serverStatus?.modelsSet);
  const assistantModel = serverStatus?.assistantModel ?? status?.ourModel ?? null;
  const modelEntry = assistantModel
    ? serverStatus?.models.find((m) => m.id === assistantModel)
    : undefined;
  const isModelLoading = modelEntry?.state === "loading";
  const isModelLoaded =
    modelEntry?.state === "loaded" ||
    modelEntry?.state === "sleeping" ||
    (!serverStatus && Boolean(status?.ourModelLoaded));

  let lamp: Lamp = "off";
  let label = "Server off";
  if (serverState === "starting" || isModelLoading) {
    lamp = "warning";
    label = "Starting…";
  } else if (serverState === "off" || !serverState) {
    lamp = "off";
    label = "Server off";
  } else if (isModelLoaded) {
    lamp = "success";
    label = assistantModel ?? "Loaded";
  } else {
    lamp = "neutral";
    label = "Model not loaded";
  }

  if (status?.remote) {
    const readout = desktopReadout(status);
    return (
      <span
        title={readout.detail}
        className="flex min-w-0 max-w-44 items-center gap-1.5 px-2 py-1 text-[12px] text-muted-foreground"
      >
        <IndicatorLamp tone={readout.lamp} />
        <span className="truncate">{readout.text}</span>
      </span>
    );
  }

  const runAction = async (
    title: string,
    fn: () => Promise<ModelServerStatus>,
    close: () => void,
  ) => {
    if (busy) return;
    setBusy(true);
    try {
      const next = await fn();
      qc.setQueryData(ASSISTANT_KEYS.modelServer, next);
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.status });
      close();
    } catch (err) {
      gooeyToast.error(title, { description: errorText(err) });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.modelServer });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.status });
    } finally {
      setBusy(false);
    }
  };

  return (
    <Popover
      align="end"
      buttonTitle="Model server status"
      buttonClassName="dash-control flex min-w-0 max-w-44 items-center gap-1.5 rounded-md px-2 py-1 text-[12px] text-muted-foreground transition-colors hover:bg-foreground/[0.06] hover:text-foreground"
      panelClassName="glass w-56 rounded-[12px] p-2.5 text-[12px] text-popover-foreground"
      button={
        <>
          <IndicatorLamp tone={lamp} />
          <span className="truncate">{label}</span>
        </>
      }
    >
      {(close) => (
        <div className="flex flex-col gap-2">
          <div className="flex items-center gap-2 px-0.5">
            <IndicatorLamp tone={lamp} />
            <span className="min-w-0 flex-1 truncate font-medium text-foreground">{label}</span>
          </div>
          {serverState === "outside" && (
            <p className="px-0.5 text-[11.5px] text-muted-foreground">
              Started outside Astryn
            </p>
          )}
          <div className="flex flex-wrap items-center gap-1.5">
            {serverState === "off" && (
              <Button
                type="button"
                variant="outline"
                size="xs"
                disabled={busy || !serverSetUp}
                onClick={() => void runAction("Couldn't start the model server", startModelServer, close)}
              >
                Start
              </Button>
            )}
            {serverState === "running" && (
              <Button
                type="button"
                variant="outline"
                size="xs"
                disabled={busy}
                onClick={() => void runAction("Couldn't stop the model server", stopModelServer, close)}
              >
                Stop
              </Button>
            )}
            {(serverState === "running" || serverState === "outside") && assistantModel && (
              isModelLoaded ? (
                <Button
                  type="button"
                  variant="outline"
                  size="xs"
                  disabled={busy}
                  onClick={() =>
                    void runAction("Couldn't unload model", () => unloadServerModel(assistantModel), close)
                  }
                >
                  Unload
                </Button>
              ) : (
                <Button
                  type="button"
                  variant="outline"
                  size="xs"
                  disabled={busy || isModelLoading}
                  onClick={() =>
                    void runAction("Couldn't load model", () => loadServerModel(assistantModel), close)
                  }
                >
                  {isModelLoading ? "Loading…" : "Load"}
                </Button>
              )
            )}
          </div>
        </div>
      )}
    </Popover>
  );
}

export function AssistantDrawer() {
  const { open, setOpen, seedVersion } = useAssistantPanel();
  const { data: approvals } = useApprovals();
  const pendingCount = (approvals ?? []).filter((a) => a.status === "pending").length;

  const [tab, setTab] = useState<AssistantTabId>("chat");
  const [viewportWidth, setViewportWidth] = useState(getViewportWidth);
  const [width, setWidth] = useState(() => readStoredWidth(getViewportWidth()));
  const [dragging, setDragging] = useState(false);
  const widthRef = useRef(width);
  widthRef.current = width;
  const dragRef = useRef<{ pointerId: number; startX: number; startWidth: number } | null>(null);
  const baseId = useId();
  const tabRefs = useRef<Partial<Record<AssistantTabId, HTMLButtonElement | null>>>({});
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const prevOpenRef = useRef(false);
  const prevSeedVersionRef = useRef(seedVersion);
  const pendingFocusRef = useRef(false);

  // Re-clamp panel width when the window shrinks or grows.
  useEffect(() => {
    const onResize = () => {
      const nextViewport = window.innerWidth;
      setViewportWidth(nextViewport);
      setWidth((prev) => clampWidth(prev, nextViewport));
    };
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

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

  // When ask() fires while the drawer is already open on another tab, switch to Chat.
  useEffect(() => {
    if (seedVersion === prevSeedVersionRef.current) return;
    prevSeedVersionRef.current = seedVersion;
    if (open) {
      pendingFocusRef.current = true;
      setTab("chat");
    }
  }, [open, seedVersion]);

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

  const maxWidth = maxWidthFor(viewportWidth);
  const showHandle = viewportWidth >= MOBILE_BREAKPOINT;

  const onHandlePointerDown = (e: PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    dragRef.current = {
      pointerId: e.pointerId,
      startX: e.clientX,
      startWidth: widthRef.current,
    };
    setDragging(true);
    e.currentTarget.setPointerCapture?.(e.pointerId);
  };

  const onHandlePointerMove = (e: PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (!drag || drag.pointerId !== e.pointerId) return;
    const next = clampWidth(drag.startWidth + (drag.startX - e.clientX), window.innerWidth);
    widthRef.current = next;
    setWidth(next);
  };

  const endDrag = (e: PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (!drag || drag.pointerId !== e.pointerId) return;
    dragRef.current = null;
    setDragging(false);
    e.currentTarget.releasePointerCapture?.(e.pointerId);
    saveStoredWidth(widthRef.current);
  };

  const onHandleDoubleClick = () => {
    const next = clampWidth(ASSISTANT_DEFAULT_WIDTH, window.innerWidth);
    widthRef.current = next;
    setWidth(next);
    saveStoredWidth(next);
  };

  const onHandleKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const vw = window.innerWidth;
    let next: number | null = null;
    if (e.key === "ArrowLeft") next = clampWidth(widthRef.current + ASSISTANT_RESIZE_STEP, vw);
    else if (e.key === "ArrowRight") next = clampWidth(widthRef.current - ASSISTANT_RESIZE_STEP, vw);
    else if (e.key === "Home") next = ASSISTANT_MIN_WIDTH;
    else if (e.key === "End") next = maxWidthFor(vw);
    if (next === null) return;
    e.preventDefault();
    widthRef.current = next;
    setWidth(next);
    saveStoredWidth(next);
  };

  return (
    <aside
      aria-label="Assistant"
      aria-hidden={!open}
      inert={!open ? true : undefined}
      onKeyDown={onAsideKeyDown}
      style={{ width }}
      className={cn(
        "glass flex h-full w-[420px] max-w-full flex-col overflow-hidden rounded-[14px] motion-reduce:transition-none",
        !dragging && "transition-transform duration-200 ease-out",
        open
          ? "fixed top-2 right-2 bottom-2 z-30 h-[calc(100%-1rem)] translate-x-0 min-[1100px]:relative min-[1100px]:inset-auto min-[1100px]:z-auto min-[1100px]:my-2 min-[1100px]:mr-2 min-[1100px]:h-[calc(100%-1rem)] min-[1100px]:shrink-0"
          : "pointer-events-none invisible fixed top-2 right-2 bottom-2 z-30 h-[calc(100%-1rem)] translate-x-[calc(100%+1rem)]",
      )}
    >
      {showHandle && (
        <div
          role="separator"
          aria-orientation="vertical"
          aria-label="Resize assistant"
          aria-valuenow={width}
          aria-valuemin={ASSISTANT_MIN_WIDTH}
          aria-valuemax={maxWidth}
          tabIndex={0}
          onPointerDown={onHandlePointerDown}
          onPointerMove={onHandlePointerMove}
          onPointerUp={endDrag}
          onPointerCancel={endDrag}
          onDoubleClick={onHandleDoubleClick}
          onKeyDown={onHandleKeyDown}
          className="group absolute inset-y-0 left-0 z-10 hidden w-1.5 cursor-col-resize touch-none outline-none select-none sm:block"
        >
          <span
            aria-hidden
            className={cn(
              "pointer-events-none absolute inset-y-3 left-0.5 w-0.5 rounded-full bg-transparent transition-colors motion-reduce:transition-none",
              dragging
                ? "bg-primary/60"
                : "group-hover:bg-primary/45 group-focus-visible:bg-primary/65",
            )}
          />
        </div>
      )}
      <header className="flex shrink-0 items-center justify-between gap-2 px-4 pt-3 pb-2">
        <h2 className="text-[15px] font-semibold tracking-tight text-foreground">Assistant</h2>
        <div className="flex min-w-0 items-center gap-1">
          <ModelStatusPopover />
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label="Close assistant"
            onClick={() => setOpen(false)}
          >
            <X className="size-4" aria-hidden />
          </Button>
        </div>
      </header>

      <div className="shrink-0 px-3 pb-2">
        <div
          role="tablist"
          aria-label="Assistant sections"
          onKeyDown={onTabKeyDown}
          className="flex gap-0.5 rounded-full bg-muted p-0.5"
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
                  "dash-control flex min-h-7 flex-1 items-center justify-center gap-1.5 rounded-full px-1.5 py-1 text-[12px] font-medium whitespace-nowrap transition-all motion-reduce:transition-none",
                  selected
                    ? "bg-card text-foreground shadow-[0_1px_3px_var(--overlay-shadow)]"
                    : "text-muted-foreground hover:text-foreground",
                )}
              >
                {id === "chat" && "Chat"}
                {id === "approvals" && (
                  <>
                    <span>Approvals</span>
                    {pendingCount > 0 && (
                      <span className="inline-grid h-[18px] min-w-[18px] place-items-center rounded-full bg-primary px-1 text-[11px] font-semibold tabular-nums text-primary-foreground">
                        <span className="sr-only">(</span>
                        {pendingCount}
                        <span className="sr-only">)</span>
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
