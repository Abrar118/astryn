/** The text file on screen, so a chat message can be about it. */
export type OpenContext = {
  folderId: number;
  path: string;
  /** The highlighted text, or "". */
  selection: string;
  /** Saves unsaved typing before a message is sent; rejects if it can't. */
  save: () => Promise<void>;
};

let current: OpenContext | null = null;
const listeners = new Set<() => void>();

export function setOpenContext(next: OpenContext | null): void {
  current = next;
  listeners.forEach((listener) => listener());
}

export function subscribeOpenContext(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export const getOpenContext = () => current;
