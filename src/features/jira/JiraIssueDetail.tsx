import type { ReactNode } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { gooeyToast } from "goey-toast";
import { Box, User } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Avatar } from "@/components/Avatar";
import { ReadOnlyDescription } from "@/features/drawer/DescriptionEditor";
import { FIELD_ROW, TaskDetailView, type DetailModel } from "@/features/drawer/TaskDetailView";
import { timeAgo } from "@/features/drawer/timeAgo";
import type { JiraChild, JiraDetail, JiraDetailResult } from "@/lib/commands";
import { useJiraIssueDetail } from "@/lib/jiraQueries";
import { safeExternalUrl } from "@/lib/links";
import { JiraCode } from "./JiraCode";

function openExternal(href: string) {
  const url = safeExternalUrl(href);
  if (url) openUrl(url).catch(() => gooeyToast.error("Couldn't open the link"));
  else gooeyToast.error("Blocked unsafe link");
}

const toChild = (s: JiraChild) => ({
  id: s.id,
  identifier: s.identifier,
  title: s.title,
  stateType: s.stateType,
  stateName: s.stateName ?? s.stateType,
  stateColor: s.stateColor,
  priority: 0,
  dueDate: null,
  estimate: null,
  assigneeName: null,
  projectName: null,
  cycleName: null,
  cycleNumber: null,
});

/** A Jira ticket's side of the neutral detail: no `actions`, so every field renders read-only. */
export function jiraDetailModel({ source, detail: d }: JiraDetailResult): DetailModel {
  return {
    id: d.id,
    identifier: d.identifier,
    title: d.title,
    description: d.description ?? "",
    trail: [d.teamKey, d.issueType].filter(Boolean).join(" · "),
    url: d.url,
    branchName: null,
    providerName: "Jira",
    notice: source === "cache" ? { tone: "warning", text: "Showing the last synced copy; Jira couldn't be reached." } : undefined,
    parent: d.parent,
    state: { id: d.stateId, type: d.stateType, name: d.stateName ?? d.stateType, color: d.stateColor },
    statuses: [],
    priority: d.priority,
    assigneeId: d.assigneeId,
    assignees: d.assigneeId && d.assigneeName ? [{ id: d.assigneeId, name: d.assigneeName }] : [],
    dueDate: d.dueDate,
    estimate: null,
    estimateOptions: [],
    cycle: d.cycleName ? { title: "Sprint", currentId: null, currentLabel: d.cycleName, options: [] } : null,
    labels: d.labels,
    labelOptions: [],
    project: null,
    children: d.subtasks.map((s) => ({ child: toChild(s), item: null })),
    hasMoreChildren: false,
    relations: d.relations.map((r) => ({
      type: r.type,
      issue: {
        id: r.relatedId,
        identifier: r.relatedIdentifier ?? "",
        title: r.relatedTitle ?? "",
        stateType: r.relatedStateType ?? undefined,
        stateColor: r.relatedStateColor ?? undefined,
      },
    })),
    hasMoreRelations: false,
    attachments: [],
    attachmentsTruncated: false,
    timeline: [
      { key: "created", event: { kind: "created", id: "created", createdAt: d.createdAt, actorName: d.reporterName ?? "Jira", summary: "created the ticket" } },
      ...d.comments.map((c) => ({
        key: c.id,
        node: (
          <div className="rounded-lg border border-border bg-card px-3.5 py-3">
            <div className="flex items-center gap-2">
              <Avatar name={c.author ?? "Unknown"} size={22} />
              <span className="text-[13px] font-medium text-foreground">{c.author ?? "Unknown"}</span>
              <span className="text-[12px] tabular-nums text-muted-foreground">{timeAgo(c.createdAt)}</span>
            </div>
            <div className="mt-1">
              <ReadOnlyDescription markdown={c.body} onOpenLink={openExternal} />
            </div>
          </div>
        ),
      })),
    ],
    hasMoreActivity: false,
    mentionUsers: [],
    onOpenLink: openExternal,
    allowAttach: false,
    slots: {
      properties: <JiraProperties d={d} />,
    },
  };
}

function JiraProperties({ d }: { d: JiraDetail }) {
  return (
    <>
      <div className={FIELD_ROW} title="Reporter">
        <User className="size-3.5 text-muted-foreground" />
        <span className="truncate">{d.reporterName ?? "No reporter"}</span>
      </div>
      <div className={FIELD_ROW} title="Project">
        <Box className="size-3.5 text-muted-foreground" />
        <span className="truncate">{d.teamKey}</span>
      </div>
    </>
  );
}

/**
 * A Jira ticket in the drawer or a full-page tab: the neutral task detail,
 * view-only (changes happen in Jira). The ticket is fetched live on open, with
 * the cached copy answering when Jira is unreachable.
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
  const model = jiraDetailModel(data);
  // Opening a merge request switches the pane, so the drawer gets out of the way.
  const code = <JiraCode ticketId={id} identifier={model.identifier} onNavigate={mode === "drawer" ? onClose : undefined} />;
  const body = (
    <TaskDetailView
      model={{ ...model, slots: { ...model.slots, sections: code } }}
      mode={mode}
      onClose={onClose}
      docLinks={docLinks}
    />
  );
  return mode === "page" ? <div className="flex h-full w-full flex-col">{body}</div> : body;
}
