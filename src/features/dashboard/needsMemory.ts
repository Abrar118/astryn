import { useCallback, useEffect, useRef, useState } from "react";
import type { AttentionItem } from "./dashboard";

/**
 * What the Dashboard remembers about "Needs you" on this computer: which items
 * were there when you last looked, and which you dismissed. Both hold the
 * item's version, so an item that changes counts as new and comes back.
 */
type Entry = { version: string; at: number };
type Entries = Record<string, Entry>;
export type NeedsMemory = {
  /** `null` until the first look: a first run has no "since you last looked". */
  seen: Entries | null;
  dismissed: Entries;
};

type Versioned = { key: string; version: string };

const STORE_KEY = "astryn.dashboard.needs.v1";
/** Entries nobody has touched for this long are dropped, so the store can't grow forever. */
const KEEP_MS = 60 * 24 * 60 * 60_000;
/** Shorter than this is not a look (React also mounts twice in development). */
const LOOK_MS = 1_000;

const NOTHING: NeedsMemory = { seen: null, dismissed: {} };

export function itemVersion(item: AttentionItem): string {
  // WhatsApp has no time to go by; its unread count is what changes.
  return item.source === "whatsapp" ? item.title : `${item.detail}|${item.sortAt}`;
}

const matches = (entries: Entries, { key, version }: Versioned) => entries[key]?.version === version;

export const isNew = (memory: NeedsMemory, item: Versioned) => memory.seen !== null && !matches(memory.seen, item);
export const isDismissed = (memory: NeedsMemory, item: Versioned) => matches(memory.dismissed, item);

function recent(entries: Entries, now: number): Entries {
  return Object.fromEntries(Object.entries(entries).filter(([, e]) => now - e.at < KEEP_MS));
}

export function markSeen(memory: NeedsMemory, items: Versioned[], now: number): NeedsMemory {
  const seen = recent(memory.seen ?? {}, now);
  for (const { key, version } of items) seen[key] = { version, at: now };
  return { ...memory, seen };
}

export function dismiss(memory: NeedsMemory, { key, version }: Versioned, now: number): NeedsMemory {
  return { ...memory, dismissed: { ...recent(memory.dismissed, now), [key]: { version, at: now } } };
}

export function restore(memory: NeedsMemory, key: string): NeedsMemory {
  const { [key]: _gone, ...dismissed } = memory.dismissed;
  return { ...memory, dismissed };
}

function load(): NeedsMemory {
  try {
    return { ...NOTHING, ...(JSON.parse(localStorage.getItem(STORE_KEY) ?? "{}") as Partial<NeedsMemory>) };
  } catch {
    return NOTHING;
  }
}

function save(memory: NeedsMemory) {
  try {
    localStorage.setItem(STORE_KEY, JSON.stringify(memory));
  } catch {
    // Without storage, dismissing still works until the Dashboard is closed.
  }
}

/**
 * The memory, for the items now on screen. A look ends when you leave the
 * Dashboard or the window: only then do its items count as seen, so "new" marks
 * stay put while you read them.
 */
export function useNeedsMemory(items: Versioned[]) {
  const [memory, setMemory] = useState(load);
  const current = useRef(items);
  current.current = items;

  const update = useCallback((change: (memory: NeedsMemory) => NeedsMemory) => {
    // From storage, not state: a second Dashboard pane writes there too.
    const next = change(load());
    save(next);
    setMemory(next);
  }, []);

  useEffect(() => {
    let since = Date.now();
    const startLook = () => (since = Date.now());
    const endLook = () => {
      if (Date.now() - since >= LOOK_MS) update((m) => markSeen(m, current.current, Date.now()));
    };
    window.addEventListener("focus", startLook);
    window.addEventListener("blur", endLook);
    return () => {
      window.removeEventListener("focus", startLook);
      window.removeEventListener("blur", endLook);
      endLook();
    };
  }, [update]);

  return {
    memory,
    dismiss: (item: Versioned) => update((m) => dismiss(m, item, Date.now())),
    restore: (key: string) => update((m) => restore(m, key)),
  };
}
