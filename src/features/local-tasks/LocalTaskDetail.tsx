import { useState, type ReactNode } from "react";
import { useSearchParams } from "react-router-dom";
import { openUrl } from "@tauri-apps/plugin-opener";
import { gooeyToast } from "goey-toast";
import { Box, MoreHorizontal, Plus, X } from "lucide-react";
import { Avatar } from "@/components/Avatar";
import { Button } from "@/components/ui/button";
import { DatePicker } from "@/components/DatePicker";
import { Popover, PopoverItem } from "@/components/Popover";
import { StatusIcon } from "@/features/drawer/issueGlyphs";
import { ReadOnlyDescription } from "@/features/drawer/DescriptionEditor";
import { AuthorActionsMenu } from "@/features/drawer/comments/CommentCard";
import { CommentComposer } from "@/features/drawer/comments/CommentComposer";
import {
  DrawerSection,
  FIELD_ROW,
  ICON_BUTTON,
  RailField,
  TaskDetailView,
  type DetailActions,
  type DetailModel,
} from "@/features/drawer/TaskDetailView";
import { timeAgo } from "@/features/drawer/timeAgo";
import {
  useAddChecklistItem,
  useAddLocalAttachment,
  useAddLocalComment,
  useCreateLocalLabel,
  useCreateLocalRelation,
  useDeleteChecklistItem,
  useDeleteLocalAttachment,
  useDeleteLocalComment,
  useDeleteLocalRelation,
  useLocalTaskDetail,
  useLocalTasks,
  useLocalTree,
  useUpdateChecklistItem,
  useUpdateLocalComment,
} from "@/lib/localTaskQueries";
import { useDeleteTask, useUpdateTask } from "@/lib/taskQueries";
import type { DetailChild, LocalTask, LocalTaskDetail as Detail, LocalComment as LocalCommentRow } from "@/lib/commands";
import { LOCAL_ME } from "@/lib/tracker";
import { safeExternalUrl } from "@/lib/links";
import { cn } from "@/lib/utils";
import { STATUS_COLORS } from "./WorkflowDialog";
import { QuickAdd } from "./QuickAdd";

const RELATION_LABEL: Record<string, string> = { blocks: "blocking", blocked_by: "blocked by", related: "related" };
const ESTIMATES = [0, 0.5, 1, 2, 3, 5, 8, 13, 21];

function openExternal(href: string) {
  const url = safeExternalUrl(href);
  if (url) openUrl(url).catch(() => gooeyToast.error("Couldn't open the link"));
  else gooeyToast.error("Blocked unsafe link");
}

const toChild = (t: LocalTask): DetailChild => ({
  id: t.id,
  identifier: t.identifier,
  title: t.title,
  stateType: t.stateType,
  stateName: t.stateName ?? t.stateType,
  stateColor: t.stateColor,
  priority: t.priority,
  dueDate: t.dueDate,
  estimate: t.estimate,
  assigneeName: t.assigneeName,
  projectName: t.projectName,
  cycleName: t.cycleName,
  cycleNumber: t.cycleNumber,
});

/** Local-only: the task's checklist, as a main-column section. */
function Checklist({ d }: { d: Detail }) {
  const add = useAddChecklistItem();
  const update = useUpdateChecklistItem();
  const remove = useDeleteChecklistItem();
  const [body, setBody] = useState("");
  const done = d.checklist.filter((c) => c.done).length;
  return (
    <DrawerSection title="Checklist" meta={d.checklist.length > 0 ? `${done}/${d.checklist.length}` : undefined}>
      {d.checklist.length > 0 && (
        <div className="mb-2 h-1 overflow-hidden rounded-full bg-muted" aria-label={`${done} of ${d.checklist.length} done`}>
          <div className="h-full rounded-full bg-muted-foreground" style={{ width: `${(done / d.checklist.length) * 100}%` }} />
        </div>
      )}
      <ul className="flex flex-col">
        {d.checklist.map((c) => (
          <li key={c.id} className="group flex items-center gap-2 rounded-md px-1 py-1 hover:bg-accent/50">
            <input
              type="checkbox"
              checked={c.done}
              aria-label={c.body}
              onChange={(e) => update.mutate({ id: c.id, done: e.target.checked })}
              className="lt-focus size-4 cursor-pointer accent-foreground"
            />
            <span className={cn("flex-1 text-sm", c.done && "text-muted-foreground line-through")}>{c.body}</span>
            <button
              type="button"
              aria-label={`Delete ${c.body}`}
              onClick={() => remove.mutate(c.id)}
              className="rounded p-1 text-muted-foreground opacity-0 hover:text-destructive focus-visible:opacity-100 lt-focus group-hover:opacity-100"
            >
              <X className="size-3.5" />
            </button>
          </li>
        ))}
      </ul>
      <form
        className="mt-1 flex items-center gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          if (body.trim()) add.mutate({ taskId: d.id, body: body.trim() }, { onSuccess: () => setBody("") });
        }}
      >
        <Plus className="size-3.5 shrink-0 text-muted-foreground" />
        <input
          value={body}
          onChange={(e) => setBody(e.target.value)}
          aria-label="New checklist item"
          placeholder="Add an item"
          className="h-7 flex-1 rounded-md border border-transparent bg-transparent px-1 text-sm outline-none placeholder:text-muted-foreground focus:border-input"
        />
      </form>
    </DrawerSection>
  );
}

/** The "+" beside the relations legend: pick a kind and a task to link. */
function AddDependency({ d }: { d: Detail }) {
  const { data: all } = useLocalTasks({});
  const create = useCreateLocalRelation();
  const [query, setQuery] = useState("");
  const [kind, setKind] = useState<"blocks" | "related" | "blocked_by">("blocks");
  const q = query.trim().toLowerCase();
  const candidates = (all ?? [])
    .filter((t) => t.id !== d.id && (!q || t.title.toLowerCase().includes(q) || t.identifier.toLowerCase().includes(q)))
    .slice(0, 8);
  const link = (otherId: string) =>
    kind === "blocked_by"
      ? create.mutate({ taskId: otherId, relatedId: d.id, kind: "blocks" })
      : create.mutate({ taskId: d.id, relatedId: otherId, kind });

  return (
    <Popover
      align="end"
      buttonTitle="Add dependency"
      buttonClassName={`${ICON_BUTTON} size-6`}
      button={<Plus className="size-3.5" />}
      panelClassName="w-80 rounded-md border border-border bg-popover p-2 lt-overlay"
    >
      {(close) => (
        <>
          <div role="radiogroup" aria-label="Dependency type" className="lt-band mb-2 -ml-1">
            {(["blocks", "blocked_by", "related"] as const).map((k) => (
              <button
                key={k}
                type="button"
                role="radio"
                aria-checked={kind === k}
                onClick={() => setKind(k)}
                className="lt-band-key lt-focus"
              >
                <span aria-hidden className="lt-band-lamp" />
                {RELATION_LABEL[k]}
              </button>
            ))}
          </div>
          <input
            autoFocus
            aria-label="Find a task"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Find a task…"
            className="mb-1 w-full rounded-md border border-input bg-transparent px-2 py-1.5 text-sm outline-none placeholder:text-muted-foreground focus:border-ring"
          />
          {candidates.map((t) => (
            <PopoverItem
              key={t.id}
              icon={<StatusIcon type={t.stateType} color={t.stateColor} />}
              label={
                <span className="flex min-w-0 items-center gap-2">
                  <span className="font-mono text-[12px] text-muted-foreground">{t.identifier}</span>
                  <span className="truncate">{t.title}</span>
                </span>
              }
              onClick={() => (link(t.id), setQuery(""), close())}
            />
          ))}
          {candidates.length === 0 && <p className="px-2 py-1.5 text-[12px] text-muted-foreground">No matching tasks.</p>}
        </>
      )}
    </Popover>
  );
}

/** The "paste a link" row under Resources. */
function AddLink({ taskId }: { taskId: string }) {
  const add = useAddLocalAttachment();
  const [url, setUrl] = useState("");
  return (
    <form
      className="mt-1 flex items-center gap-2"
      onSubmit={(e) => {
        e.preventDefault();
        if (url.trim()) add.mutate({ taskId, url: url.trim() }, { onSuccess: () => setUrl("") });
      }}
    >
      <Plus className="size-3.5 shrink-0 text-muted-foreground" />
      <input
        value={url}
        onChange={(e) => setUrl(e.target.value)}
        aria-label="Link URL"
        placeholder="Paste a link and press Enter"
        className="h-7 flex-1 rounded-md border border-transparent bg-transparent px-1 text-sm outline-none placeholder:text-muted-foreground focus:border-input"
      />
    </form>
  );
}

/** A comment card in the same faceplate as Linear's, with edit and delete. */
function LocalComment({ c }: { c: LocalCommentRow }) {
  const update = useUpdateLocalComment();
  const remove = useDeleteLocalComment();
  const [editing, setEditing] = useState(false);
  return (
    <div className="group rounded-lg border border-border bg-card px-3.5 py-3">
      <div className="flex items-center gap-2">
        <Avatar name="You" size={22} />
        <span className="text-[13px] font-medium text-foreground">You</span>
        <span className="text-[12px] tabular-nums text-muted-foreground">
          {timeAgo(c.createdAt)}
          {c.updatedAt !== c.createdAt ? " (edited)" : ""}
        </span>
        {!editing && (
          <div className="ml-auto opacity-0 transition-opacity group-focus-within:opacity-100 group-hover:opacity-100">
            <Popover
              align="end"
              buttonTitle="Comment actions"
              buttonClassName="dash-control flex size-6 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
              button={<MoreHorizontal className="size-4" />}
              panelClassName="issues-overlay w-40 rounded-lg border border-border bg-popover p-1"
            >
              {(close) => <AuthorActionsMenu close={close} onEdit={() => setEditing(true)} onDelete={() => remove.mutate(c.id)} />}
            </Popover>
          </div>
        )}
      </div>
      <div className="mt-1">
        {editing ? (
          <CommentComposer
            variant="edit"
            initialMarkdown={c.body}
            submitting={update.isPending}
            onOpenLink={openExternal}
            onCancel={() => setEditing(false)}
            onSubmit={(body) => update.mutate({ id: c.id, body }, { onSuccess: () => setEditing(false) })}
          />
        ) : (
          <ReadOnlyDescription markdown={c.body} onOpenLink={openExternal} />
        )}
      </div>
    </div>
  );
}

/** A local task's side of the neutral detail: its data and mutations, shaped for `TaskDetailView`. */
function useLocalDetailModel(d: Detail, onClose: () => void): DetailModel {
  const { data: tree } = useLocalTree();
  const update = useUpdateTask();
  const del = useDeleteTask();
  const addComment = useAddLocalComment();
  const removeAttachment = useDeleteLocalAttachment();
  const removeRelation = useDeleteLocalRelation();
  const createLabel = useCreateLocalLabel();
  const [, setParams] = useSearchParams();

  const space = tree?.spaces.find((s) => s.id === d.spaceId);
  const sprints = tree?.sprints.filter((s) => s.spaceId === d.spaceId) ?? [];
  const labelOptions = tree?.labels ?? [];
  const subtasks = d.subtasks.length;

  const actions: DetailActions = {
    patch: (patch) => update.mutate({ id: d.id, patch }),
    saveDescription: async (markdown) => {
      await update.mutateAsync({ id: d.id, patch: { description: markdown }, silent: true });
    },
    remove: () => del.mutate(d.id, { onSuccess: () => (setParams({}), onClose()) }),
    removeConfirm: subtasks > 0 ? `Confirm delete with ${subtasks} subtask${subtasks === 1 ? "" : "s"}` : "Confirm delete",
    createLabel: async (name) =>
      (await createLabel.mutateAsync({ name, color: STATUS_COLORS[labelOptions.length % STATUS_COLORS.length] })).id,
    removeAttachment: (id) => removeAttachment.mutate(id),
    removeRelation: (r) => removeRelation.mutate({ taskId: d.id, relatedId: r.issue.id, kind: r.type }),
    comment: {
      submitting: addComment.isPending,
      submit: (body, done) => addComment.mutate({ taskId: d.id, body }, { onSuccess: done }),
    },
  };

  return {
    id: d.id,
    identifier: d.identifier,
    title: d.title,
    description: d.description ?? "",
    trail: space?.name ?? "Local",
    url: null,
    branchName: null,
    providerName: "Local",
    parent: d.parent,
    state: { id: d.stateId, type: d.stateType, name: d.stateName ?? d.stateType, color: d.stateColor },
    statuses: d.statuses.map((s) => ({ id: s.id, name: s.name, type: s.category, color: s.color })),
    priority: d.priority,
    assigneeId: d.assigneeId,
    assignees: [{ id: LOCAL_ME, name: "Me" }],
    dueDate: d.dueDate,
    estimate: d.estimate,
    estimateOptions: ESTIMATES,
    cycle: {
      title: "Sprint",
      currentId: d.sprintId,
      currentLabel: sprints.find((s) => s.id === d.sprintId)?.name ?? null,
      options: sprints.map((s) => ({ id: s.id, label: s.name })),
    },
    labels: d.labels,
    labelOptions,
    project: null,
    children: d.subtasks.map((s) => ({ child: toChild(s), item: s })),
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
    attachments: d.attachments.map((a) => ({
      id: a.id,
      title: a.title,
      subtitle: null,
      url: a.url,
      sourceType: null,
      createdAt: a.createdAt,
      body: null,
    })),
    attachmentsTruncated: false,
    timeline: [
      { key: "created", event: { kind: "created", id: "created", createdAt: d.createdAt, actorName: "You", summary: "created the task" } },
      ...d.comments.map((c) => ({ key: c.id, node: <LocalComment c={c} /> })),
    ],
    hasMoreActivity: false,
    mentionUsers: [],
    onOpenLink: openExternal,
    allowAttach: false,
    actions,
    slots: {
      properties: (
        <>
          <DatePicker
            title="Start date"
            value={d.startDate}
            placeholder="No start date"
            onChange={(startDate) => actions.patch({ startDate })}
            triggerClassName={FIELD_ROW}
          />
          <RailField
            title="List"
            icon={<Box className="size-3.5 text-muted-foreground" />}
            label={`${space?.name ?? "Local"} / ${d.listName}`}
            disabled
            menu={() => null}
          />
        </>
      ),
      sections: <Checklist d={d} />,
      addChild: <QuickAdd base={{ listId: d.teamId ?? "", parentId: d.id }} label="Add sub-issue" className="px-1" />,
      resourcesAdd: <AddLink taskId={d.id} />,
      relationsAction: <AddDependency d={d} />,
    },
  };
}

function LocalBody({ d, mode, onClose, docLinks }: { d: Detail; mode: "drawer" | "page"; onClose: () => void; docLinks?: ReactNode }) {
  const model = useLocalDetailModel(d, onClose);
  const body = <TaskDetailView model={model} mode={mode} onClose={onClose} docLinks={docLinks} />;
  return mode === "page" ? <div className="flex h-full w-full flex-col">{body}</div> : body;
}

/** A local task's body, in the drawer or a full-page tab: the same detail as a Linear issue. */
export function LocalTaskDetail({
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
  const { data: d, isError } = useLocalTaskDetail(id);

  if (isError) {
    return (
      <div className="flex h-full flex-col items-start gap-3 p-6">
        <p className="text-sm text-muted-foreground">This task no longer exists, or Local tasks is turned off.</p>
        <Button variant="ghost" size="sm" onClick={onClose}>
          Close
        </Button>
      </div>
    );
  }
  if (!d) {
    return mode === "page" ? <div className="flex h-full items-center justify-center text-sm text-muted-foreground">Loading…</div> : null;
  }
  return <LocalBody d={d} mode={mode} onClose={onClose} docLinks={docLinks} />;
}
