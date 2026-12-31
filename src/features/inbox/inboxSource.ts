import type { ModuleId } from "@/lib/commands";

const SOURCE_KEY = "astryn.inbox.source";

/** Preselect `module`'s tab the next time the Inbox mounts (e.g. when a dashboard row opens it). */
export function setInboxSource(module: ModuleId) {
  try {
    localStorage.setItem(SOURCE_KEY, module);
  } catch {
    // Storage unavailable: the Inbox falls back to its first source.
  }
}

export function storedInboxSource(): string | null {
  try {
    return localStorage.getItem(SOURCE_KEY);
  } catch {
    return null;
  }
}
