import { CODE_EVERY_MS, liveSync, syncFailed, syncOk } from "./liveSync";
import { useQuery, type QueryClient, useQueryClient } from "@tanstack/react-query";
import { errorText, getJiraIssueDetail, getJiraStatus, listJiraProjects, listJiraTasks, syncJira } from "./commands";
import { useModules } from "./modules";
import { isModuleOff } from "./queries";

/** Jira hooks, keyed `jira-*` (or the neutral task roots with the `jira` tracker) and gated on the module. */

export function useJiraStatus() {
  const on = useModules().isActive("jira");
  return useQuery({ queryKey: ["jira-status"], queryFn: getJiraStatus, enabled: on });
}

/** Jira's cached tasks, sharing the cache entry the merged Issues list uses. */
export function useJiraTasks() {
  const on = useModules().isActive("jira");
  return useQuery({ queryKey: ["issues", "jira", {}], queryFn: () => listJiraTasks({}), enabled: on });
}

/** The projects the account can see; fetched only while the picker asks for them. */
export function useJiraProjects(enabled: boolean) {
  const on = useModules().isActive("jira");
  return useQuery({
    queryKey: ["jira-projects"],
    queryFn: listJiraProjects,
    enabled: enabled && on,
    staleTime: 5 * 60_000,
  });
}

/** One ticket: fetched live on open, with the cached copy answering when Jira is unreachable. */
export function useJiraIssueDetail(id: string) {
  const on = useModules().isActive("jira");
  return useQuery({ queryKey: ["jira-issue", id], queryFn: () => getJiraIssueDetail(id), enabled: on });
}

/** Pull requests carry their Jira tickets, so they follow Jira's cache. */
function invalidateLinkedPrs(qc: QueryClient) {
  for (const key of ["github-prs", "gitlab-mrs", "bitbucket-prs"]) qc.invalidateQueries({ queryKey: [key] });
}

/** Refresh every task view that reads Jira's cache. */
export function invalidateJiraTasks(qc: QueryClient) {
  for (const root of ["issues", "calendar", "unscheduled", "relations", "workflow-states", "filter-options", "users"]) {
    qc.invalidateQueries({ queryKey: [root, "jira"] });
  }
  invalidateLinkedPrs(qc);
  qc.invalidateQueries({ queryKey: ["jira-status"] });
}

/** Background sync on mount and every 5 minutes while the Jira module is on and projects are picked. */
export function useJiraSync() {
  const qc = useQueryClient();
  const on = useModules().isActive("jira");
  const { data: status } = useJiraStatus();
  const ready = on && status?.state !== "not_configured" && (status?.projectKeys.length ?? 0) > 0;
  return useQuery({
    queryKey: ["jira-sync", ready, status?.projectKeys.join(",")],
    enabled: ready,
    ...liveSync(CODE_EVERY_MS),
    queryFn: async () => {
      try {
        const result = await syncJira(false);
        syncOk("jira");
        invalidateJiraTasks(qc);
        return result;
      } catch (err) {
        if (!isModuleOff(err)) syncFailed("jira", "Couldn't refresh Jira", errorText(err));
        throw err;
      }
    },
  });
}

/** Drop every Jira query after a credential or project change (the Rust cache was wiped). */
export function clearJiraQueries(qc: QueryClient) {
  const keys: unknown[][] = [["jira-status"], ["jira-projects"], ["jira-issue"], ["jira-sync"], ["jira", "viewer"]];
  for (const root of ["issues", "calendar", "unscheduled", "relations", "workflow-states", "filter-options", "users"]) {
    keys.push([root, "jira"]);
  }
  for (const key of keys) {
    qc.cancelQueries({ queryKey: key });
    qc.removeQueries({ queryKey: key });
  }
  invalidateLinkedPrs(qc);
}
