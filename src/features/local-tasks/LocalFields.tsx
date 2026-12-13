/** Small shared controls for local tasks: status, priority, assignee and sprint pickers. */
import { ChevronDown, IterationCcw, User } from "lucide-react";
import { Popover, PopoverItem } from "@/components/Popover";
import { IndicatorLamp, type Lamp } from "@/components/IndicatorLamp";
import { StatusIcon } from "@/features/drawer/issueGlyphs";
import { PRIORITIES } from "@/features/issues/issueFields";
import type { LocalSprint, LocalStatus } from "@/lib/commands";
import { LOCAL_ME } from "@/lib/tracker";
import { cn } from "@/lib/utils";

const TRIGGER =
  "lt-focus flex min-w-0 cursor-pointer items-center gap-1.5 rounded-md px-1.5 py-1 text-sm text-foreground transition-colors hover:bg-accent disabled:cursor-not-allowed disabled:opacity-60";
export const PANEL = "lt-overlay max-h-72 w-56 overflow-y-auto rounded-lg border border-border bg-popover p-1";

/** Priority Mapping Rule: Urgent = destructive, High = warning, Medium = info, Low = muted; none is an unlit ring. */
const PRIORITY_LAMP: Record<number, Lamp> = { 1: "danger", 2: "warning", 3: "info", 4: "neutral", 0: "off" };

export function PriorityLamp({ value, className }: { value: number; className?: string }) {
  return <IndicatorLamp tone={PRIORITY_LAMP[value] ?? "off"} className={className} />;
}

export function priorityLabel(value: number): string {
  return (PRIORITIES.find((x) => x.value === value) ?? PRIORITIES[PRIORITIES.length - 1]).label;
}

export function StatusSelect({
  statuses,
  value,
  onChange,
  compact,
  label = "Status",
}: {
  statuses: LocalStatus[];
  value: string | null;
  onChange: (id: string) => void;
  compact?: boolean;
  label?: string;
}) {
  const current = statuses.find((s) => s.id === value);
  return (
    <Popover
      buttonTitle={label}
      buttonClassName={compact ? "lt-focus flex shrink-0 cursor-pointer items-center rounded p-0.5 hover:bg-accent" : TRIGGER}
      panelClassName={PANEL}
      button={
        compact ? (
          <StatusIcon type={current?.category ?? "unstarted"} color={current?.color ?? ""} />
        ) : (
          <>
            <StatusIcon type={current?.category ?? "unstarted"} color={current?.color ?? ""} />
            <span className="truncate">{current?.name ?? "Status"}</span>
          </>
        )
      }
    >
      {(close) =>
        statuses.map((s) => (
          <PopoverItem
            key={s.id}
            icon={<StatusIcon type={s.category} color={s.color} />}
            label={s.name}
            active={s.id === value}
            onClick={() => (onChange(s.id), close())}
          />
        ))
      }
    </Popover>
  );
}

export function PrioritySelect({ value, onChange }: { value: number; onChange: (v: number) => void }) {
  return (
    <Popover
      buttonTitle="Priority"
      buttonClassName={TRIGGER}
      panelClassName={PANEL}
      button={
        <>
          <PriorityLamp value={value} />
          <span className={cn("truncate", value === 0 && "text-muted-foreground")}>{priorityLabel(value)}</span>
        </>
      }
    >
      {(close) =>
        PRIORITIES.map((p) => (
          <PopoverItem
            key={p.value}
            icon={<PriorityLamp value={p.value} />}
            label={p.label}
            active={p.value === value}
            onClick={() => (onChange(p.value), close())}
          />
        ))
      }
    </Popover>
  );
}

export function AssigneeToggle({ value, onChange }: { value: string | null; onChange: (v: string | null) => void }) {
  const mine = value === LOCAL_ME;
  return (
    <Popover
      buttonTitle="Assignee"
      buttonClassName={TRIGGER}
      panelClassName={PANEL}
      button={
        <>
          <User className="size-3.5 text-muted-foreground" />
          <span className={cn(!mine && "text-muted-foreground")}>{mine ? "Me" : "Unassigned"}</span>
        </>
      }
    >
      {(close) => (
        <>
          <PopoverItem label="Me" active={mine} onClick={() => (onChange(LOCAL_ME), close())} />
          <PopoverItem label="Unassigned" active={!mine} onClick={() => (onChange(null), close())} />
        </>
      )}
    </Popover>
  );
}

export function SprintSelect({
  sprints,
  value,
  onChange,
}: {
  sprints: LocalSprint[];
  value: string | null;
  onChange: (id: string | null) => void;
}) {
  const current = sprints.find((s) => s.id === value);
  return (
    <Popover
      buttonTitle="Sprint"
      buttonClassName={TRIGGER}
      panelClassName={PANEL}
      disabled={sprints.length === 0}
      button={
        <>
          <IterationCcw className="size-3.5 text-muted-foreground" />
          <span className={cn("truncate", !current && "text-muted-foreground")}>
            {current ? current.name : sprints.length === 0 ? "No sprints yet" : "No sprint"}
          </span>
        </>
      }
    >
      {(close) => (
        <>
          <PopoverItem label="No sprint" active={!value} onClick={() => (onChange(null), close())} />
          {sprints.map((s) => (
            <PopoverItem key={s.id} label={s.name} active={s.id === value} onClick={() => (onChange(s.id), close())} />
          ))}
        </>
      )}
    </Popover>
  );
}

export function Caret({ open }: { open: boolean }) {
  return <ChevronDown aria-hidden className={cn("size-3.5 text-muted-foreground transition-transform", !open && "-rotate-90")} />;
}
