import { useCallback, useMemo, useState, type ReactNode } from "react";
import { useSearchParams } from "react-router-dom";
import { useQueryClient } from "@tanstack/react-query";
import { openUrl } from "@tauri-apps/plugin-opener";
import { safeExternalUrl } from "@/lib/links";
import { gooeyToast } from "goey-toast";
import { Loader2, Paperclip } from "lucide-react";
import { attachDocumentsToIssue } from "./attachUpload";
import {
  useCreateComment,
  useCreateLabel,
  useCycles,
  useDeleteAttachment,
  useFilterOptions,
  useIssues,
  useLabels,
  useUpdateAttachment,
  useUsers,
} from "@/lib/queries";
import { useDeleteTask, useUpdateTask } from "@/lib/taskQueries";
import { Button } from "@/components/ui/button";
import type { IssueDetailResult, LiveDetail } from "@/lib/commands";
import { pickLabelColor } from "./labelColors";
import { buildActivity, mergeActivityTimeline } from "./drawerActivity";
import { buildCommentThreads } from "./comments/commentThreads";
import { CommentThread } from "./comments/CommentThread";
import type { MentionResolver } from "./markdownComponents";
import { TaskDetailView, type DetailActions, type DetailModel } from "./TaskDetailView";

const ESTIMATES = [0, 1, 2, 3, 5, 8];

/** Linear's side of the neutral detail: the live (or cached) issue, shaped for `TaskDetailView`. */
function useLinearDetailModel(id: string, result: IssueDetailResult, onClose: () => void): DetailModel {
  const [, setParams] = useSearchParams();
  const update = useUpdateTask();
  const del = useDeleteTask();
  const createComment = useCreateComment();
  const createLabel = useCreateLabel();
  const updateAttachment = useUpdateAttachment();
  const deleteAttachment = useDeleteAttachment();
  const users = useUsers();
  const { data: labels } = useLabels();
  const { data: cycles } = useCycles();
  const { data: filterOpts } = useFilterOptions();
  const { data: issues } = useIssues({});
  const qc = useQueryClient();
  const [attaching, setAttaching] = useState(false);

  const live = result.source === "live" ? (result.detail as LiveDetail) : null;
  const editable = result.source === "live";
  const d = result.detail;

  // Fields shared by all branches (CalendarIssue | Issue | LiveDetail).
  const url = "url" in d ? d.url : null;
  const projectName = "projectName" in d ? d.projectName : null;
  const cycleName = "cycleName" in d ? d.cycleName : null;
  const cycleNumber = "cycleNumber" in d ? d.cycleNumber : null;

  const openIssue = useCallback((next: string) => setParams({ issue: next }), [setParams]);

  // Map identifier -> cached issue so Linear issue links/mentions resolve: they
  // open the in-app drawer (and render as highlighted pills); every other link
  // opens in the system browser (never the webview).
  const issueByIdent = useMemo(
    () => new Map((issues ?? []).map((i) => [i.identifier.toUpperCase(), i])),
    [issues],
  );
  const issuesById = useMemo(() => new Map((issues ?? []).map((i) => [i.id, i])), [issues]);

  const handleLink = useCallback(
    (href: string) => {
      const m = href.match(/\/issue\/([A-Za-z0-9]+-\d+)/);
      const target = m ? issueByIdent.get(m[1].toUpperCase()) : undefined;
      if (target) return openIssue(target.id);
      const external = safeExternalUrl(href);
      if (external) openUrl(external).catch(() => gooeyToast.error("Couldn't open the link"));
      else gooeyToast.error("Blocked unsafe link");
    },
    [issueByIdent, openIssue],
  );

  const resolveMention = useCallback<MentionResolver>(
    (identifier) => {
      const i = issueByIdent.get(identifier.toUpperCase());
      return i ? { identifier: i.identifier, title: i.title, stateType: i.stateType, stateColor: i.stateColor, stateName: i.stateName, projectName: i.projectName, priority: i.priority, assigneeName: i.assigneeName } : undefined;
    },
    [issueByIdent],
  );

  const timeline = useMemo(
    () =>
      live
        ? mergeActivityTimeline(
            buildActivity({ createdAt: live.createdAt, creatorName: live.creatorName, history: live.history }),
            buildCommentThreads(live.comments),
          )
        : [],
    [live],
  );

  const teamCycles = useMemo(
    () => (cycles ?? []).filter((c) => c.teamId === d.teamId).sort((a, b) => (b.number ?? 0) - (a.number ?? 0)),
    [cycles, d.teamId],
  );

  const attachDocuments = async () => {
    if (attaching) return;
    setAttaching(true);
    try {
      await attachDocumentsToIssue(id, qc);
    } finally {
      setAttaching(false);
    }
  };

  const actions: DetailActions | undefined = editable
    ? {
        patch: (patch) => update.mutate({ id, patch }),
        saveDescription: async (markdown) => {
          await update.mutateAsync({ id, patch: { description: markdown === "" ? null : markdown }, silent: true });
        },
        remove: () => del.mutate(id, { onSuccess: onClose }),
        createLabel: async (name) =>
          (await createLabel.mutateAsync({ name, teamId: d.teamId, color: pickLabelColor(labels ?? []) })).id,
        renameAttachment: (attachmentId, title) => updateAttachment.mutate({ issueId: id, id: attachmentId, title }),
        removeAttachment: (attachmentId) => deleteAttachment.mutate({ issueId: id, id: attachmentId }),
        comment: {
          submitting: createComment.isPending,
          submit: (body, done) => createComment.mutate({ issueId: id, body }, { onSuccess: done }),
        },
      }
    : undefined;

  const stateType = d.stateType;
  return {
    id,
    identifier: d.identifier,
    title: d.title,
    description: "description" in d ? d.description ?? "" : "",
    trail: projectName ?? d.teamKey ?? "Issue",
    url: url || null,
    branchName: "branchName" in d ? d.branchName : null,
    providerName: "Linear",
    notice:
      result.source === "live"
        ? undefined
        : { tone: result.source === "preview" ? "off" : "warning", text: result.source === "preview" ? "Loading…" : "Offline: showing cached data. Editing is disabled." },
    parent: live?.parent ?? null,
    state: {
      id: live?.stateId ?? null,
      type: stateType,
      name: "stateName" in d ? d.stateName ?? stateType : stateType,
      color: "stateColor" in d ? d.stateColor : "var(--muted-foreground)",
    },
    statuses: live?.teamStates ?? [],
    priority: d.priority,
    assigneeId: d.assigneeId ?? null,
    assignees: users.data ?? [],
    dueDate: d.dueDate,
    estimate: "estimate" in d ? d.estimate : null,
    estimateOptions: ESTIMATES,
    cycle: {
      title: "Cycle",
      currentId: live?.cycle?.id ?? null,
      currentLabel: cycleName ?? (cycleNumber != null ? `Cycle ${cycleNumber}` : null),
      options: teamCycles.map((c) => ({ id: c.id, label: c.name ?? `Cycle ${c.number ?? "?"}` })),
    },
    labels: live?.labels ?? [],
    labelOptions: labels ?? [],
    project: {
      id: d.projectId,
      name: projectName,
      options: (filterOpts?.projects ?? []).map((p) => ({ id: p.id, label: p.name })),
    },
    children: (live?.children ?? []).map((child) => ({ child, item: issuesById.get(child.id) ?? null })),
    hasMoreChildren: live?.hasMoreChildren ?? false,
    relations: live?.relations ?? [],
    hasMoreRelations: live?.hasMoreRelations ?? false,
    attachments: live?.attachments ?? [],
    attachmentsTruncated: live?.attachmentsTruncated ?? false,
    timeline: timeline.map((entry) =>
      entry.kind === "event"
        ? { key: entry.key, event: entry.event }
        : { key: entry.key, node: <CommentThread thread={entry.thread} issueId={id} onOpenLink={handleLink} resolveMention={resolveMention} /> },
    ),
    hasMoreActivity: !!live && (live.hasMoreHistory || live.hasMoreComments),
    mentionUsers: users.data ?? [],
    resolveMention,
    onOpenLink: handleLink,
    allowAttach: true,
    actions,
    slots: {
      resourcesAside: editable ? (
        <Button
          type="button"
          variant="ghost"
          size="xs"
          className="text-muted-foreground"
          onClick={attachDocuments}
          disabled={attaching}
          aria-label={attaching ? "Attaching…" : "Attach document…"}
        >
          {attaching ? <Loader2 className="animate-spin" /> : <Paperclip />}
          {attaching ? "Attaching…" : "Attach"}
        </Button>
      ) : undefined,
    },
  };
}

/** A Linear issue's detail (drawer or full page): its model fed to the shared task detail. */
export function IssueDetail({
  id,
  result,
  mode,
  onClose,
  docLinks,
}: {
  id: string;
  result: IssueDetailResult;
  mode: "drawer" | "page";
  onClose: () => void;
  /** App-owned F9 doc links (built by `TaskDetail`), placed after Resources. */
  docLinks?: ReactNode;
}) {
  const model = useLinearDetailModel(id, result, onClose);
  return <TaskDetailView model={model} mode={mode} onClose={onClose} docLinks={docLinks} />;
}
