import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import { ListChecks } from "lucide-react";
import { Popover } from "@/components/Popover";
import {
  errorText,
  getReportSections,
  setReportSections,
  type ReportKind,
  type ReportSection,
} from "@/lib/commands";

/** The sections on offer for a report kind and which are chosen (persisted in Rust). */
export function useReportSections(kind: ReportKind) {
  return useQuery({ queryKey: ["report-sections", kind], queryFn: () => getReportSections(kind) });
}

/** A compact checklist popover: which sections the generated report includes. */
export function ReportSectionsPicker({ kind }: { kind: ReportKind }) {
  const qc = useQueryClient();
  const { data: sections } = useReportSections(kind);
  const key = ["report-sections", kind];
  const save = useMutation({
    mutationFn: (ids: string[]) => setReportSections(kind, ids),
    onSuccess: (next) => qc.setQueryData(key, next),
    onError: (err) => {
      gooeyToast.error("Could not save the report sections", { description: errorText(err) });
      void qc.invalidateQueries({ queryKey: key });
    },
  });

  if (!sections || sections.length === 0) return null;
  const chosen = sections.filter((s) => s.selected);
  const toggle = (id: string) => {
    const ids = sections.filter((s) => (s.id === id ? !s.selected : s.selected)).map((s) => s.id);
    if (ids.length === 0) return; // a report needs at least one section
    qc.setQueryData<ReportSection[]>(key, (old) =>
      old?.map((s) => (s.id === id ? { ...s, selected: !s.selected } : s)),
    );
    save.mutate(ids);
  };
  const groups = [...new Set(sections.map((s) => s.group))];

  return (
    <Popover
      align="end"
      buttonTitle="Choose what goes into this report"
      buttonClassName="dash-control inline-flex items-center gap-1.5 rounded-md border border-border px-2.5 py-1 text-[13px] text-foreground hover:bg-sidebar-accent"
      panelClassName="w-64 rounded-lg border border-border bg-popover p-2 shadow-[0_4px_16px_var(--overlay-shadow)]"
      button={
        <>
          <ListChecks aria-hidden className="size-3.5 text-muted-foreground" />
          Sections
          <span className="text-muted-foreground">
            {chosen.length}/{sections.length}
          </span>
        </>
      }
    >
      {() => (
        <div role="group" aria-label="Report sections" className="flex flex-col gap-2">
          {groups.map((group) => (
            <fieldset key={group} className="flex flex-col gap-0.5">
              <legend className="px-1.5 pb-0.5 text-[11px] font-medium text-muted-foreground">{group}</legend>
              {sections
                .filter((s) => s.group === group)
                .map((s) => (
                  <label
                    key={s.id}
                    className="flex cursor-pointer items-center gap-2.5 rounded-md px-1.5 py-1 text-[13px] text-foreground hover:bg-accent has-[:focus-visible]:bg-accent"
                  >
                    <input
                      type="checkbox"
                      checked={s.selected}
                      disabled={s.selected && chosen.length === 1}
                      onChange={() => toggle(s.id)}
                      className="size-3.5 accent-primary"
                    />
                    {s.label}
                  </label>
                ))}
            </fieldset>
          ))}
        </div>
      )}
    </Popover>
  );
}
