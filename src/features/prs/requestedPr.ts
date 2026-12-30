import { useSyncExternalStore } from "react";
import type { CodeHostApi } from "./codeHost";

// Deep-link seam, like `requestSettingsSection`: `setActiveView("gitlab-mrs")`
// carries no parameters, so a screen that wants one pull request opened parks it
// here first. The page may already be on screen, so it subscribes.
type Request = { host: CodeHostApi["id"]; id: string };

let requested: Request | null = null;
const listeners = new Set<() => void>();

function set(next: Request | null) {
  requested = next;
  for (const listener of listeners) listener();
}

export function requestPr(host: CodeHostApi["id"], id: string): void {
  set({ host, id });
}

export function clearRequestedPr(): void {
  if (requested) set(null);
}

/** The id of the pull request someone asked this host's page to open. */
export function useRequestedPr(host: CodeHostApi["id"]): string | null {
  const request = useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    () => requested,
  );
  return request?.host === host ? request.id : null;
}
