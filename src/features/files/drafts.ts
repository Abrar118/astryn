/** Unsaved text, kept while the app runs so that switching files or screens loses nothing. */
export type Draft = {
  content: string;
  /** The version on disk the edits started from; a save is refused if it moved on. */
  base: string;
};

const drafts = new Map<string, Draft>();
const listeners = new Set<() => void>();
let version = 0;

export const draftKey = (folderId: number, path: string) => `${folderId}:${path}`;

export const getDraft = (key: string): Draft | undefined => drafts.get(key);

export function setDraft(key: string, draft: Draft | null): void {
  if (draft) drafts.set(key, draft);
  else drafts.delete(key);
  version += 1;
  listeners.forEach((listener) => listener());
}

export function subscribeDrafts(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export const draftsVersion = () => version;

/** Which file was open, so coming back to the screen shows it again. */
export const lastOpen: { folderId: number | null; path: string | null } = { folderId: null, path: null };
