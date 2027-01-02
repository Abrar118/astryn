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
  create_jira_ticket: "Create Jira ticket",
  move_jira_to_board: "Move Jira ticket onto the board",
  update_calendar_event: "Change calendar event",
  delete_calendar_event: "Delete calendar event",
  send_chat_message: "Send chat message",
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
const HIDDEN_FIELDS = new Set(["accountId", "threadId", "spaceId", "inReplyTo", "references"]);
export const shownOnCard = (kind: string, field: string): boolean =>
  !(sendsSomething(kind) && HIDDEN_FIELDS.has(field));

type Fields = Record<string, unknown>;

/** An event change as the owner reads it: plain names, times and addresses. */
function eventChanges(patch: Fields): Fields {
  const time = (value: unknown) => {
    const at = value as { date?: string; dateTime?: string } | undefined;
    return at?.date ?? at?.dateTime ?? "";
  };
  const out: Fields = {};
  for (const [key, value] of Object.entries(patch)) {
    if (key === "summary") out.title = value;
    else if (key === "start" || key === "end") out[key] = time(value);
    else if (key === "description") out.notes = value;
    else if (key === "location") out.place = value;
    else if (key === "attendees" && Array.isArray(value)) {
      out.guests = value.map((guest: { email?: string }) => guest.email ?? "");
    } else out[key] = value;
  }
  return out;
}

const present = (fields: Fields): Fields =>
  Object.fromEntries(
    Object.entries(fields).filter(([, value]) => value !== undefined && value !== ""),
  );

/** What the card lists, where the raw fields are ids the owner can't check. */
export function cardFields(kind: string, fields: Fields): Fields {
  if (kind === "archive_mail" && Array.isArray(fields.threads)) {
    return {
      account: fields.account,
      threads: fields.threads.map((thread: { from?: unknown; subject?: unknown }) =>
        `${String(thread.from ?? "")}: ${String(thread.subject ?? "")}`,
      ),
    };
  }
  if (kind === "update_calendar_event" || kind === "delete_calendar_event") {
    return present({
      account: fields.account,
      event: fields.event,
      when: fields.when,
      which: fields.which,
      changes: fields.changes ? eventChanges(fields.changes as Fields) : undefined,
      notified: fields.notified,
    });
  }
  if (kind === "create_jira_ticket") {
    return present({
      space: fields.project,
      type: fields.issueType,
      title: fields.summary,
      description: fields.description,
      ...(fields.details as Fields | undefined),
      board: fields.board,
    });
  }
  if (kind === "move_jira_to_board") {
    return { ticket: fields.key, board: fields.board };
  }
  if (kind === "send_chat_message" && fields.threadId) {
    return { ...fields, reply: "in a thread" };
  }
  return fields;
}
