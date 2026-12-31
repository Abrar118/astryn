import type { User } from "./commands";
import { ME } from "./tracker";

/** Assignee choices: one "me" entry (your tasks in every tracker), then everyone else. */
export function assigneeChoices(users: User[], viewerIds: readonly string[], viewerName: string | null): User[] {
  const me = users.find((u) => viewerIds.includes(u.id));
  return [
    { id: ME, name: viewerName ?? me?.name ?? "Me", avatarUrl: me?.avatarUrl ?? null },
    ...users.filter((u) => !viewerIds.includes(u.id)),
  ];
}
