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
};

export function approvalKindLabel(kind: string): string {
  return (
    APPROVAL_KIND_LABELS[kind] ??
    (kind.replace(/[_-]+/g, " ").trim() || "request")
  );
}
