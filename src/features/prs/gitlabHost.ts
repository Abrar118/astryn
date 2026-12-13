import {
  useGitlabMrDetail,
  useGitlabMrDiff,
  useGitlabMrs,
  useGitlabRepositories,
  useGitlabStatus,
  useGitlabSync,
  useSetGitlabRepoFavorite,
} from "@/lib/gitlabQueries";
import type { CodeHostApi } from "./codeHost";

/**
 * GitLab merge requests, read through the glab CLI. Unlike Bitbucket, GitLab
 * can list review requests across every project, so Needs My Review needs no
 * favorite repositories; favorites still add per-project scopes.
 */
export const GITLAB_HOST: CodeHostApi = {
  id: "gitlab",
  name: "GitLab",
  title: "GitLab Merge Requests",
  settingsSection: "gitlab",
  setupMessage: "Install the glab CLI and run glab auth login to see your merge requests.",
  primaryScopes: ["mine", "needs_review"],
  diffUrl: (url) => `${url.replace(/\/diffs\/?$/, "").replace(/\/$/, "")}/diffs`,
  emptyCopy: {
    needs_review: "No open merge requests list you as a reviewer.",
  },
  useStatus: () => useGitlabStatus(),
  usePrs: () => useGitlabMrs(),
  useSync: (enabled) => useGitlabSync(enabled),
  useSetFavorite: () => useSetGitlabRepoFavorite(),
  useRepositories: (enabled) => useGitlabRepositories(enabled),
  usePrDetail: (repo, number) => useGitlabMrDetail(repo, number),
  usePrDiff: (repo, number, enabled) => useGitlabMrDiff(repo, number, enabled),
};
