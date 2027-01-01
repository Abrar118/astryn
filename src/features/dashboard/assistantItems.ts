import type { RankedItem } from "@/lib/commands";
import type { AttentionItem } from "./dashboard";

type ParsedKey = Pick<AttentionItem, "source" | "target" | "entityId" | "accountId">;

const UNTRACKED_SOURCES = new Set<AttentionItem["source"]>(["inbox"]);

function splitOnce(value: string, sep: string): [string, string] | null {
  const idx = value.indexOf(sep);
  if (idx === -1) return null;
  return [value.slice(0, idx), value.slice(idx + 1)];
}

function parseKey(key: string, sortAt: string): ParsedKey | null {
  const top = splitOnce(key, ":");
  if (!top || !top[1]) return null;
  const [prefix, rest] = top;

  switch (prefix) {
    case "ticket": {
      const parts = splitOnce(rest, ":");
      if (!parts || !parts[0] || !parts[1]) return null;
      return { source: "task", target: "issue", entityId: parts[1] };
    }
    case "pr": {
      const parts = splitOnce(rest, ":");
      if (!parts || !parts[1]) return null;
      const [provider, id] = parts;
      if (provider === "github") return { source: "github", target: "prs", entityId: id };
      if (provider === "gitlab") return { source: "gitlab", target: "gitlab-mrs", entityId: id };
      if (provider === "bitbucket") return { source: "bitbucket", target: "bitbucket-prs", entityId: id };
      return null;
    }
    case "meeting": {
      if (sortAt && rest.endsWith(`:${sortAt}`)) {
        const id = rest.slice(0, rest.length - sortAt.length - 1);
        return id ? { source: "meeting", target: "calendar", entityId: id } : null;
      }
      const parts = splitOnce(rest, ":");
      if (!parts || !parts[0]) return null;
      return { source: "meeting", target: "calendar", entityId: parts[0] };
    }
    case "chat": {
      const parts = splitOnce(rest, ":");
      if (!parts || !parts[1]) return null;
      const [module, id] = parts;
      if (module === "google-chat") return { source: "chat", target: "chat", entityId: id };
      if (module === "slack") return { source: "slack", target: "chat", entityId: id };
      if (module === "teams") return { source: "teams", target: "chat", entityId: id };
      return null;
    }
    case "mail": {
      const parts = splitOnce(rest, ":");
      if (!parts || !parts[0] || !parts[1]) return null;
      return { source: "mail", target: "mail", accountId: parts[0], entityId: parts[1] };
    }
    default:
      return null;
  }
}

function toneFor(row: RankedItem): AttentionItem["tone"] {
  if (row.rank <= 1) return row.source === "meeting" ? "warning" : "danger";
  if (row.priority === "urgent") return "danger";
  if (row.priority === "today") return "warning";
  if (row.source === "mail" || row.source === "chat") return "neutral";
  return "info";
}

/** Format an ISO instant as 24-hour HH:mm in Asia/Dhaka, or empty string if invalid. */
export function formatDhakaTime(iso: string): string {
  const ms = Date.parse(iso);
  if (Number.isNaN(ms)) return "";
  return new Intl.DateTimeFormat("en-GB", {
    timeZone: "Asia/Dhaka",
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  }).format(new Date(ms));
}

export function fromAssistant(
  rows: RankedItem[],
  fixed: AttentionItem[],
): { items: AttentionItem[]; ignored: AttentionItem[] } {
  const items: AttentionItem[] = [];
  const ignored: AttentionItem[] = [];

  for (const row of rows) {
    const parsed = parseKey(row.key, row.sortAt);
    if (!parsed) continue;

    // Keep reason/action out of detail and sortAt so itemVersion stays stable across retriages.
    const item: AttentionItem = {
      key: row.key,
      source: parsed.source,
      target: parsed.target,
      entityId: parsed.entityId,
      ...(parsed.accountId ? { accountId: parsed.accountId } : {}),
      context: row.context,
      title: row.title,
      detail: row.detail,
      tone: toneFor(row),
      rank: row.rank,
      sortAt: row.sortAt,
      assistantKey: row.key,
      ...(row.reason ? { reason: row.reason } : {}),
      ...(row.action ? { action: row.action } : {}),
      ...(row.labelled !== null ? { labelled: row.labelled } : {}),
    };

    if (row.priority === "ignore" && row.rank >= 2 && row.labelled !== true) {
      ignored.push(item);
    } else {
      items.push(item);
    }
  }

  for (const item of fixed) {
    if (UNTRACKED_SOURCES.has(item.source)) {
      items.push(item);
    }
  }

  return { items, ignored };
}
