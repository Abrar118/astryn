import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useSearchParams } from "react-router-dom";
import { CalendarClock, ChevronRight, CircleCheck, CircleDashed, Maximize2, PanelRight, SquareSplitHorizontal, Trash2 } from "lucide-react";
import { DUE_PRESETS } from "@/features/issues/issueFields";
import { useDeleteTask, useUpdateTask } from "@/lib/taskQueries";
import type { IssueListItem } from "@/lib/commands";
import type { TaskPatch } from "@/lib/tracker";
import { dhakaToday } from "@/lib/dates";
import { useWorkspace } from "@/lib/tabs";
import { cn } from "@/lib/utils";

const ITEM =
  "lt-focus flex w-full cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-left text-[13px] text-foreground hover:bg-accent focus-visible:bg-accent";

/** Right-click menu for a Google task: open, tick, due date, delete. Google Tasks has no priority, assignee or labels. */
export function GoogleTaskMenu({ task, x, y, onClose }: { task: IssueListItem; x: number; y: number; onClose: () => void }) {
  const update = useUpdateTask();
  const del = useDeleteTask();
  const [params, setParams] = useSearchParams();
  const { openIssueTab, openIssueInRightSplit } = useWorkspace();
  const [due, setDue] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  const [top, setTop] = useState(y);
  const left = Math.min(x, window.innerWidth - 248);
  const done = task.stateType === "completed";

  useLayoutEffect(() => {
    const h = ref.current?.offsetHeight ?? 0;
    setTop(y + h > window.innerHeight - 8 ? Math.max(8, y - h) : y);
  }, [y, due, confirm]);

  useEffect(() => {
    ref.current?.querySelector<HTMLElement>("button")?.focus();
    const onDoc = (e: MouseEvent) => ref.current && !ref.current.contains(e.target as Node) && onClose();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        const items = [...(ref.current?.querySelectorAll<HTMLElement>("button") ?? [])];
        const i = items.indexOf(document.activeElement as HTMLElement);
        items[(i + (e.key === "ArrowDown" ? 1 : -1) + items.length) % items.length]?.focus();
        e.preventDefault();
      }
    };
    document.addEventListener("mousedown", onDoc);
    document.addEventListener("keydown", onKey);
    window.addEventListener("resize", onClose);
    return () => {
      document.removeEventListener("mousedown", onDoc);
      document.removeEventListener("keydown", onKey);
      window.removeEventListener("resize", onClose);
    };
  }, [onClose]);

  const patch = (p: TaskPatch) => {
    update.mutate({ id: task.id, patch: p });
    onClose();
  };
  const today = dhakaToday();

  return (
    <div
      ref={ref}
      role="menu"
      aria-label={`${task.identifier} actions`}
      className="lt-overlay fixed z-50 w-60 rounded-lg border border-border bg-popover p-1"
      style={{ left, top }}
    >
      <button type="button" className={ITEM} onClick={() => (setParams({ issue: task.id }), onClose())}>
        <PanelRight className="size-4 text-muted-foreground" /> Open
      </button>
      <button type="button" className={ITEM} onClick={() => (openIssueTab(task.id), onClose())}>
        <Maximize2 className="size-4 text-muted-foreground" /> Open in new tab
      </button>
      <button type="button" className={ITEM} onClick={() => (openIssueInRightSplit(task.id), onClose())}>
        <SquareSplitHorizontal className="size-4 text-muted-foreground" /> Open to the side
      </button>
      <div className="my-1 h-px bg-border" />
      <button type="button" className={ITEM} onClick={() => patch({ stateId: done ? "gt_todo" : "gt_done" })}>
        {done ? <CircleDashed className="size-4 text-muted-foreground" /> : <CircleCheck className="size-4 text-muted-foreground" />}
        {done ? "Mark as to do" : "Mark as done"}
      </button>
      <button type="button" className={ITEM} aria-expanded={due} onClick={() => setDue((v) => !v)}>
        <CalendarClock className="size-4 text-muted-foreground" />
        <span className="flex-1">Due date</span>
        <ChevronRight className={cn("size-3.5 text-muted-foreground transition-transform", due && "rotate-90")} />
      </button>
      {due &&
        DUE_PRESETS.map((p) => (
          <button key={p.label} type="button" className={cn(ITEM, "pl-7")} onClick={() => patch({ dueDate: p.resolve(today) })}>
            {p.label}
          </button>
        ))}
      <div className="my-1 h-px bg-border" />
      {confirm ? (
        <button
          type="button"
          className={cn(ITEM, "bg-destructive/10 font-medium text-destructive hover:bg-destructive/20")}
          onClick={() => {
            del.mutate(task.id, { onSuccess: () => params.get("issue") === task.id && setParams({}) });
            onClose();
          }}
        >
          <Trash2 className="size-4" /> Confirm delete
        </button>
      ) : (
        <button type="button" className={cn(ITEM, "text-destructive hover:bg-destructive/10")} onClick={() => setConfirm(true)}>
          <Trash2 className="size-4" /> Delete task…
        </button>
      )}
    </div>
  );
}
