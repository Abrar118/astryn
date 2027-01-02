export const APPROVAL_KIND_LABELS: Record<string, string> = {
  create_local_task: "Create local task",
  update_local_task: "Edit local task",
  delete_local_task: "Delete local task",
  add_local_checklist_item: "Add checklist item",
  update_local_checklist_item: "Edit checklist item",
  add_local_comment: "Comment on local task",
  propose_memory: "Save memory",
  create_calendar_event: "Create calendar event",
  add_jira_comment: "Comment on Jira",
  move_jira_issue: "Move Jira issue",
  reschedule_task: "Reschedule task",
  create_task: "Create task",
  edit_task: "Edit task",
  delete_task_item: "Delete task",
  comment_on_linear_issue: "Comment on Linear",
  set_reminder: "Set reminder",
  complete_reminder: "Complete reminder",
  reopen_reminder: "Reopen reminder",
  delete_reminder: "Delete reminder",
  start_coding_session: "Start coding session",
  open_pull_request: "Open pull request",
  save_knowledge_page: "Save knowledge page",
  save_skill: "Save skill",
  add_container_package: "Add container package",
  send_mail: "Send email",
  reply_mail: "Reply to email",
  archive_mail: "Archive mail",
};

export function approvalKindLabel(kind: string): string {
  return (
    APPROVAL_KIND_LABELS[kind] ??
    (kind.replace(/[_-]+/g, " ").trim() || "request")
  );
}

/** Steps that send something: the card shows all of the text without a tap. */
const SENDING_KINDS = new Set(["send_mail", "reply_mail", "send_chat_message", "comment_on_merge_request"]);
export const sendsSomething = (kind: string): boolean => SENDING_KINDS.has(kind);

/** Ids and reply headers the app needs and the owner can't check by reading. */
const HIDDEN_FIELDS = new Set(["accountId", "threadId", "inReplyTo", "references"]);
export const shownOnCard = (kind: string, field: string): boolean =>
  !(sendsSomething(kind) && HIDDEN_FIELDS.has(field));

/** What the card lists, where the raw fields are ids the owner can't check. */
export function cardFields(kind: string, fields: Record<string, unknown>): Record<string, unknown> {
  if (kind !== "archive_mail" || !Array.isArray(fields.threads)) return fields;
  return {
    account: fields.account,
    threads: fields.threads.map((thread: { from?: unknown; subject?: unknown }) =>
      `${String(thread.from ?? "")}: ${String(thread.subject ?? "")}`,
    ),
  };
}
