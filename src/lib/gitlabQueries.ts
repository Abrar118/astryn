import { CODE_EVERY_MS, MINUTE, liveSync, syncFailed, syncOk } from "./liveSync";
import { useMutation, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import {
  errorText,
  getGitlabMrDetail,
  getGitlabMrDiff,
  getGitlabStatus,
  listGitlabMrs,
  listGitlabRepositories,
  setGitlabRepoFavorite,
  syncGitlabMrs,
} from "./commands";
import { useModules } from "./modules";
import { isModuleOff } from "./queries";

/** GitLab mirrors of the Bitbucket PR hooks, keyed `gitlab-*` and gated on the module. */

/** What glab reports (installed? logged in? which hosts?). Cheap enough to re-read on focus, not on every render. */
export function useGitlabStatus() {
  const on = useModules().isActive("gitlab");
  return useQuery({ queryKey: ["gitlab-status"], queryFn: getGitlabStatus, enabled: on, staleTime: 30_000 });
}

export function useGitlabMrs() {
  const on = useModules().isActive("gitlab");
  return useQuery({ queryKey: ["gitlab-mrs"], queryFn: listGitlabMrs, enabled: on });
}

export function useGitlabRepositories(enabled: boolean) {
  const on = useModules().isActive("gitlab");
  return useQuery({
    queryKey: ["gitlab-repositories"],
    queryFn: listGitlabRepositories,
    enabled: enabled && on,
    staleTime: Infinity,
    gcTime: Infinity,
  });
}

export function useGitlabMrDetail(repo: string | null, number: number | null) {
  const on = useModules().isActive("gitlab");
  return useQuery({
    queryKey: ["gitlab-mr-detail", repo, number],
    enabled: on && repo !== null && number !== null,
    queryFn: () => getGitlabMrDetail(repo!, number!),
    // Checks and reviews move on: opening it again after a minute reads it again.
    staleTime: MINUTE,
    gcTime: Infinity,
  });
}

/** Lazy: the diff downloads only once the Diff tab is selected. */
export function useGitlabMrDiff(repo: string | null, number: number | null, enabled: boolean) {
  const on = useModules().isActive("gitlab");
  return useQuery({
    queryKey: ["gitlab-mr-diff", repo, number],
    enabled: on && enabled && repo !== null && number !== null,
    queryFn: () => getGitlabMrDiff(repo!, number!),
    staleTime: Infinity,
    gcTime: Infinity,
  });
}

export function useSetGitlabRepoFavorite() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ repo, favorite }: { repo: string; favorite: boolean }) =>
      setGitlabRepoFavorite(repo, favorite),
    onSuccess: async () => {
      await qc.invalidateQueries({ queryKey: ["gitlab-mrs"] });
    },
  });
}

/** Background sync on mount + every 5 minutes while glab is usable. */
export function useGitlabSync(enabled: boolean) {
  const qc = useQueryClient();
  const on = useModules().isActive("gitlab");
  return useQuery({
    queryKey: ["gitlab-sync"],
    enabled: enabled && on,
    ...liveSync(CODE_EVERY_MS),
    queryFn: async () => {
      try {
        const results = await syncGitlabMrs();
        await qc.invalidateQueries({ queryKey: ["gitlab-mrs"] });
        const failed = results.filter((result) => !result.ok);
        if (failed.length > 0) {
          const scopes = failed
            .map((r) => {
              const scope = r.bucket.replace(/^repo:/, "");
              return r.reason ? `${scope} — ${r.reason}` : scope;
            })
            .join(", ");
          syncFailed("gitlab", "Some GitLab scopes couldn't refresh", scopes);
        } else {
          syncOk("gitlab");
        }
        return results;
      } catch (err) {
        if (!isModuleOff(err)) {
          syncFailed("gitlab", "Couldn't refresh GitLab merge requests", errorText(err));
        }
        throw err;
      }
    },
  });
}

/** Drop every GitLab query after a host change (the Rust cache was wiped). */
export function clearGitlabQueries(qc: QueryClient) {
  for (const key of [
    ["gitlab-status"],
    ["gitlab-mrs"],
    ["gitlab-repositories"],
    ["gitlab-mr-detail"],
    ["gitlab-mr-diff"],
    ["gitlab-sync"],
  ]) {
    qc.cancelQueries({ queryKey: key });
    qc.removeQueries({ queryKey: key });
  }
}
