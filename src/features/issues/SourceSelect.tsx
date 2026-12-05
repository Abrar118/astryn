import { ChevronDown, Layers } from "lucide-react";
import { Popover, PopoverItem } from "@/components/Popover";
import { MODULES } from "@/lib/modules";
import type { TrackerId } from "@/lib/tracker";
import type { Source } from "./viewConfig";

/** Which tracker the page lists: every active one, or a single one (name and icon from the module registry). */
export function SourceSelect({
  value,
  trackers,
  onChange,
  triggerClassName,
}: {
  value: Source;
  trackers: TrackerId[];
  onChange: (source: Source) => void;
  triggerClassName: string;
}) {
  const Current = value === "all" ? Layers : MODULES[value].icon;
  return (
    <Popover
      align="start"
      buttonTitle="Source"
      buttonClassName={triggerClassName}
      panelClassName="w-48 rounded-md border border-border bg-popover p-1 shadow-[0_4px_16px_var(--overlay-shadow)]"
      button={
        <>
          <Current className="size-3.5 text-muted-foreground" />
          <span className="max-w-[10rem] truncate">{value === "all" ? "All sources" : MODULES[value].name}</span>
          <ChevronDown className="size-3.5 text-muted-foreground" />
        </>
      }
    >
      {(close) => (
        <>
          <PopoverItem icon={<Layers className="size-3.5" />} label="All sources" active={value === "all"} onClick={() => (onChange("all"), close())} />
          {trackers.map((t) => {
            const Icon = MODULES[t].icon;
            return (
              <PopoverItem
                key={t}
                icon={<Icon className="size-3.5" />}
                label={MODULES[t].name}
                active={value === t}
                onClick={() => (onChange(t), close())}
              />
            );
          })}
        </>
      )}
    </Popover>
  );
}
