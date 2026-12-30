import type { GithubPr } from "@/lib/commands";
import type { CodeHostApi } from "./codeHost";

export type LinkedPr = { host: CodeHostApi["id"]; pr: GithubPr };

/**
 * Every pull request that names this Jira or Linear ticket, once each (a PR can sit in several
 * scopes): open ones first, then the most recently updated.
 */
export function linkedPrs(ticketId: string, sources: { host: CodeHostApi["id"]; prs: GithubPr[] | undefined }[]): LinkedPr[] {
  const found = new Map<string, LinkedPr>();
  for (const { host, prs } of sources) {
    for (const pr of prs ?? []) {
      if (pr.linearIssueId !== ticketId && !pr.jiraIssues.some((t) => t.id === ticketId)) continue;
      const key = `${host}:${pr.id}`;
      // Merged is final: it wins over a row left in another scope.
      if (!found.has(key) || pr.bucket === "merged") found.set(key, { host, pr });
    }
  }
  const merged = (l: LinkedPr) => Number(l.pr.bucket === "merged");
  return [...found.values()].sort(
    (a, b) => merged(a) - merged(b) || (b.pr.updatedAt ?? "").localeCompare(a.pr.updatedAt ?? ""),
  );
}
