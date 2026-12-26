/**
 * Which things are new enough to notify about. Every source lists what currently
 * needs the user, under stable keys; a key that wasn't there last time is new.
 */

export type Alert = {
  /** Stable while the thing keeps needing attention. */
  key: string;
  title: string;
  body: string;
  /** Alerts sharing a group are shown once (the last one wins). */
  group?: string;
};

/** `undefined`: the source hasn't loaded (or is off), so what was seen is kept. */
export type AlertSources = Record<string, Alert[] | undefined>;

export type Seen = Record<string, string[]>;

/** Sources that notify even the first time: nothing about them is backlog. */
const NOTIFY_FROM_THE_START = new Set(["meetings", "whatsapp"]);

/** More than this at once becomes one summary. */
const MAX_SEPARATE = 3;

export function diffAlerts(seen: Seen, sources: AlertSources): { fresh: Alert[]; seen: Seen } {
  const next: Seen = { ...seen };
  const fresh = new Map<string, Alert>();
  for (const [source, alerts] of Object.entries(sources)) {
    if (!alerts) continue;
    const before = seen[source] ?? (NOTIFY_FROM_THE_START.has(source) ? [] : undefined);
    next[source] = alerts.map((a) => a.key);
    // The first read of a source is what was already there, not news.
    if (!before) continue;
    const known = new Set(before);
    for (const alert of alerts) {
      if (!known.has(alert.key)) fresh.set(alert.group ?? alert.key, alert);
    }
  }
  return { fresh: [...fresh.values()], seen: next };
}

export function summarize(fresh: Alert[]): { title: string; body: string }[] {
  if (fresh.length <= MAX_SEPARATE) return fresh.map(({ title, body }) => ({ title, body }));
  return [
    {
      title: `${fresh.length} new things need you`,
      body: fresh.slice(0, MAX_SEPARATE).map((a) => a.title).join(", "),
    },
  ];
}
