import { useId } from "react";
import { ListFilter } from "lucide-react";
import { Popover } from "@/components/Popover";
import { Button } from "@/components/ui/button";
import { MODULES, useModules } from "@/lib/modules";
import { TRACKER_ADAPTERS, type TrackerId } from "@/lib/tracker";
import {
  TASK_PRIORITIES,
  TASK_STATUSES,
  setTaskFilterHidden,
  showAllTasks,
  trackerKey,
  useHiddenTaskFilters,
} from "./taskFilters";

function FilterSection({
  title,
  items,
  hidden,
}: {
  title: string;
  items: readonly { key: string; label: string }[];
  hidden: readonly string[];
}) {
  const headingId = useId();
  return (
    <div role="group" aria-labelledby={headingId} className="flex flex-col gap-0.5">
      <div id={headingId} className="px-1.5 pb-0.5 text-[11px] font-medium text-muted-foreground">
        {title}
      </div>
      {items.map((item) => {
        const shown = !hidden.includes(item.key);
        return (
          <label
            key={item.key}
            className="flex h-7 cursor-pointer items-center gap-2 rounded-md px-1.5 text-[13px] text-foreground transition-colors hover:bg-foreground/[0.04]"
          >
            <input
              type="checkbox"
              checked={shown}
              onChange={(e) => setTaskFilterHidden(item.key, !e.target.checked)}
              className="size-4 cursor-pointer accent-primary"
            />
            <span className="min-w-0 flex-1 truncate">{item.label}</span>
          </label>
        );
      })}
    </div>
  );
}

/** Task-only filter menu for the calendar (Google Calendar events are always shown). */
export function CalendarFilters({
  colorBy,
  onColorBy,
}: {
  colorBy: "state" | "priority";
  onColorBy: (c: "state" | "priority") => void;
}) {
  const { isActive } = useModules();
  const hidden = useHiddenTaskFilters();
  const colorById = useId();

  const sourceItems = (Object.keys(TRACKER_ADAPTERS) as TrackerId[])
    .filter((id) => isActive(id))
    .map((id) => ({ key: trackerKey(id), label: MODULES[id].name }));

  const menuKeys = new Set([
    ...sourceItems.map((s) => s.key),
    ...TASK_STATUSES.map((s) => s.key),
    ...TASK_PRIORITIES.map((p) => p.key),
  ]);
  const hiddenCount = hidden.filter((k) => menuKeys.has(k)).length;

  return (
    <Popover
      align="start"
      buttonClassName="flex cursor-pointer items-center gap-1.5 rounded-md border-0 bg-muted py-1.5 pl-2 pr-2 text-xs font-medium text-foreground transition-colors hover:bg-accent focus:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-60"
      panelClassName="glass max-h-[min(36rem,80vh)] w-60 overflow-y-auto rounded-xl p-3"
      button={
        <>
          <ListFilter className="size-3.5 text-muted-foreground" />
          <span>Filter tasks{hiddenCount > 0 ? ` · ${hiddenCount} hidden` : ""}</span>
        </>
      }
    >
      {() => (
        <div className="flex flex-col gap-3">
          {sourceItems.length > 0 && <FilterSection title="Source" items={sourceItems} hidden={hidden} />}
          <FilterSection title="Status" items={TASK_STATUSES} hidden={hidden} />
          <FilterSection title="Priority" items={TASK_PRIORITIES} hidden={hidden} />

          <div className="flex items-center justify-between gap-2 px-1.5 pt-1">
            <span id={colorById} className="text-[12px] text-muted-foreground">Color by</span>
            <div role="group" aria-labelledby={colorById} className="face-segment">
              {(["state", "priority"] as const).map((c) => (
                <button
                  key={c}
                  type="button"
                  onClick={() => onColorBy(c)}
                  aria-pressed={colorBy === c}
                  className="face-segment-item lowercase"
                >
                  {c}
                </button>
              ))}
            </div>
          </div>

          {hiddenCount > 0 && (
            <div className="flex justify-end">
              <Button type="button" variant="ghost" size="sm" onClick={showAllTasks}>
                Show all
              </Button>
            </div>
          )}
        </div>
      )}
    </Popover>
  );
}
