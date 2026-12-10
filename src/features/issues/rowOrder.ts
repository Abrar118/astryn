import { positionOf, type Task } from "@/lib/tracker";

/** A sort position between two neighbours (either may be absent at an end of the group). */
export function positionBetween(prev: number | null, next: number | null): number {
  if (prev === null && next === null) return 1;
  if (prev === null) return (next as number) - 1;
  if (next === null) return prev + 1;
  return (prev + next) / 2;
}

/**
 * The position that puts a dragged task just before `beforeId` among `peers`
 * (the group's tasks in display order, the dragged one excluded), or last when
 * `beforeId` is null or not among them.
 */
export function dropPosition(peers: Task[], beforeId: string | null): number {
  const found = beforeId === null ? -1 : peers.findIndex((t) => t.id === beforeId);
  const at = found < 0 ? peers.length : found;
  return positionBetween(at > 0 ? positionOf(peers[at - 1]) : null, at < peers.length ? positionOf(peers[at]) : null);
}

/**
 * Split a group's tasks into top-level rows and the sub-tasks nested under
 * them. A task nests only when `canNest` allows it and its parent is in the
 * same group; otherwise it stays a top-level row so it is never hidden.
 */
export function nestTasks(tasks: Task[], canNest: (t: Task) => boolean): { roots: Task[]; kids: Map<string, Task[]> } {
  const ids = new Set(tasks.map((t) => t.id));
  const kids = new Map<string, Task[]>();
  const roots: Task[] = [];
  for (const t of tasks) {
    if (t.parentId && t.parentId !== t.id && ids.has(t.parentId) && canNest(t)) {
      kids.set(t.parentId, [...(kids.get(t.parentId) ?? []), t]);
    } else {
      roots.push(t);
    }
  }
  return { roots, kids };
}
