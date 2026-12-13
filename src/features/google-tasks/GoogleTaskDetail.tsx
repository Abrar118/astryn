import type { ReactNode } from "react";
import { useSearchParams } from "react-router-dom";
import { openUrl } from "@tauri-apps/plugin-opener";
import { gooeyToast } from "goey-toast";
import { Button } from "@/components/ui/button";
import { TaskDetailView, type DetailActions, type DetailModel } from "@/features/drawer/TaskDetailView";
import { QuickAdd } from "@/features/local-tasks/QuickAdd";
import { useGoogleTaskDetail } from "@/lib/googleQueries";
import { useDeleteTask, useUpdateTask } from "@/lib/taskQueries";
import type { DetailChild, GoogleTask, GoogleTaskDetail as Detail } from "@/lib/commands";
import { safeExternalUrl } from "@/lib/links";

function openExternal(href: string) {
  const url = safeExternalUrl(href);
  if (url) openUrl(url).catch(() => gooeyToast.error("Couldn't open the link"));
  else gooeyToast.error("Blocked unsafe link");
}

const toChild = (t: GoogleTask): DetailChild => ({
  id: t.id,
  identifier: t.identifier,
  title: t.title,
  stateType: t.stateType,
  stateName: t.stateName ?? t.stateType,
  stateColor: t.stateColor,
  priority: 0,
  dueDate: t.dueDate,
  estimate: null,
  assigneeName: null,
  projectName: null,
  cycleName: null,
  cycleNumber: null,
});

/** A Google task's side of the neutral detail: only what Google Tasks has (status, due date, notes, sub-tasks). */
function useGoogleDetailModel(d: Detail, onClose: () => void): DetailModel {
  const update = useUpdateTask();
  const del = useDeleteTask();
  const [, setParams] = useSearchParams();
  const subtasks = d.subtasks.length;

  const actions: DetailActions = {
    patch: (patch) => update.mutate({ id: d.id, patch }),
    saveDescription: async (markdown) => {
      await update.mutateAsync({ id: d.id, patch: { description: markdown }, silent: true });
    },
    remove: () => del.mutate(d.id, { onSuccess: () => (setParams({}), onClose()) }),
    removeConfirm: subtasks > 0 ? `Confirm delete with ${subtasks} subtask${subtasks === 1 ? "" : "s"}` : "Confirm delete",
  };

  return {
    id: d.id,
    identifier: d.identifier,
    title: d.title,
    description: d.description ?? "",
    trail: `Google Tasks / ${d.listName}`,
    url: d.url || null,
    branchName: null,
    providerName: "Google Tasks",
    parent: d.parent,
    state: { id: d.stateId, type: d.stateType, name: d.stateName ?? d.stateType, color: d.stateColor },
    statuses: d.statuses,
    priority: 0,
    assigneeId: null,
    assignees: [],
    dueDate: d.dueDate,
    estimate: null,
    estimateOptions: [],
    cycle: null,
    labels: [],
    labelOptions: [],
    project: null,
    children: d.subtasks.map((s) => ({ child: toChild(s), item: s })),
    hasMoreChildren: false,
    relations: [],
    hasMoreRelations: false,
    attachments: [],
    attachmentsTruncated: false,
    timeline: [],
    hasMoreActivity: false,
    mentionUsers: [],
    onOpenLink: openExternal,
    allowAttach: false,
    plain: true,
    actions,
    slots: {
      // Google nests one level: a sub-task can't have sub-tasks of its own.
      addChild: d.parentId ? undefined : <QuickAdd base={{ listId: d.teamId ?? "", parentId: d.id }} label="Add sub-task" className="px-1" />,
    },
  };
}

function GoogleBody({ d, mode, onClose, docLinks }: { d: Detail; mode: "drawer" | "page"; onClose: () => void; docLinks?: ReactNode }) {
  const model = useGoogleDetailModel(d, onClose);
  const body = <TaskDetailView model={model} mode={mode} onClose={onClose} docLinks={docLinks} />;
  return mode === "page" ? <div className="flex h-full w-full flex-col">{body}</div> : body;
}

/** A Google task's body, in the drawer or a full-page tab. */
export function GoogleTaskDetail({
  id,
  mode,
  onClose,
  docLinks,
}: {
  id: string;
  mode: "drawer" | "page";
  onClose: () => void;
  /** App-owned F9 doc links (built by `TaskDetail`), placed after Resources. */
  docLinks?: ReactNode;
}) {
  const { data: d, isError } = useGoogleTaskDetail(id);

  if (isError) {
    return (
      <div className="flex h-full flex-col items-start gap-3 p-6">
        <p className="text-sm text-muted-foreground">This task no longer exists, or Google Tasks is turned off.</p>
        <Button variant="ghost" size="sm" onClick={onClose}>
          Close
        </Button>
      </div>
    );
  }
  if (!d) {
    return mode === "page" ? <div className="flex h-full items-center justify-center text-sm text-muted-foreground">Loading…</div> : null;
  }
  return <GoogleBody d={d} mode={mode} onClose={onClose} docLinks={docLinks} />;
}
