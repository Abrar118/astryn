import type { ReactNode } from "react";
import { useSearchParams } from "react-router-dom";
import { openUrl } from "@tauri-apps/plugin-opener";
import { gooeyToast } from "goey-toast";
import { ExternalLink, Maximize2, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { PRIORITIES, StatusIcon } from "@/features/drawer/issueGlyphs";
import { ReadOnlyDescription } from "@/features/drawer/DescriptionEditor";
import { timeAgo } from "@/features/drawer/timeAgo";
import { useJiraIssueDetail } from "@/lib/jiraQueries";
import { safeExternalUrl } from "@/lib/links";
import { useWorkspace } from "@/lib/tabs";
import { cn } from "@/lib/utils";

const RELATION_LABEL: Record<string, string> = {
  blocks: "blocking",
  blocked_by: "blocked by",
  related: "related",
  duplicate: "duplicate",
};

function openExternal(href: string) {
  const url = safeExternalUrl(href);
  if (url) openUrl(url).catch(() => gooeyToast.error("Couldn't open the link"));
  else gooeyToast.error("Blocked unsafe link");
}

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex min-h-8 items-center gap-2">
      <span className="w-20 shrink-0 text-[12px] lowercase text-muted-foreground">{label}</span>
      <div className="min-w-0 flex-1 truncate text-sm text-foreground">{children}</div>
    </div>
  );
}

function Section({ title, count, children }: { title: string; count?: number; children: ReactNode }) {
  return (
    <section className="border-t border-border px-6 py-4">
      <div className="mb-2 flex items-center gap-2">
        <h3 className="text-[13px] font-semibold tracking-tight text-foreground">{title}</h3>
        {count !== undefined && count > 0 && <span className="text-[12px] tabular-nums text-muted-foreground">{count}</span>}
      </div>
      {children}
    </section>
  );
}

/**
 * A Jira ticket, view-only: everything shows, nothing edits (changes happen in
 * Jira). Kept thin so it can later swap to the neutral read-only detail.
 */
export function JiraIssueDetail({
  id,
  mode,
  onClose,
  docLinks,
}: {
  id: string;
  mode: "drawer" | "page";
  onClose: () => void;
  docLinks?: ReactNode;
}) {
  const { data, isError } = useJiraIssueDetail(id);
  const [, setParams] = useSearchParams();
  const { openIssueTab } = useWorkspace();
  const open = (next: string) => setParams({ issue: next });

  if (isError) {
    return (
      <div className="flex h-full flex-col items-start gap-3 p-6">
        <p className="text-sm text-muted-foreground">This ticket couldn't be loaded. Check the Jira connection in Settings.</p>
        <Button variant="ghost" size="sm" onClick={onClose}>
          Close
        </Button>
      </div>
    );
  }
  if (!data) {
    return mode === "page" ? <div className="flex h-full items-center justify-center text-sm text-muted-foreground">Loading…</div> : null;
  }

  const d = data.detail;
  const priority = PRIORITIES.find((p) => p.value === d.priority) ?? PRIORITIES[0];
  return (
    <div className="flex h-full flex-col overflow-hidden">
      <header className="flex items-center gap-2 border-b border-border px-6 py-2.5">
        <span className="min-w-0 truncate text-[13px] text-muted-foreground">
          {d.teamKey} · <span className="font-mono text-xs">{d.identifier}</span>
          {d.issueType && <> · {d.issueType}</>}
        </span>
        <div className="ml-auto flex items-center gap-1">
          <Button variant="ghost" size="sm" onClick={() => openExternal(d.url)}>
            <ExternalLink /> Open in Jira
          </Button>
          {mode === "drawer" && (
            <Button variant="ghost" size="icon-sm" aria-label="Open as a tab" title="Open as a tab" onClick={() => (openIssueTab(id), onClose())}>
              <Maximize2 />
            </Button>
          )}
          <Button variant="ghost" size="icon-sm" aria-label="Close" onClick={onClose}>
            <X />
          </Button>
        </div>
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto pb-16">
        <div className="px-6 pb-4 pt-5">
          {d.parent && (
            <button type="button" onClick={() => open(d.parent!.id)} className="lt-focus mb-2 flex cursor-pointer items-center gap-1.5 rounded-sm text-[13px] text-muted-foreground hover:text-foreground">
              Child of <span className="font-mono text-xs">{d.parent.identifier}</span> {d.parent.title}
            </button>
          )}
          <h2 className="text-[20px] font-semibold leading-snug tracking-tight text-foreground">{d.title}</h2>
          {data.source === "cache" && (
            <p className="mt-1 text-[12px] text-muted-foreground">Showing the last synced copy; Jira couldn't be reached.</p>
          )}
          <div className="mt-3 grid grid-cols-1 gap-x-8 gap-y-0.5 sm:grid-cols-2">
            <Field label="Status">
              <span className="inline-flex items-center gap-2">
                <StatusIcon type={d.stateType} color={d.stateColor} />
                {d.stateName}
              </span>
            </Field>
            <Field label="Assignee">{d.assigneeName ?? <span className="text-muted-foreground">Unassigned</span>}</Field>
            <Field label="Reporter">{d.reporterName ?? <span className="text-muted-foreground">None</span>}</Field>
            <Field label="Priority">
              <span className="inline-flex items-center gap-2">
                <span className="size-2.5 rounded-full" style={{ backgroundColor: priority.color }} />
                {priority.label}
              </span>
            </Field>
            <Field label="Due">{d.dueDate ?? <span className="text-muted-foreground">No due date</span>}</Field>
            <Field label="Sprint">{d.cycleName ?? <span className="text-muted-foreground">None</span>}</Field>
            <Field label="Labels">
              {d.labels.length > 0 ? (
                d.labels.map((l) => l.name).join(", ")
              ) : (
                <span className="text-muted-foreground">None</span>
              )}
            </Field>
          </div>
        </div>
        <section className="border-t border-border px-6 py-4">
          <h3 className="mb-2 text-[13px] font-semibold tracking-tight text-foreground">Description</h3>
          {d.description?.trim() ? (
            <ReadOnlyDescription markdown={d.description} onOpenLink={openExternal} />
          ) : (
            <p className="text-sm text-muted-foreground">No description.</p>
          )}
        </section>
        {d.subtasks.length > 0 && (
          <Section title="Subtasks" count={d.subtasks.length}>
            <ul className="flex flex-col">
              {d.subtasks.map((s) => (
                <li key={s.id}>
                  <button type="button" onClick={() => open(s.id)} className="lt-focus flex w-full cursor-pointer items-center gap-2 rounded-md px-1 py-1 text-left text-sm hover:bg-accent/50">
                    <StatusIcon type={s.stateType} color={s.stateColor} />
                    <span className="font-mono text-[12px] text-muted-foreground">{s.identifier}</span>
                    <span className={cn("truncate", s.stateType === "completed" && "text-muted-foreground line-through")}>{s.title}</span>
                  </button>
                </li>
              ))}
            </ul>
          </Section>
        )}
        {d.relations.length > 0 && (
          <Section title="Linked issues" count={d.relations.length}>
            <ul className="flex flex-col">
              {d.relations.map((r) => (
                <li key={`${r.type}-${r.relatedId}`}>
                  <button type="button" onClick={() => open(r.relatedId)} className="lt-focus flex w-full cursor-pointer items-center gap-2 rounded-md px-1 py-1 text-left text-sm hover:bg-accent/50">
                    <span className="w-20 shrink-0 text-[12px] text-muted-foreground">{RELATION_LABEL[r.type] ?? r.type}</span>
                    <span className="font-mono text-[12px] text-muted-foreground">{r.relatedIdentifier}</span>
                    <span className="truncate">{r.relatedTitle}</span>
                  </button>
                </li>
              ))}
            </ul>
          </Section>
        )}
        {docLinks && <div className="border-t border-border px-6 py-4">{docLinks}</div>}
        <Section title="Comments" count={d.comments.length}>
          {d.comments.length === 0 ? (
            <p className="text-sm text-muted-foreground">No comments.</p>
          ) : (
            <ul className="flex flex-col gap-4">
              {d.comments.map((c) => (
                <li key={c.id}>
                  <p className="mb-1 text-[12px] text-muted-foreground">
                    <span className="font-medium text-foreground">{c.author ?? "Unknown"}</span> · {timeAgo(c.createdAt)}
                  </p>
                  <ReadOnlyDescription markdown={c.body} onOpenLink={openExternal} />
                </li>
              ))}
            </ul>
          )}
        </Section>
        <p className="px-6 pt-2 text-[12px] text-muted-foreground">
          Created {timeAgo(d.createdAt)} · Updated {timeAgo(d.updatedAt)}
        </p>
      </div>
    </div>
  );
}
