import { invoke, type Channel } from "@tauri-apps/api/core";
import type { ActivityStep, ChatEvent } from "./chatActivity";
import type { NewsPage, StoryView } from "./newsTypes";

export type { NewsPage, StoryView };

export type ConnectionStatus =
  | { state: "not_configured" }
  | { state: "unverified" }
  | { state: "connected"; name: string };

export const setLinearKey = (key: string): Promise<void> =>
  invoke("set_linear_key", { key });

export const clearLinearKey = (): Promise<void> =>
  invoke("clear_linear_key");

export const getConnectionStatus = (): Promise<ConnectionStatus> =>
  invoke("get_connection_status");

export const testLinearConnection = (): Promise<ConnectionStatus> =>
  invoke("test_linear_connection");

/// Tauri commands reject with the backend's already-sanitized `CmdError` string
/// (e.g. "Linear rate limit reached. Try again shortly."). Normalize whatever the
/// IPC layer throws into a safe, human-readable line for a toast description.
export function errorText(err: unknown): string {
  if (typeof err === "string") return err;
  if (err instanceof Error) return err.message;
  return "Unexpected error. Please try again.";
}

// ── M1 types ──────────────────────────────────────────────────────────────────

export type CalendarIssue = {
  id: string;
  identifier: string;
  title: string;
  dueDate: string | null;
  priority: number;
  stateType: string;
  stateColor: string;
  assigneeId: string | null;
  teamId: string | null;
  teamKey: string | null;
  projectId: string | null;
};

export type Issue = {
  id: string;
  identifier: string;
  title: string;
  description: string | null;
  dueDate: string | null;
  /** When the issue first entered a "started" state (Linear `startedAt`); null if never started. */
  startedAt: string | null;
  priority: number;
  url: string;
  stateId: string | null;
  stateName: string | null;
  stateType: string;
  stateColor: string;
  assigneeId: string | null;
  assigneeName: string | null;
  teamId: string | null;
  teamKey: string | null;
  projectId: string | null;
  projectName: string | null;
  parentId: string | null;
  estimate: number | null;
  cycleName: string | null;
  cycleNumber: number | null;
  milestoneName: string | null;
  linkCount: number;
  prCount: number;
  attachmentsTruncated: boolean;
  createdAt: string;
  updatedAt: string;
};

export type Label = { id: string; name: string | null; color: string | null };

/** A list-view issue: the cached read-shape plus its labels. */
export type IssueListItem = Issue & { labels: Label[] };

export type Relation = {
  issueId: string;
  type: string;
  relatedId: string;
  relatedIdentifier: string | null;
  relatedTitle: string | null;
  relatedStateName: string | null;
  relatedStateType: string | null;
  relatedStateColor: string | null;
};

export type DetailState = { id: string; name: string; type: string; color: string };
export type DetailCycle = { id: string; number: number | null; name: string | null };
export type DetailRef = {
  id: string;
  identifier: string;
  title: string;
  /** Workflow-state of the referenced issue; present on relations, absent on parent. */
  stateType?: string;
  stateColor?: string;
};
export type DetailChild = {
  id: string;
  identifier: string;
  title: string;
  stateType: string;
  stateName: string;
  stateColor: string;
  priority: number;
  dueDate: string | null;
  estimate: number | null;
  assigneeName: string | null;
  projectName: string | null;
  cycleName: string | null;
  cycleNumber: number | null;
};
export type DetailRelation = { type: string; issue: DetailRef };
export type DetailReaction = { id: string; emoji: string; userId: string | null; userName: string | null };
export type DetailComment = {
  id: string;
  body: string;
  /** Document text the comment references (inline comments only, else null). */
  quotedText: string | null;
  userId: string | null;
  userName: string | null;
  createdAt: string;
  editedAt: string | null;
  parentId: string | null;
  reactions: DetailReaction[];
};
export type DetailAttachment = {
  id: string;
  title: string;
  subtitle: string | null;
  url: string;
  sourceType: string | null;
  createdAt: string;
  body: string | null;
};
export type DetailRelationChange = { type: string; identifier: string };
export type DetailHistory = {
  id: string;
  createdAt: string;
  actorName: string | null;
  fromStateName: string | null;
  toStateName: string | null;
  toStateType: string | null;
  toStateColor: string | null;
  fromAssigneeName: string | null;
  toAssigneeName: string | null;
  fromPriority: number | null;
  toPriority: number | null;
  fromTitle: string | null;
  toTitle: string | null;
  updatedDescription: boolean;
  attachment: DetailAttachment | null;
  relationChanges: DetailRelationChange[];
};

export type LiveDetail = Issue & {
  branchName: string | null;
  labels: Label[];
  teamStates: DetailState[];
  cycle: DetailCycle | null;
  parent: DetailRef | null;
  creatorName: string | null;
  children: DetailChild[];
  relations: DetailRelation[];
  attachments: DetailAttachment[];
  history: DetailHistory[];
  comments: DetailComment[];
  hasMoreChildren: boolean;
  hasMoreRelations: boolean;
  hasMoreHistory: boolean;
  hasMoreComments: boolean;
};

// "preview" is frontend-only (placeholder); the command returns "live" | "cache".
export type IssueDetailResult =
  | { source: "preview"; detail: CalendarIssue }
  | { source: "cache"; detail: Issue }
  | { source: "live"; detail: LiveDetail };

export type FilterOptions = {
  teams: { id: string; key: string }[];
  projects: { id: string; name: string }[];
};
export type User = {
  id: string;
  name: string;
  avatarUrl?: string | null;
  displayName?: string | null;
  timezone?: string | null;
  teamName?: string | null;
};

/** An inbox notification, flattened to the issue it points at. */
export type Notification = {
  id: string;
  /** Linear notification `type` (drives the human subtitle). */
  kind: string;
  createdAt: string;
  read: boolean;
  actorName: string | null;
  issueId: string;
  issueIdentifier: string;
  issueTitle: string;
  issueStateType: string;
  issueStateColor: string;
  issueProjectName: string | null;
};

/** A page of inbox notifications; `hasMore` flags older items beyond the cap. */
export type NotificationsPage = { notifications: Notification[]; hasMore: boolean };
export type Me = { viewerId: string; viewerName: string };
export type SyncResult = { mode: "full" | "incremental"; synced: number };

export type IssueFilters = {
  teamId?: string;
  assigneeId?: string;
  projectId?: string;
};

export type UpdateIssuePatch = {
  title?: string;
  teamId?: string;
  stateId?: string;
  priority?: number;
  dueDate?: string | null;
  assigneeId?: string | null;
  description?: string | null;
  labelIds?: string[];
  projectId?: string | null;
  estimate?: number | null;
  cycleId?: string | null;
  parentId?: string | null;
};

export type Cycle = { id: string; number: number | null; name: string | null; teamId: string | null };
export type WorkflowState = {
  id: string;
  name: string;
  type: string;
  color: string;
  teamId: string;
  /** Jira: the board column this status sits in, and that column's place (board order). */
  column?: string;
  rank?: number;
};

export type CreateIssueInput = {
  teamId: string;
  title: string;
  description?: string | null;
  stateId?: string | null;
  priority?: number;
  dueDate?: string | null;
  assigneeId?: string | null;
  labelIds?: string[];
  projectId?: string | null;
  estimate?: number | null;
  cycleId?: string | null;
  parentId?: string | null;
};

// ── M1 bindings ───────────────────────────────────────────────────────────────

export const syncIssues = (full = false): Promise<SyncResult> =>
  invoke("sync_issues", { full });

export const listCalendarIssues = (
  args: { start: string; end: string } & IssueFilters,
): Promise<CalendarIssue[]> => invoke("list_calendar_issues", { args });

export const listUnscheduled = (args: IssueFilters): Promise<CalendarIssue[]> =>
  invoke("list_unscheduled", { args });

export const listIssues = (args: IssueFilters): Promise<IssueListItem[]> =>
  invoke("list_issues", { args });

export const listFilterOptions = (): Promise<FilterOptions> =>
  invoke("list_filter_options");

export const getIssueDetail = (id: string): Promise<IssueDetailResult> =>
  invoke("get_issue_detail", { id });

export const loadLinearImage = (url: string): Promise<string> =>
  invoke("load_linear_image", { url });

export const updateIssue = (id: string, patch: UpdateIssuePatch): Promise<Issue> =>
  invoke("update_issue", { id, patch });

export const createIssue = (input: CreateIssueInput): Promise<Issue> =>
  invoke("create_issue", { input });

export const listUsers = (): Promise<User[]> => invoke("list_users");

export const listNotifications = (): Promise<NotificationsPage> => invoke("list_notifications");

export const listLabels = (): Promise<Label[]> => invoke("list_labels");

export const listCycles = (): Promise<Cycle[]> => invoke("list_cycles");

export const listWorkflowStates = (): Promise<WorkflowState[]> => invoke("list_workflow_states");

export const deleteIssue = (id: string): Promise<void> => invoke("delete_issue", { id });

/** Linear relation type from the source issue's perspective. */
export type RelationType = "related" | "blocks" | "duplicate";

export const createIssueRelation = (
  issueId: string,
  relatedIssueId: string,
  type: RelationType,
): Promise<void> => invoke("create_issue_relation", { issueId, relatedIssueId, type });

/** Link a URL (or a GitHub PR's URL) to an issue as a Linear attachment. */
export const createAttachmentLink = (
  issueId: string,
  url: string,
  title?: string | null,
): Promise<DetailAttachment> =>
  invoke("create_attachment_link", { issueId, url, title: title ?? null });

/** A file uploaded to Linear storage, ready to embed in markdown. */
export type UploadedAsset = {
  url: string;
  filename: string;
  contentType: string;
  isImage: boolean;
  size: number;
};

/** Outcome of a (possibly multi-file) upload: successful assets + a count of
 *  selected files that were skipped (failed), for partial-success warnings. */
export type UploadOutcome = {
  assets: UploadedAsset[];
  skipped: number;
};

/** Open the native file picker and upload the chosen files to Linear storage.
 *  The picker runs in Rust; no path is passed from the webview. */
export const uploadFiles = (): Promise<UploadOutcome> => invoke("upload_file");

/** Rename an attachment. */
export const updateAttachment = (id: string, title: string): Promise<DetailAttachment> =>
  invoke("update_attachment", { id, title });

/** Delete an attachment. */
export const deleteAttachment = (id: string): Promise<void> => invoke("delete_attachment", { id });

export const getMe = (): Promise<Me | null> => invoke("get_me");

export const createComment = (
  issueId: string,
  body: string,
  parentId?: string | null,
): Promise<DetailComment> => invoke("create_comment", { issueId, body, parentId: parentId ?? null });

export const updateComment = (id: string, body: string): Promise<DetailComment> =>
  invoke("update_comment", { id, body });

export const deleteComment = (id: string): Promise<void> => invoke("delete_comment", { id });

export const addReaction = (commentId: string, emoji: string): Promise<DetailReaction> =>
  invoke("add_reaction", { commentId, emoji });

export const removeReaction = (id: string): Promise<void> => invoke("remove_reaction", { id });

export const createLabel = (name: string, teamId: string | null, color: string): Promise<Label> =>
  invoke("create_label", { name, teamId, color });

export type LinkPreview = {
  requestedUrl: string;
  resolvedUrl: string;
  title: string | null;
  description: string | null;
  siteName: string | null;
  imageDataUrl: string | null;
};

export const fetchLinkPreview = (url: string): Promise<LinkPreview> =>
  invoke("fetch_link_preview", { url });

// ── M4 GitHub PR dashboard ──────────────────────────────────────────────────

export type GitHubStatus =
  | { state: "not_configured" }
  | { state: "unverified" }
  | { state: "connected"; login: string };

export type PrBucket = "needs_review" | "mine" | "assigned" | "involved" | "merged";
export type PrScope = PrBucket | `repo:${string}`;

export type PrReviewer = {
  login: string;
  avatar: string | null;
  state: "approved" | "changes_requested" | "commented" | "dismissed" | "pending";
};

/** A synced Jira ticket named in a pull request's branch or title. */
export type JiraRef = {
  id: string;
  identifier: string;
  title: string;
  stateName: string | null;
  stateType: string;
  stateColor: string;
};

export type GithubPr = {
  id: string;
  bucket: PrScope;
  repo: string;
  number: number;
  title: string | null;
  draft: boolean;
  mergeable: "mergeable" | "conflicting" | "unknown" | null;
  ciStatus: "success" | "failure" | "pending" | "none" | null;
  reviewDecision: "approved" | "changes_requested" | "review_required" | null;
  authorLogin: string | null;
  authorAvatar: string | null;
  commentCount: number | null;
  branch: string | null;
  baseBranch: string | null;
  url: string | null;
  linearIdentifier: string | null;
  linearIssueId: string | null;
  updatedAt: string | null;
  mergedAt: string | null;
  additions: number | null;
  deletions: number | null;
  changedFiles: number | null;
  linearStateName: string | null;
  linearStateType: string | null;
  linearStateColor: string | null;
  linearPriority: number | null;
  reviewers: PrReviewer[];
  /** Empty while the Jira module is off or no synced ticket matches. */
  jiraIssues: JiraRef[];
};

export type GithubSyncMeta = {
  bucket: PrScope;
  fetchedCount: number;
  truncated: boolean;
  lastSyncedAt: string | null;
};

export type PrDashboard = { prs: GithubPr[]; meta: GithubSyncMeta[]; favoriteRepos: string[] };
export type BucketSyncResult = {
  bucket: PrScope;
  ok: boolean;
  truncated: boolean;
  /** Sanitized failure cause; absent when the scope synced. */
  reason?: string | null;
};

export const setGithubToken = (token: string): Promise<void> =>
  invoke("set_github_token", { token });

export const clearGithubToken = (): Promise<void> => invoke("clear_github_token");

export const getGithubStatus = (): Promise<GitHubStatus> => invoke("get_github_status");

export const testGithubConnection = (): Promise<GitHubStatus> =>
  invoke("test_github_connection");

/** Shown to the user during the GitHub device-code sign-in; the device code itself stays in Rust. */
export type GitHubDeviceCode = {
  userCode: string;
  verificationUri: string;
  expiresIn: number;
  interval: number;
};

export type GitHubSignInPoll =
  | { state: "pending"; interval: number }
  | { state: "connected"; login: string };

export const getGithubClientId = (): Promise<string | null> => invoke("get_github_client_id");

export const startGithubSignIn = (clientId?: string | null): Promise<GitHubDeviceCode> =>
  invoke("start_github_sign_in", { clientId: clientId ?? null });

export const pollGithubSignIn = (): Promise<GitHubSignInPoll> => invoke("poll_github_sign_in");

export const cancelGithubSignIn = (): Promise<void> => invoke("cancel_github_sign_in");

export const syncGithubPrs = (): Promise<BucketSyncResult[]> => invoke("sync_github_prs");

export const listGithubPrs = (): Promise<PrDashboard> => invoke("list_github_prs");

export type GithubRepositoryCatalog = {
  repositories: string[];
  truncated: boolean;
};

export const listGithubRepositories = (): Promise<GithubRepositoryCatalog> =>
  invoke("list_github_repositories");

export const setGithubRepoFavorite = (
  repo: string,
  favorite: boolean,
): Promise<string[]> => invoke("set_github_repo_favorite", { repo, favorite });

export type GithubPrComment = {
  id: string;
  body: string;
  createdAt: string;
  url: string;
  authorLogin: string | null;
  authorAvatar: string | null;
};

export type GithubPrReview = {
  id: string;
  body: string;
  state: string;
  submittedAt: string;
  url: string;
  authorLogin: string | null;
  authorAvatar: string | null;
};

export type GithubPrCommit = {
  oid: string;
  headline: string;
  committedAt: string;
  url: string;
  authorName: string | null;
  authorLogin: string | null;
  authorAvatar: string | null;
};

export type GithubPrFile = {
  path: string;
  changeType: string;
  additions: number;
  deletions: number;
};

export type GithubPrCheck = {
  name: string;
  status: string;
  conclusion: string | null;
  detailsUrl: string | null;
};

export type GithubPrDetail = {
  repo: string;
  number: number;
  title: string;
  url: string;
  state: string;
  draft: boolean;
  mergeable: GithubPr["mergeable"];
  reviewDecision: GithubPr["reviewDecision"];
  body: string | null;
  createdAt: string;
  updatedAt: string;
  authorLogin: string | null;
  authorAvatar: string | null;
  headBranch: string | null;
  baseBranch: string | null;
  additions: number;
  deletions: number;
  changedFiles: number;
  commentCount: number;
  commitCount: number;
  linearIdentifier: string | null;
  comments: GithubPrComment[];
  reviews: GithubPrReview[];
  commits: GithubPrCommit[];
  files: GithubPrFile[];
  checks: GithubPrCheck[];
  truncated: {
    comments: boolean;
    reviews: boolean;
    commits: boolean;
    files: boolean;
    checks: boolean;
  };
};

export const getGithubPrDetail = (
  repo: string,
  number: number,
): Promise<GithubPrDetail> => invoke("get_github_pr_detail", { repo, number });

export type GithubPrDiffFile = {
  path: string;
  previousPath: string | null;
  changeType: string;
  additions: number;
  deletions: number;
  changes: number;
  patch: string | null;
  blobUrl: string | null;
};

export type GithubPrDiff = {
  repo: string;
  number: number;
  files: GithubPrDiffFile[];
  totalFiles: number;
  truncated: boolean;
};

export const getGithubPrDiff = (
  repo: string,
  number: number,
): Promise<GithubPrDiff> => invoke("get_github_pr_diff", { repo, number });

/** One day of the GitHub contribution calendar. `weekday`: 0 = Sun … 6 = Sat. */
export type ContribDay = { date: string; count: number; weekday: number };
/** The viewer's contribution calendar: total + weeks (oldest→newest, may be partial at edges). */
export type Contributions = { total: number; weeks: ContribDay[][] };

export const getGithubContributions = (): Promise<Contributions | null> =>
  invoke("get_github_contributions");

export const syncGithubContributions = (): Promise<Contributions> =>
  invoke("sync_github_contributions");

// ── Bitbucket Cloud code host (module spec 2a) ──────────────────────────────
// Same payload shapes as the GitHub PR workspace; credentials never come back.

export type BitbucketStatus = GitHubStatus;

/** Store the Atlassian account email (or username) + API token in the keychain. */
export const setBitbucketCredentials = (email: string, token: string): Promise<void> =>
  invoke("set_bitbucket_credentials", { email, token });
export const clearBitbucketCredentials = (): Promise<void> => invoke("clear_bitbucket_credentials");
export const getBitbucketStatus = (): Promise<BitbucketStatus> => invoke("get_bitbucket_status");
export const testBitbucketConnection = (): Promise<BitbucketStatus> =>
  invoke("test_bitbucket_connection");
export const syncBitbucketPrs = (): Promise<BucketSyncResult[]> => invoke("sync_bitbucket_prs");
export const listBitbucketPrs = (): Promise<PrDashboard> => invoke("list_bitbucket_prs");
export const listBitbucketRepositories = (): Promise<GithubRepositoryCatalog> =>
  invoke("list_bitbucket_repositories");
export const setBitbucketRepoFavorite = (repo: string, favorite: boolean): Promise<string[]> =>
  invoke("set_bitbucket_repo_favorite", { repo, favorite });
export const getBitbucketPrDetail = (repo: string, number: number): Promise<GithubPrDetail> =>
  invoke("get_bitbucket_pr_detail", { repo, number });
export const getBitbucketPrDiff = (repo: string, number: number): Promise<GithubPrDiff> =>
  invoke("get_bitbucket_pr_diff", { repo, number });

// ── GitLab merge requests (REST API v4) ─────────────────────────────────────
// Same payload shapes as the GitHub PR workspace. The personal access token
// lives in the OS keychain (`gitlab_token`) and never comes back.

export type GitlabStatus =
  | { state: "not_configured"; host: string }
  | { state: "unverified"; host: string }
  | { state: "rejected"; host: string }
  | { state: "connected"; login: string; host: string };

export const getGitlabStatus = (): Promise<GitlabStatus> => invoke("get_gitlab_status");
/** Verify host + token against GitLab, then save the token and reset the GitLab cache. */
export const setGitlabConnection = (host: string | null, token: string): Promise<GitlabStatus> =>
  invoke("set_gitlab_connection", { host, token });
/** Delete the GitLab token and wipe the cache. */
export const clearGitlabConnection = (): Promise<void> => invoke("clear_gitlab_connection");
export const syncGitlabMrs = (): Promise<BucketSyncResult[]> => invoke("sync_gitlab_mrs");
export const listGitlabMrs = (): Promise<PrDashboard> => invoke("list_gitlab_mrs");
export const listGitlabRepositories = (): Promise<GithubRepositoryCatalog> =>
  invoke("list_gitlab_repositories");
export const setGitlabRepoFavorite = (repo: string, favorite: boolean): Promise<string[]> =>
  invoke("set_gitlab_repo_favorite", { repo, favorite });
export const getGitlabMrDetail = (repo: string, number: number): Promise<GithubPrDetail> =>
  invoke("get_gitlab_mr_detail", { repo, number });
export const getGitlabMrDiff = (repo: string, number: number): Promise<GithubPrDiff> =>
  invoke("get_gitlab_mr_diff", { repo, number });

// ── Docs viewer (F-Docs) ─────────────────────────────────────────────────────

export type DocNode = {
  path: string;
  name: string;
  kind: "blob" | "tree";
  parentPath: string;
};

export type DocsStatus = {
  tokenPresent: boolean;
  /** Whether a ClickUp token is stored (ClickUp Doc sources need it to sync). */
  clickupTokenPresent: boolean;
  /** Whether at least one Drive-assigned Google account is signed in. */
  googleSignedIn: boolean;
  /** Number of Google accounts assigned to Drive. */
  googleDriveAccountCount?: number;
  sourceCount: number;
};

export type DocsSourceKind = "github" | "local" | "clickup" | "gdrive";

/** One configured documentation source, joined with its cache freshness. */
export type DocsSource = {
  /** Origin-derived (`owner/repo@branch`, `local:<path>`) — stable across renames. */
  id: string;
  kind: DocsSourceKind;
  name: string;
  /** GitHub only. */
  owner: string | null;
  repo: string | null;
  branch: string | null;
  /** Local only: the folder's absolute path. */
  location: string | null;
  /** GitHub only: browsable repository URL. */
  url: string | null;
  /** Last sync (GitHub) or folder scan (local). */
  lastSyncedAt: string | null;
  fileCount: number;
  truncated: boolean;
  /** False while the source's provider module is off (e.g. GitHub disabled). */
  available: boolean;
  /** Google Drive only: the Google account that owns this folder. */
  accountId?: string | null;
  accountEmail?: string | null;
};

export type DocsSyncResult = { fileCount: number; truncated: boolean };

/** Fetch one source's tree + markdown into its slice of the cache. Reuses the GitHub token. */
export const syncDocs = (sourceId: string): Promise<DocsSyncResult> =>
  invoke("sync_docs", { sourceId });

/** One source's cached flat list of folders + files (frontend nests it). */
export const listDocsTree = (sourceId: string): Promise<DocNode[]> =>
  invoke("list_docs_tree", { sourceId });

/**
 * One document's text: cached Markdown for a repository, or read from disk for a
 * local folder (Markdown or plain text). `null` if unknown / not readable.
 */
export const getDocContent = (sourceId: string, path: string): Promise<string | null> =>
  invoke("get_doc_content", { sourceId, path });

/** A local folder PDF's raw bytes (returned by Rust as a binary IPC payload). */
export const getDocPdf = (sourceId: string, path: string): Promise<ArrayBuffer> =>
  invoke("get_doc_pdf", { sourceId, path });

/**
 * Open the native folder picker (in Rust) and add the chosen folder as a local
 * docs source. Resolves `null` when the picker is cancelled.
 */
export const addLocalDocsSource = (): Promise<DocsSource | null> =>
  invoke("add_local_docs_source");

/**
 * Add a ClickUp Doc from its link (`app.clickup.com/{workspace}/v/dc/{doc}`).
 * Rust checks the Doc with the stored ClickUp token; the name defaults to the Doc's.
 */
export const addClickupDocsSource = (url: string, name?: string): Promise<DocsSource> =>
  invoke("add_clickup_docs_source", { url, name: name ?? null });

// ── ClickUp connection ───────────────────────────────────────────────────────

export type ClickUpStatus =
  | { state: "not_configured" }
  | { state: "unverified" }
  | { state: "connected"; username: string };

/** Store a ClickUp personal token in the OS keychain (never read back). */
export const setClickupToken = (token: string): Promise<void> => invoke("set_clickup_token", { token });
export const clearClickupToken = (): Promise<void> => invoke("clear_clickup_token");
export const getClickupStatus = (): Promise<ClickUpStatus> => invoke("get_clickup_status");
export const testClickupConnection = (): Promise<ClickUpStatus> => invoke("test_clickup_connection");

export const getDocsStatus = (): Promise<DocsStatus> => invoke("get_docs_status");

/** All configured docs sources, in the order they were added. */
export const listDocsSources = (): Promise<DocsSource[]> => invoke("list_docs_sources");

/** Add a source from a GitHub URL (owner/repo[/tree/branch]); name defaults to the repo. */
export const addDocsSource = (url: string, name?: string): Promise<DocsSource> =>
  invoke("add_docs_source", { url, name: name ?? null });

export const renameDocsSource = (sourceId: string, name: string): Promise<DocsSource> =>
  invoke("rename_docs_source", { sourceId, name });

/** Remove a source along with its cached tree. */
export const removeDocsSource = (sourceId: string): Promise<void> =>
  invoke("remove_docs_source", { sourceId });

/** One file that matched a docs search, with its best-matching section. */
export type DocHit = {
  sourceId: string;
  path: string;
  title: string;
  headingPath: string;
  startLine: number;
  snippet: string;
  /** Other sections of the same file that also matched. */
  more: number;
  /** True when this hit matched by file name or path. */
  nameMatch: boolean;
};

/** `hybrid` when meaning-based search contributed, `keyword` when only words were matched. */
export type DocSearchResult = { mode: "keyword" | "hybrid"; hits: DocHit[] };

export const searchDocs = (query: string, sourceId?: string, limit?: number): Promise<DocSearchResult> =>
  invoke("search_docs", { query, sourceId: sourceId ?? null, limit: limit ?? null });

export type IndexStats = { indexed: number; skipped: number; removed: number };

/** Re-read one source (or all) into the search index. */
export const reindexDocs = (sourceId?: string): Promise<IndexStats> =>
  invoke("reindex_docs", { sourceId: sourceId ?? null });

/** Sync one source (or rescan a local folder), re-index it, and start embedding. */
export const resyncDocsSource = (sourceId: string): Promise<IndexStats> =>
  invoke("resync_docs_source", { sourceId });

export type DocsGpuDevice = "gpu" | "cpu";

export type DocsGpuStatus = {
  serverSet: boolean;
  enabled: boolean;
  modelPresent: boolean;
  device: DocsGpuDevice | null;
  error: string | null;
};

/** Open the native file picker in Rust to choose `llama-server` for GPU indexing. */
export const chooseGpuServer = (): Promise<DocsGpuStatus> => invoke("choose_gpu_server");

export const setDocsGpu = (enabled: boolean): Promise<DocsGpuStatus> =>
  invoke("set_docs_gpu", { enabled });

export const clearGpuServer = (): Promise<DocsGpuStatus> => invoke("clear_gpu_server");

export const getDocsGpuStatus = (): Promise<DocsGpuStatus> => invoke("gpu_status");

export type SourceIndexStatus = {
  sourceId: string;
  files: number;
  chunks: number;
  /** Sections that also have a meaning vector. */
  embedded: number;
  indexedAt: string;
};

export const docsIndexStatus = (): Promise<SourceIndexStatus[]> => invoke("docs_index_status");

export type SemanticStatus = { enabled: boolean; modelPresent: boolean; model: string };

export const getSemanticSearch = (): Promise<SemanticStatus> => invoke("get_semantic_search");

export const setSemanticSearch = (enabled: boolean): Promise<SemanticStatus> =>
  invoke("set_semantic_search", { enabled });

// ── Per-task doc links (F9) ──────────────────────────────────────────────────

/** `url`: a web link. `doc`: a document in a docs source, opened in the Docs page. */
export type DocLinkKind = "url" | "doc";

/** An app-owned link on one task, keyed by the owning tracker (its module id) and task id. */
export type DocLink = {
  id: string;
  tracker: ModuleId;
  taskId: string;
  kind: DocLinkKind;
  url: string | null;
  sourceId: string | null;
  docPath: string | null;
  title: string | null;
  note: string | null;
  tags: string[];
  createdAt: string;
  updatedAt: string;
};

/** A new or edited link. `url` for web links; `sourceId` + `docPath` for doc links. */
export type DocLinkInput = {
  kind: DocLinkKind;
  url?: string | null;
  sourceId?: string | null;
  docPath?: string | null;
  title?: string | null;
  note?: string | null;
  tags: string[];
};

export const listDocLinks = (tracker: ModuleId, taskId: string): Promise<DocLink[]> =>
  invoke("list_doc_links", { tracker, taskId });
export const createDocLink = (tracker: ModuleId, taskId: string, input: DocLinkInput): Promise<DocLink> =>
  invoke("create_doc_link", { tracker, taskId, input });
/** Replaces the link's target, title, note and tags. */
export const updateDocLink = (id: string, input: DocLinkInput): Promise<DocLink> =>
  invoke("update_doc_link", { id, input });
export const deleteDocLink = (id: string): Promise<void> => invoke("delete_doc_link", { id });

// ── Chat catch-up board (provider-neutral: Slack, Teams) ─────────────────────

/** One unread conversation. `latestTs` is the provider's id for its newest unread message. */
export type ChatConversation = {
  id: string;
  kind: "channel" | "dm" | "group_dm";
  name: string | null;
  partnerUserId: string | null;
  unreadCount: number;
  hasMention: boolean;
  unreadThreads: number;
  latestTs: string | null;
  latestSnippet: string | null;
};

/** One cached unread message. `ts` is the provider's message id (Slack ts, Graph message id). */
export type ChatMessage = {
  conversationId: string;
  ts: string;
  threadTs: string | null;
  userId: string | null;
  userName: string | null;
  userAvatar: string | null;
  text: string | null;
  isMention: boolean;
  linearIdentifier: string | null;
  linearIssueId: string | null;
  createdAt: string;
};

export type ChatThread = {
  conversationId: string;
  conversationName: string | null;
  threadTs: string;
  unreadReplies: number;
  hasMention: boolean;
  latestTs: string;
};

export type ChatCatchup = {
  conversations: ChatConversation[];
  mentions: ChatMessage[];
  threads: ChatThread[];
  lastSyncedAt: string | null;
};

export type ChatSyncSummary = { synced: boolean; conversationCount: number; unreadTotal: number };

// ── Slack catch-up board (Phase 2, iter 1) ───────────────────────────────────

export type SlackStatus =
  | { state: "not_configured" }
  | { state: "unverified" }
  | { state: "connected"; workspaceName: string | null; userName: string };

export type SlackConversation = ChatConversation;
export type SlackMessage = ChatMessage;
export type SlackThread = ChatThread;
export type SlackCatchup = ChatCatchup;
export type SlackSyncSummary = ChatSyncSummary;
export type SlackDeepLink = { app: string; web: string };

export const setSlackCredentials = (token: string, cookie?: string | null): Promise<void> =>
  invoke("set_slack_credentials", { token, cookie: cookie ?? null });
export const detectSlackCredentials = (): Promise<SlackStatus> => invoke("detect_slack_credentials");
export const clearSlackToken = (): Promise<void> => invoke("clear_slack_token");
export const getSlackStatus = (): Promise<SlackStatus> => invoke("get_slack_status");
export const testSlackConnection = (): Promise<SlackStatus> => invoke("test_slack_connection");
export const syncSlackCatchup = (): Promise<SlackSyncSummary> => invoke("sync_slack_catchup");
export const getSlackCatchup = (): Promise<SlackCatchup> => invoke("get_slack_catchup");
export const getSlackConversationMessages = (conversationId: string): Promise<SlackMessage[]> =>
  invoke("get_slack_conversation_messages", { conversationId });
export const slackDeepLink = (conversationId: string, ts?: string | null): Promise<SlackDeepLink> =>
  invoke("slack_deep_link", { conversationId, ts: ts ?? null });

// ── Microsoft Teams (chat provider; read-only chats) ─────────────────────────

export type TeamsStatus =
  | { state: "not_configured" }
  | { state: "unverified" }
  | { state: "connected"; userName: string };

/** Shown to the user during the device-code sign-in; the device code itself stays in Rust. */
export type TeamsDeviceCode = {
  userCode: string;
  verificationUri: string;
  expiresIn: number;
  interval: number;
  message: string | null;
};

export type TeamsSignInPoll =
  | { state: "pending"; interval: number }
  | { state: "connected"; userName: string };

export const startTeamsSignIn = (clientId: string, tenant?: string | null): Promise<TeamsDeviceCode> =>
  invoke("start_teams_sign_in", { clientId, tenant: tenant ?? null });
export const pollTeamsSignIn = (): Promise<TeamsSignInPoll> => invoke("poll_teams_sign_in");
export const cancelTeamsSignIn = (): Promise<void> => invoke("cancel_teams_sign_in");
export const clearTeamsAccount = (): Promise<void> => invoke("clear_teams_account");
export const getTeamsStatus = (): Promise<TeamsStatus> => invoke("get_teams_status");
export const testTeamsConnection = (): Promise<TeamsStatus> => invoke("test_teams_connection");
export const syncTeamsCatchup = (): Promise<ChatSyncSummary> => invoke("sync_teams_catchup");
export const getTeamsCatchup = (): Promise<ChatCatchup> => invoke("get_teams_catchup");
export const getTeamsChatMessages = (conversationId: string): Promise<ChatMessage[]> =>
  invoke("get_teams_chat_messages", { conversationId });
/** An https://teams.microsoft.com/ link to a chat, or to one message in it. */
export const teamsOpenLink = (conversationId: string, messageId?: string | null): Promise<string> =>
  invoke("teams_open_link", { conversationId, messageId: messageId ?? null });

// ---- Report generators (daily scrum / weekly review) ----

export type LlmConfig = {
  baseUrl: string;
  model: string;
  hasApiKey: boolean;
};

/** A section a report can include; only those whose modules are active are listed. */
export type ReportSection = { id: string; label: string; group: string; selected: boolean };

export type ReportKind = "daily" | "weekly";

/** Frontend-computed window (all Dhaka/workday math lives in reportWindow.ts). */
export type ReportWindowArgs = {
  kind: ReportKind;
  /** UTC instant lower bound (ISO 8601). */
  since: string;
  /** Human label for the window start, e.g. "Thursday" or "July 20". */
  sinceLabel: string;
  /** Today's Dhaka date, YYYY-MM-DD. */
  today: string;
  /** Header date, e.g. "Saturday, July 26". */
  titleDate: string;
};

export type ReportResult = {
  /** Deterministic markdown facts — always present. */
  factSheet: string;
  /** LLM prose; null when no endpoint is configured or the pass failed. */
  llmText: string | null;
  /** Sanitized reason the LLM pass failed, if it did. */
  llmError: string | null;
  model: string | null;
};

/** Payload of the `report:token` Tauri event emitted while streaming. */
export type ReportTokenEvent = { genId: number; token: string };

export const getLlmConfig = (): Promise<LlmConfig | null> => invoke("get_llm_config");
export const setLlmConfig = (
  baseUrl: string,
  model: string,
  apiKey?: string | null,
): Promise<LlmConfig> => invoke("set_llm_config", { baseUrl, model, apiKey: apiKey ?? null });
export const getReportSections = (kind: ReportKind): Promise<ReportSection[]> =>
  invoke("get_report_sections", { kind });
export const setReportSections = (kind: ReportKind, ids: string[]): Promise<ReportSection[]> =>
  invoke("set_report_sections", { kind, ids });
export const cancelReport = (genId: number): Promise<void> => invoke("cancel_report", { genId });
export const clearLlmConfig = (): Promise<void> => invoke("clear_llm_config");
export const testLlmConnection = (): Promise<string[]> => invoke("test_llm_connection");
export const generateReport = (args: ReportWindowArgs, genId: number): Promise<ReportResult> =>
  invoke("generate_report", { args, genId });

// ── Google (multi-account + Calendar; read-only) ─────────────────────────────

export type GoogleConnection = "connected" | "unverified" | "not_configured";

export type GoogleAccountStatus = {
  id: string;
  state: GoogleConnection;
  email: string | null;
  scopes: string[];
  /** Google modules currently assigned to this account. */
  services: ModuleId[];
  /** Assigned and enabled Google modules whose scopes this account's grant lacks. */
  reconnect: ModuleId[];
};

/** Connection state plus what Settings shows. Secrets never cross IPC. */
export type GoogleStatus = {
  clientId: string | null;
  hasClientSecret: boolean;
  accounts: GoogleAccountStatus[];
};

export type SyncErrorKind =
  | "auth"
  | "forbidden"
  | "network"
  | "rate_limited"
  | "not_configured"
  | "api"
  | "workspace_changed"
  | "internal";

export type AccountSyncResult = {
  accountId: string;
  email: string | null;
  ok: boolean;
  error: SyncErrorKind | null;
  message: string | null;
};

export type GoogleCalendarInfo = {
  accountId: string;
  accountEmail: string | null;
  id: string;
  name: string;
  color: string | null;
  isPrimary: boolean;
  accessRole: string | null;
  selected: boolean;
};

export type GoogleCalendarList = { calendars: GoogleCalendarInfo[]; lastSyncedAt: string | null };

export type CalendarSyncSummary = {
  calendars: number;
  events: number;
  accounts: AccountSyncResult[];
};

/** A cached, read-only Google Calendar event. Days are Asia/Dhaka (YYYY-MM-DD, last day inclusive);
 *  startAt/endAt are UTC RFC 3339 for timed events and dates (end exclusive) for all-day ones. */
export type GoogleEvent = {
  accountId: string;
  accountEmail: string | null;
  id: string;
  calendarId: string;
  calendarName: string;
  calendarColor: string | null;
  title: string;
  description: string | null;
  location: string | null;
  htmlLink: string | null;
  meetLink: string | null;
  allDay: boolean;
  startAt: string;
  endAt: string;
  startDay: string;
  endDay: string;
  attendeeCount: number;
};

export const getGoogleStatus = (): Promise<GoogleStatus> => invoke("get_google_status");
/** The secret is only sent when the user typed one; an empty value keeps the stored secret. */
export const setGoogleClient = (clientId: string, clientSecret?: string | null): Promise<void> =>
  invoke("set_google_client", { clientId, clientSecret: clientSecret || null });
/** Opens the system browser and resolves once consent finishes (up to 5 minutes). */
export const googleSignIn = (services: ModuleId[], reconnectAccountId?: string | null): Promise<void> =>
  invoke("google_sign_in", { services, reconnectAccountId: reconnectAccountId ?? null });
export const cancelGoogleSignIn = (): Promise<void> => invoke("cancel_google_sign_in");
export const googleSignOut = (accountId: string): Promise<void> => invoke("google_sign_out", { accountId });
export const setGoogleAccountService = (accountId: string, module: ModuleId, enabled: boolean): Promise<void> =>
  invoke("set_google_account_service", { accountId, module, enabled });
export const listGoogleCalendars = (): Promise<GoogleCalendarList> => invoke("list_google_calendars");
export const setGoogleCalendars = (accountId: string, ids: string[]): Promise<void> =>
  invoke("set_google_calendars", { accountId, ids });
export const syncGoogleCalendar = (): Promise<CalendarSyncSummary> => invoke("sync_google_calendar");
/** Events touching [start, end) (Dhaka days). */
export const listGoogleEvents = (start: string, end: string): Promise<GoogleEvent[]> =>
  invoke("list_google_events", { start, end });

// ── Google Tasks (a tracker cached in SQLite, edited at Google) ──────────────

/** A Google task in the neutral row shape (team = task list; two statuses; no assignee, priority or labels). */
export type GoogleTask = IssueListItem & { position: number; listName: string };
export type GoogleTaskDetail = GoogleTask & {
  statuses: WorkflowState[];
  subtasks: GoogleTask[];
  parent: { id: string; identifier: string; title: string } | null;
};
/** What a new task needs; the fields Google Tasks has. `listId` is a task list id. */
export type NewTask = {
  listId: string;
  title: string;
  description?: string | null;
  dueDate?: string | null;
  statusId?: string | null;
  parentId?: string | null;
};

export const syncGoogleTasks = (): Promise<{ lists: number; tasks: number }> => invoke("sync_google_tasks");
export const listGoogleTasks = (args: IssueFilters): Promise<GoogleTask[]> => invoke("list_google_tasks", { args });
export const listGoogleTasksCalendar = (args: { start: string; end: string } & IssueFilters): Promise<GoogleTask[]> =>
  invoke("list_google_tasks_calendar", { args });
export const listGoogleTasksUnscheduled = (args: IssueFilters): Promise<GoogleTask[]> =>
  invoke("list_google_tasks_unscheduled", { args });
export const listGoogleTasksFilterOptions = (): Promise<FilterOptions> => invoke("list_google_tasks_filter_options");
export const listGoogleTasksStatuses = (): Promise<WorkflowState[]> => invoke("list_google_tasks_statuses");
export const getGoogleTaskDetail = (id: string): Promise<GoogleTaskDetail> => invoke("get_google_task_detail", { id });
export const createGoogleTask = (input: NewTask): Promise<GoogleTask> => invoke("create_google_task", { input });
/** The neutral patch is accepted; Rust applies only the fields Google Tasks has. */
export const updateGoogleTask = (id: string, patch: UpdateIssuePatch): Promise<GoogleTask> =>
  invoke("update_google_task", { id, patch });
export const deleteGoogleTask = (id: string): Promise<void> => invoke("delete_google_task", { id });

/** A Drive folder or shared drive the user can pick as a docs source. `location` is `folder/<id>` or `drive/<id>`. */
export type GoogleDriveFolder = { location: string; name: string };

/**
 * Folders to pick from for `accountId`: no parent/search lists shared drives and top-level folders;
 * `parent` (a `location`) lists its sub-folders; `search` finds folders by name. Bounded in Rust.
 */
export const listGoogleDriveFolders = (
  accountId?: string | null,
  parent?: string | null,
  search?: string | null,
): Promise<GoogleDriveFolder[]> =>
  invoke("list_google_drive_folders", {
    accountId: accountId ?? null,
    parent: parent ?? null,
    search: search ?? null,
  });

/** Add a picked Drive folder as a docs source; Rust checks it with `accountId`. */
export const addGdriveDocsSource = (
  accountId: string | null,
  location: string,
  name?: string,
): Promise<DocsSource> =>
  invoke("add_gdrive_docs_source", { accountId, location, name: name ?? null });

/** Where a cached Drive document opens in Google (`null` for a folder). */
export const getGdriveDocLink = (sourceId: string, path: string): Promise<string | null> =>
  invoke("get_gdrive_doc_link", { sourceId, path });
// ── Google Chat and Gmail (read-only "needs my attention") ───────────────────

/** Google Chat reuses the chat board's row shapes. */
export const syncGoogleChat = (): Promise<ChatSyncSummary> => invoke("sync_google_chat");
export const getGoogleChatCatchup = (): Promise<ChatCatchup> => invoke("get_google_chat_catchup");
export const getGoogleChatMessages = (conversationId: string): Promise<ChatMessage[]> =>
  invoke("get_google_chat_messages", { conversationId });
/** An https://chat.google.com/ link to a space or DM. */
export const googleChatOpenLink = (conversationId: string): Promise<string> =>
  invoke("google_chat_open_link", { conversationId });

export type GmailCategory = "primary" | "updates" | "promotions" | "social" | "forums";

/** One unread inbox thread, shown by its newest message. */
export type GmailThread = {
  accountId: string;
  accountEmail: string | null;
  threadId: string;
  fromName: string | null;
  fromAddr: string | null;
  subject: string;
  snippet: string;
  /** Received time of the newest message, epoch milliseconds. */
  dateMs: number;
  category: GmailCategory;
  important: boolean;
  starred: boolean;
  messageCount: number;
};

export type GmailInbox = { threads: GmailThread[]; lastSyncedAt: string | null };

/** One cached message of a thread. `bodyText` is plain text from an untrusted sender. */
export type GmailMessage = {
  id: string;
  fromName: string | null;
  fromAddr: string | null;
  toAddrs: string[];
  ccAddrs: string[];
  subject: string;
  snippet: string;
  dateMs: number;
  bodyText: string | null;
  unread: boolean;
  sent: boolean;
};

export type GmailCatchUp = {
  accountId: string;
  email: string | null;
  remaining: number;
};

export type GmailSyncSummary = {
  unreadThreads: number;
  incremental: boolean;
  accounts: AccountSyncResult[];
  catchingUp: GmailCatchUp[];
  rateLimited: boolean;
};

export const syncGmail = (): Promise<GmailSyncSummary> => invoke("sync_gmail");

export type MailTag = "personal" | "important" | "can_wait";
export type MailSortGroup = { sender: string; tag: MailTag | "none"; count: number; subject: string };
export type MailSortAccount = {
  accountId: string;
  email: string;
  /** Only personal Gmail addresses can be sorted. */
  personal: boolean;
  on: boolean;
  cleanupDone: boolean;
  preview: MailSortGroup[];
};
export const getMailSort = (): Promise<MailSortAccount[]> => invoke("get_mail_sort");
export const setMailSort = (accountId: string, on: boolean): Promise<void> =>
  invoke("set_mail_sort", { accountId, on });
/** Tags one batch for the preview; resolves to how many threads are left. */
export const previewMailSort = (accountId: string): Promise<number> =>
  invoke("preview_mail_sort", { accountId });
export const setMailSortSender = (accountId: string, sender: string, tag: MailTag): Promise<void> =>
  invoke("set_mail_sort_sender", { accountId, sender, tag });
export const applyMailSort = (accountId: string): Promise<number> =>
  invoke("apply_mail_sort", { accountId });
export const listGmailInbox = (): Promise<GmailInbox> => invoke("list_gmail_inbox");
/** The cached messages of one thread, oldest first. */
export const getGmailThread = (accountId: string, threadId: string): Promise<GmailMessage[]> =>
  invoke("get_gmail_thread", { accountId, threadId });
/** Threads sent to the owner that still wait for an answer, newest first (at most 50). */
export const listUnansweredMail = (): Promise<GmailThread[]> => invoke("list_unanswered_mail");
/** An https://mail.google.com/ link to a thread for `accountId` (using `authuser=<email>`). */
export const gmailOpenLink = (accountId: string, threadId: string): Promise<string> =>
  invoke("gmail_open_link", { accountId, threadId });

export type ModuleId =
  | "linear"
  | "github"
  | "slack"
  | "llm"
  | "docs"
  | "reports"
  | "news"
  | "link-previews"
  | "local-tasks"
  | "bitbucket"
  | "clickup"
  | "teams"
  | "gitlab"
  | "google-calendar"
  | "jira"
  | "google-drive"
  | "google-chat"
  | "gmail"
  | "google-classroom"
  | "google-tasks"
  | "files";

export type Capability =
  | "tracker"
  | "notifications"
  | "code-host"
  | "docs-source"
  | "chat"
  | "llm"
  | "calendar"
  | "mail";

export type ModuleInfo = {
  id: ModuleId;
  kind: "provider" | "feature";
  enabled: boolean;
  available: boolean;
  missing: Capability[];
};

/** Screens that can be switched off on top of their module; ids are view ids. */
export type ScreenId = "list";

/** One screen switch scoped to the integration that provides it. */
export type ScreenSwitch = { module: ModuleId; screen: ScreenId };

export type ModulesView = { onboarded: boolean; modules: ModuleInfo[]; disabledScreens: ScreenSwitch[] };

export const listModules = (): Promise<ModulesView> => invoke("list_modules");

export const setEnabledModules = (ids: ModuleId[]): Promise<ModulesView> =>
  invoke("set_enabled_modules", { ids });

export const setDisabledScreens = (screens: ScreenSwitch[]): Promise<ModulesView> =>
  invoke("set_disabled_screens", { screens });

export const removeModuleData = (id: ModuleId): Promise<void> =>
  invoke("remove_module_data", { id });

// ── Local tasks (a tracker kept in SQLite) ───────────────────────────────────

export type LocalSpace = { id: string; name: string; position: number };
export type LocalList = { id: string; spaceId: string; name: string; key: string; position: number };
export type LocalStatusCategory = "backlog" | "unstarted" | "started" | "completed" | "canceled";
/** A workflow status; `scopeId` is the space (or list override) that owns it. */
export type LocalStatus = {
  id: string;
  scopeId: string;
  name: string;
  category: LocalStatusCategory;
  color: string;
  position: number;
};
export type LocalSprint = {
  id: string;
  spaceId: string;
  number: number;
  name: string;
  startDate: string | null;
  endDate: string | null;
};
export type LocalLabel = { id: string; name: string; color: string };
export type LocalTree = {
  spaces: LocalSpace[];
  lists: LocalList[];
  statuses: LocalStatus[];
  sprints: LocalSprint[];
  labels: LocalLabel[];
};

/** A local task in the neutral row shape (team = list, project = space, cycle = sprint) plus local fields. */
export type LocalTask = IssueListItem & {
  startDate: string | null;
  spaceId: string;
  sprintId: string | null;
  position: number;
  listName: string;
  checklistDone: number;
  checklistTotal: number;
};
export type LocalChecklistItem = { id: string; taskId: string; body: string; done: boolean; position: number };
export type LocalComment = { id: string; taskId: string; body: string; createdAt: string; updatedAt: string };
export type LocalAttachment = { id: string; taskId: string; title: string; url: string; createdAt: string };
export type LocalTaskDetail = LocalTask & {
  statuses: LocalStatus[];
  subtasks: LocalTask[];
  checklist: LocalChecklistItem[];
  relations: Relation[];
  comments: LocalComment[];
  attachments: LocalAttachment[];
  parent: { id: string; identifier: string; title: string } | null;
};
export type LocalStatusInput = { id?: string | null; name: string; category: LocalStatusCategory; color: string };
export type CreateLocalTaskInput = {
  listId: string;
  title: string;
  description?: string | null;
  statusId?: string | null;
  priority?: number;
  assignedToMe?: boolean;
  startDate?: string | null;
  dueDate?: string | null;
  estimate?: number | null;
  parentId?: string | null;
  sprintId?: string | null;
  labelIds?: string[];
};
/** The neutral patch plus local-only fields. */
export type LocalTaskPatch = UpdateIssuePatch & { startDate?: string | null; position?: number };
export type LocalBackupStatus = { folder: string; latest: string | null; count: number };
export type LocalImportResult = { imported: number; skipped: number };

export const listLocalTree = (): Promise<LocalTree> => invoke("list_local_tree");
export const createLocalSpace = (name: string): Promise<LocalSpace> => invoke("create_local_space", { name });
export const renameLocalSpace = (id: string, name: string): Promise<void> => invoke("rename_local_space", { id, name });
export const deleteLocalSpace = (id: string): Promise<void> => invoke("delete_local_space", { id });
export const createLocalList = (spaceId: string, name: string, key: string): Promise<LocalList> =>
  invoke("create_local_list", { spaceId, name, key });
export const updateLocalList = (id: string, name?: string | null, key?: string | null): Promise<LocalList> =>
  invoke("update_local_list", { id, name: name ?? null, key: key ?? null });
export const deleteLocalList = (id: string): Promise<void> => invoke("delete_local_list", { id });
/** Replace a space's workflow or a list's override; an empty list clears a list override. */
export const setLocalStatuses = (scopeId: string, statuses: LocalStatusInput[]): Promise<LocalStatus[]> =>
  invoke("set_local_statuses", { scopeId, statuses });
export const createLocalSprint = (
  spaceId: string,
  name: string,
  startDate: string | null,
  endDate: string | null,
): Promise<LocalSprint> => invoke("create_local_sprint", { spaceId, name, startDate, endDate });
export const updateLocalSprint = (
  id: string,
  name: string,
  startDate: string | null,
  endDate: string | null,
): Promise<void> => invoke("update_local_sprint", { id, name, startDate, endDate });
export const deleteLocalSprint = (id: string): Promise<void> => invoke("delete_local_sprint", { id });
export const createLocalLabel = (name: string, color: string): Promise<LocalLabel> =>
  invoke("create_local_label", { name, color });
export const deleteLocalLabel = (id: string): Promise<void> => invoke("delete_local_label", { id });
export const listLocalTasks = (args: IssueFilters): Promise<LocalTask[]> => invoke("list_local_tasks", { args });
export const listLocalCalendar = (args: { start: string; end: string } & IssueFilters): Promise<LocalTask[]> =>
  invoke("list_local_calendar", { args });
export const listLocalUnscheduled = (args: IssueFilters): Promise<LocalTask[]> =>
  invoke("list_local_unscheduled", { args });
export const listLocalFilterOptions = (): Promise<FilterOptions> => invoke("list_local_filter_options");
export const listLocalStatuses = (): Promise<WorkflowState[]> => invoke("list_local_statuses");
export const getLocalTaskDetail = (id: string): Promise<LocalTaskDetail> => invoke("get_local_task_detail", { id });
export const createLocalTask = (input: CreateLocalTaskInput): Promise<LocalTask> =>
  invoke("create_local_task", { input });
export const updateLocalTask = (id: string, patch: LocalTaskPatch): Promise<LocalTask> =>
  invoke("update_local_task", { id, patch });
export const deleteLocalTask = (id: string): Promise<void> => invoke("delete_local_task", { id });
export const addLocalChecklistItem = (taskId: string, body: string): Promise<LocalChecklistItem> =>
  invoke("add_local_checklist_item", { taskId, body });
export const updateLocalChecklistItem = (
  id: string,
  change: { body?: string; done?: boolean },
): Promise<LocalChecklistItem> =>
  invoke("update_local_checklist_item", { id, body: change.body ?? null, done: change.done ?? null });
export const deleteLocalChecklistItem = (id: string): Promise<void> => invoke("delete_local_checklist_item", { id });
export const addLocalComment = (taskId: string, body: string): Promise<LocalComment> =>
  invoke("add_local_comment", { taskId, body });
export const updateLocalComment = (id: string, body: string): Promise<LocalComment> =>
  invoke("update_local_comment", { id, body });
export const deleteLocalComment = (id: string): Promise<void> => invoke("delete_local_comment", { id });
export const addLocalAttachment = (taskId: string, url: string, title?: string | null): Promise<LocalAttachment> =>
  invoke("add_local_attachment", { taskId, url, title: title ?? null });
export const deleteLocalAttachment = (id: string): Promise<void> => invoke("delete_local_attachment", { id });
/** `kind`: "blocks" | "related" to create; delete also accepts "blocked_by" (as seen from `taskId`). */
export const createLocalRelation = (taskId: string, relatedId: string, kind: "blocks" | "related"): Promise<void> =>
  invoke("create_local_relation", { taskId, relatedId, kind });
export const deleteLocalRelation = (taskId: string, relatedId: string, kind: string): Promise<void> =>
  invoke("delete_local_relation", { taskId, relatedId, kind });
/** Write today's automatic backup if missing (`today` = Dhaka date) and report the backups folder. */
export const ensureLocalTasksBackup = (today: string): Promise<LocalBackupStatus> =>
  invoke("ensure_local_tasks_backup", { today });
/** Save a backup via the native save dialog; false when cancelled. */
export const exportLocalTasksBackup = (today: string): Promise<boolean> =>
  invoke("export_local_tasks_backup", { today });
/** Replace all local tasks from a backup picked in the native open dialog; false when cancelled. */
export const restoreLocalTasksBackup = (): Promise<boolean> => invoke("restore_local_tasks_backup");
/** One-way copy of a Linear team's cached issues into a local list. */
export const importLinearToLocal = (teamId: string, listId: string): Promise<LocalImportResult> =>
  invoke("import_linear_to_local", { teamId, listId });

// ── Jira Cloud tracker (read-only) ──────────────────────────────────────────
// Tasks come back in the neutral shapes the Issues, Calendar and Dependencies
// screens already read; ids carry the `jr_` prefix. The API token never returns.

export type JiraStatus = {
  state: "not_configured" | "unverified" | "connected";
  /** The verified account's display name. */
  name: string | null;
  site: string | null;
  email: string | null;
  projectKeys: string[];
};
export type JiraProject = { id: string; key: string; name: string };
export type JiraComment = {
  id: string;
  author: string | null;
  /** Markdown, converted from Jira's document format in Rust. */
  body: string;
  createdAt: string;
  updatedAt: string | null;
};
export type JiraChild = {
  id: string;
  identifier: string;
  title: string;
  stateName: string | null;
  stateType: string;
  stateColor: string;
};
export type JiraDetail = Issue & {
  labels: Label[];
  issueType: string | null;
  reporterName: string | null;
  parent: { id: string; identifier: string; title: string } | null;
  subtasks: JiraChild[];
  relations: Relation[];
  comments: JiraComment[];
};
/** "live" was just fetched from Jira; "cache" is the last copy (offline or rate limited). */
export type JiraDetailResult = { source: "live" | "cache"; detail: JiraDetail };

/** Site (`https://<name>.atlassian.net`) and email are saved as settings, the token in the keychain. */
export const setJiraCredentials = (site: string, email: string, token: string): Promise<void> =>
  invoke("set_jira_credentials", { site, email, token });
export const clearJiraCredentials = (): Promise<void> => invoke("clear_jira_credentials");
/** Whether closing the window keeps Astryn running in the tray. */
export const getKeepRunning = (): Promise<boolean> => invoke("get_keep_running");
/** Resolves to the setting as it now is: still off when the desktop has no tray. */
export const setKeepRunning = (on: boolean): Promise<boolean> => invoke("set_keep_running", { on });

export const getJiraStatus = (): Promise<JiraStatus> => invoke("get_jira_status");
export const testJiraConnection = (): Promise<JiraStatus> => invoke("test_jira_connection");
export const listJiraProjects = (): Promise<JiraProject[]> => invoke("list_jira_projects");
export const setJiraProjects = (keys: string[]): Promise<string[]> => invoke("set_jira_projects", { keys });
export const syncJira = (full = false): Promise<SyncResult> => invoke("sync_jira", { full });
export type JiraSpaceBoards = {
  projectKey: string;
  boards: { id: string; name: string }[];
  /** The board id the owner picked, if any. */
  chosen: string | null;
};
export const getJiraBoards = (): Promise<JiraSpaceBoards[]> => invoke("get_jira_boards");
export const setJiraBoard = (projectKey: string, boardId: string | null): Promise<void> =>
  invoke("set_jira_board", { projectKey, boardId });
export const listJiraTasks = (args: IssueFilters): Promise<IssueListItem[]> => invoke("list_jira_tasks", { args });
export const listJiraCalendar = (args: { start: string; end: string } & IssueFilters): Promise<CalendarIssue[]> =>
  invoke("list_jira_calendar", { args });
export const listJiraUnscheduled = (args: IssueFilters): Promise<CalendarIssue[]> =>
  invoke("list_jira_unscheduled", { args });
export const listJiraFilterOptions = (): Promise<FilterOptions> => invoke("list_jira_filter_options");
export const listJiraStatuses = (): Promise<WorkflowState[]> => invoke("list_jira_statuses");
export const listJiraUsers = (): Promise<User[]> => invoke("list_jira_users");
export const getJiraMe = (): Promise<Me | null> => invoke("get_jira_me");
export const getJiraIssueDetail = (id: string): Promise<JiraDetailResult> => invoke("get_jira_issue_detail", { id });

// ---- Local assistant (llama.cpp router on this computer) ----

export type AssistantRouterState =
  | "off"
  | "down"
  | "ready"
  | "unauthorized"
  | "error"
  /* Only when the desktop's model answers for this computer. */
  | "desktopOff"
  | "desktopOffline"
  | "desktopBusy"
  | "pairAgain";

export type AssistantStatus = {
  enabled: boolean;
  configured: boolean;
  router: AssistantRouterState;
  ourModel: string | null;
  ourModelLoaded: boolean;
  otherModel: string | null;
  /** True when the desktop's model answers for this computer. */
  remote?: boolean;
};

export type RemoteModelSettings = { on: boolean; host: string | null; paired: boolean };

export const getRemoteModel = (): Promise<RemoteModelSettings> => invoke("get_remote_model");
export const setRemoteModelOn = (on: boolean): Promise<RemoteModelSettings> =>
  invoke("set_remote_model_on", { on });
export const pairRemoteModel = (host: string, code: string): Promise<RemoteModelSettings> =>
  invoke("pair_remote_model", { host, code });
export const forgetRemoteModel = (): Promise<RemoteModelSettings> => invoke("forget_remote_model");

export type ModelServerRunState = "off" | "starting" | "running" | "outside";

export type ServerModelState = "unloaded" | "loading" | "loaded" | "sleeping" | "failed";

export type ServerModel = {
  id: string;
  state: ServerModelState;
};

export type ModelServerStatus = {
  programSet: boolean;
  modelsSet: boolean;
  modelsName: string | null;
  state: ModelServerRunState;
  error: string | null;
  autostart: boolean;
  models: ServerModel[];
  assistantModel: string | null;
};

export const modelServerStatus = (): Promise<ModelServerStatus> => invoke("model_server_status");
export const startModelServer = (): Promise<ModelServerStatus> => invoke("start_model_server");
export const stopModelServer = (): Promise<ModelServerStatus> => invoke("stop_model_server");
export const chooseLlamaServer = (): Promise<ModelServerStatus> => invoke("choose_llama_server");
export const chooseModelsFile = (): Promise<ModelServerStatus> => invoke("choose_models_file");
export const chooseModelsFolder = (): Promise<ModelServerStatus> => invoke("choose_models_folder");
export const clearLlamaServer = (): Promise<ModelServerStatus> => invoke("clear_llama_server");
export const setModelServerAutostart = (enabled: boolean): Promise<ModelServerStatus> =>
  invoke("set_model_server_autostart", { enabled });
export const loadServerModel = (model: string): Promise<ModelServerStatus> =>
  invoke("load_server_model", { model });
export const unloadServerModel = (model: string): Promise<ModelServerStatus> =>
  invoke("unload_server_model", { model });
export const setAssistantModel = (model: string): Promise<ModelServerStatus> =>
  invoke("set_assistant_model", { model });

export type LangfuseStatus = {
  enabled: boolean;
  host: string;
  publicKey: string;
  hasSecretKey: boolean;
  lastError: string | null;
};

export const getLangfuseSettings = (): Promise<LangfuseStatus> => invoke("get_langfuse_settings");
/** An empty key keeps the stored one. */
export const setLangfuseSettings = (settings: {
  enabled: boolean;
  host: string;
  publicKey: string;
  secretKey: string;
}): Promise<LangfuseStatus> => invoke("set_langfuse_settings", settings);
export const sendLangfuseTestTrace = (): Promise<string> => invoke("send_langfuse_test_trace");
export const removeLangfuseKeys = (): Promise<LangfuseStatus> => invoke("remove_langfuse_keys");

export type AssistantSettings = {
  enabled: boolean;
  briefTimes: string[];
  idleMinutes: number;
  calendarWrite: boolean;
  /** Lets the assistant send, label and archive mail; asks Google for that. */
  gmailWrite: boolean;
  chatWrite: boolean;
  checkMinutes: number;
};

export type AssistantBrief = {
  day: string;
  content: string;
  byModel: boolean;
  createdAt: string;
};

export type RankedItem = {
  key: string;
  version: string;
  source: "ticket" | "meeting" | "pr" | "mail" | "chat";
  context: string;
  title: string;
  detail: string;
  rank: number;
  sortAt: string;
  priority: string | null;
  reason: string | null;
  action: string | null;
  labelled: boolean | null;
};

export type LabelStats = {
  labelled: number;
  missedUrgent: number;
  falseAlarms: number;
  unscored: number;
};

export const MAIN_CHANNEL_ID = 1;

export type AssistantChannel = {
  id: number;
  name: string;
  purpose: string;
  lastMessage: string | null;
  lastRole: "user" | "assistant" | null;
  lastAt: string | null;
  unread: boolean;
};

export type AssistantMessage = {
  id: number;
  role: string;
  content: string;
  createdAt: string;
  activity?: ActivityStep[] | null;
  contextUsed?: number | null;
  contextMax?: number | null;
};

export type AssistantMemory = {
  id: number;
  text: string;
  createdAt: string;
};

export type AssistantReminder = {
  id: number;
  text: string;
  dueAt: string;
  notifiedAt: string | null;
  doneAt: string | null;
  createdAt: string;
};

export type AssistantApproval = {
  id: number;
  kind: string;
  payload: string;
  summary: string;
  status: string;
  result: string | null;
  createdAt: string;
  decidedAt: string | null;
  digest: string;
};

export const assistantStatus = (): Promise<AssistantStatus> => invoke("assistant_status");
export const getAssistantSettings = (): Promise<AssistantSettings> => invoke("get_assistant_settings");
export const setAssistantSettings = (settings: AssistantSettings): Promise<AssistantSettings> =>
  invoke("set_assistant_settings", { settings });
export const runAssistantBrief = (replace: boolean): Promise<AssistantBrief> =>
  invoke("run_assistant_brief", { replace });
export const getAssistantBrief = (): Promise<AssistantBrief | null> => invoke("get_assistant_brief");
export const listAttention = (): Promise<RankedItem[]> => invoke("list_attention");
export const triageNow = (replace: boolean): Promise<number> => invoke("triage_now", { replace });
export const labelAttention = (itemKey: string, urgent: boolean): Promise<void> =>
  invoke("label_attention", { itemKey, urgent });
export const getLabelStats = (): Promise<LabelStats> => invoke("get_label_stats");
export const assistantSend = (
  channelId: number,
  text: string,
  replace: boolean,
  onEvent: Channel<ChatEvent>,
  file: FilePart | null = null,
): Promise<AssistantMessage> => invoke("assistant_send", { channelId, text, replace, file, onEvent });
export const assistantCancel = (): Promise<void> => invoke("assistant_cancel");
export const assistantHistory = (channelId: number): Promise<AssistantMessage[]> =>
  invoke("assistant_history", { channelId });
export const assistantClearHistory = (): Promise<void> => invoke("assistant_clear_history");
export const listAssistantChannels = (): Promise<AssistantChannel[]> =>
  invoke("list_assistant_channels");
export const createAssistantChannel = (name: string, purpose: string): Promise<AssistantChannel> =>
  invoke("create_assistant_channel", { name, purpose });
export const updateAssistantChannel = (
  id: number,
  name: string,
  purpose: string,
): Promise<AssistantChannel> => invoke("update_assistant_channel", { id, name, purpose });
export const deleteAssistantChannel = (id: number): Promise<void> =>
  invoke("delete_assistant_channel", { id });
export const markAssistantChannelRead = (id: number): Promise<void> =>
  invoke("mark_assistant_channel_read", { id });
export const listAssistantMemories = (): Promise<AssistantMemory[]> => invoke("list_assistant_memories");
export const deleteAssistantMemory = (id: number): Promise<void> => invoke("delete_assistant_memory", { id });

export type SkillInfo = {
  name: string;
  description: string;
};

export type KnowledgeStatus = {
  dataDir: string | null;
  available: boolean;
  pages: number;
  skills: SkillInfo[];
};

export const getKnowledgeStatus = (): Promise<KnowledgeStatus> => invoke("get_knowledge_status");
export const chooseKnowledgeFolder = (): Promise<KnowledgeStatus | null> =>
  invoke("choose_knowledge_folder");
export const clearKnowledgeFolder = (): Promise<void> => invoke("clear_knowledge_folder");
export const listAssistantReminders = (): Promise<AssistantReminder[]> => invoke("list_assistant_reminders");
export const listDoneAssistantReminders = (): Promise<AssistantReminder[]> =>
  invoke("list_done_assistant_reminders");
export const reopenAssistantReminder = (id: number): Promise<void> =>
  invoke("reopen_assistant_reminder", { id });
export const addAssistantReminder = (text: string, dueAt: string): Promise<AssistantReminder> =>
  invoke("add_assistant_reminder", { text, dueAt });
export const completeAssistantReminder = (id: number): Promise<void> =>
  invoke("complete_assistant_reminder", { id });
export const deleteAssistantReminder = (id: number): Promise<void> =>
  invoke("delete_assistant_reminder", { id });
export const listAssistantApprovals = (): Promise<AssistantApproval[]> => invoke("list_assistant_approvals");
export const approveAssistantAction = (id: number, digest: string): Promise<Omit<AssistantApproval, "digest">> =>
  invoke("approve_assistant_action", { id, digest });
export const rejectAssistantAction = (id: number): Promise<Omit<AssistantApproval, "digest">> =>
  invoke("reject_assistant_action", { id });

export type AssistantProject = {
  id: number;
  name: string;
  path: string;
  createdAt: string;
};

export const listAssistantProjects = (): Promise<AssistantProject[]> =>
  invoke("list_assistant_projects");
export const addAssistantProject = (): Promise<AssistantProject | null> =>
  invoke("add_assistant_project");
export const removeAssistantProject = (id: number): Promise<void> =>
  invoke("remove_assistant_project", { id });

export type AssistantSession = {
  id: number;
  projectId: number;
  projectName: string;
  tool: string;
  status: string;
  exitCode: number | null;
  startedAt: string;
  endedAt: string | null;
  branch: string | null;
  changedFiles: number | null;
};

export const listAssistantSessions = (): Promise<AssistantSession[]> =>
  invoke("list_assistant_sessions");

// ---- Phone companion (loopback server behind Tailscale Serve) ----

export type PhoneProblem = "assistant_off" | "no_host" | "port_in_use";

export type PhoneStatus = {
  enabled: boolean;
  host: string;
  running: boolean;
  problem: PhoneProblem | null;
  command: string;
  url: string | null;
};

export type PhonePairingCode = {
  code: string;
  expiresInSeconds: number;
};

export type PhoneDevice = {
  id: number;
  name: string;
  createdAt: string;
  lastUsedAt: string;
  notifications: boolean;
};

export const getPhoneStatus = (): Promise<PhoneStatus> => invoke("get_phone_status");
export const setPhoneAccess = (enabled: boolean, host: string): Promise<PhoneStatus> =>
  invoke("set_phone_access", { enabled, host });
export const startPhonePairing = (): Promise<PhonePairingCode> => invoke("start_phone_pairing");
export const cancelPhonePairing = (): Promise<void> => invoke("cancel_phone_pairing");
export const listPhones = (): Promise<PhoneDevice[]> => invoke("list_phones");
export const removePhone = (id: number): Promise<void> => invoke("remove_phone", { id });
export const removeAllPhones = (): Promise<void> => invoke("remove_all_phones");

export type TailscaleStatus = {
  installed: boolean;
  signedIn: boolean;
  name: string | null;
  serving: "off" | "astryn" | "other";
  approvalUrl: string | null;
};
export const getTailscaleStatus = (): Promise<TailscaleStatus> => invoke("get_tailscale_status");
export const setTailscaleServe = (on: boolean): Promise<TailscaleStatus> =>
  invoke("set_tailscale_serve", { on });

// ---- News ----

export type NewsReport = {
  newArticles: number;
  failed: string[];
  at: string;
};

export type NewsStatus = {
  refreshing: boolean;
  last: NewsReport | null;
  model: boolean;
};

export const listNews = (
  topic: string | null,
  saved: boolean,
  offset: number,
  query: string | null,
): Promise<NewsPage> =>
  invoke("list_news", { topic: topic ?? null, saved, offset, query: query ?? null });

export const getNewsStory = (id: number): Promise<StoryView | null> =>
  invoke("get_news_story", { id });

export const setNewsSaved = (id: number, saved: boolean): Promise<boolean> =>
  invoke("set_news_saved", { id, saved });

export const refreshNews = (): Promise<NewsReport> => invoke("refresh_news");

export const newsStatus = (): Promise<NewsStatus> => invoke("news_status");

export const newsImage = (articleId: number): Promise<string | null> =>
  invoke("news_image", { articleId });

export const summariseNewsStory = (id: number, replace = false): Promise<StoryView> =>
  invoke("summarise_news_story", { id, replace });

// ---- Files ----

export type FileFolder = { id: number; path: string; addedAt: string };
export type FileListing = { nodes: DocNode[]; truncated: boolean };
export type TextFile = {
  /** With `\n` line endings, whatever the file uses. */
  content: string;
  fingerprint: string;
  /** Why it can't be edited, when it can't. */
  readOnly: string | null;
};

export const listFileFolders = (): Promise<FileFolder[]> => invoke("list_file_folders");
export const addFileFolder = (): Promise<FileFolder | null> => invoke("add_file_folder");
export const removeFileFolder = (id: number): Promise<void> => invoke("remove_file_folder", { id });
export const listFiles = (folderId: number): Promise<FileListing> => invoke("list_files", { folderId });
export const readFileText = (folderId: number, path: string): Promise<TextFile> =>
  invoke("read_file_text", { folderId, path });
export const readFilePdf = (folderId: number, path: string): Promise<ArrayBuffer> =>
  invoke("read_file_pdf", { folderId, path });
export const fileFingerprint = (folderId: number, path: string): Promise<string> =>
  invoke("file_fingerprint", { folderId, path });
export const saveFileText = (
  folderId: number,
  path: string,
  content: string,
  fingerprint: string,
): Promise<string> => invoke("save_file_text", { folderId, path, content, fingerprint });

/** What the assistant changed in a file and the owner has not yet accepted or undone. */
export interface FileEdits {
  /** The text before the first of these changes, empty for a new file; null for a made file. */
  original: string | null;
  count: number;
  created: boolean;
}
export const listFileEdits = (folderId: number, path: string): Promise<FileEdits | null> =>
  invoke("list_file_edits", { folderId, path });
export const acceptFileEdits = (folderId: number, path: string): Promise<void> =>
  invoke("accept_file_edits", { folderId, path });
/** Returns true when undoing removed a file the assistant had made. */
export const undoFileEdits = (folderId: number, path: string, all: boolean): Promise<boolean> =>
  invoke("undo_file_edits", { folderId, path, all });

export interface FileNote {
  id: number;
  page: number | null;
  quote: string;
  comment: string;
  status: "open" | "done";
}
export const listFileNotes = (folderId: number, path: string): Promise<FileNote[]> =>
  invoke("list_file_notes", { folderId, path });
export const addFileNote = (
  folderId: number,
  path: string,
  page: number | null,
  quote: string,
  comment: string,
): Promise<void> => invoke("add_file_note", { folderId, path, page, quote, comment });
export const setFileNoteDone = (id: number, done: boolean): Promise<void> =>
  invoke("set_file_note_done", { id, done });
export const deleteFileNote = (id: number): Promise<void> => invoke("delete_file_note", { id });

export type BuildOutcome =
  | { status: "built"; pdf: string }
  | { status: "needsConfirm"; pdf: string }
  | { status: "failed"; errors: string };
export const buildLatex = (folderId: number, path: string, replace: boolean): Promise<BuildOutcome> =>
  invoke("build_latex", { folderId, path, replace });

export const readFileImage = (folderId: number, path: string): Promise<ArrayBuffer> =>
  invoke("read_file_image", { folderId, path });
/** A Word file or deck as a PDF. */
export const previewFile = (folderId: number, path: string): Promise<ArrayBuffer> =>
  invoke("preview_file", { folderId, path });
export interface ToolsStatus {
  docker: "missing" | "stopped" | "ready";
  image: boolean;
}
export const toolsStatus = (): Promise<ToolsStatus> => invoke("tools_status");
export const buildToolsImage = (): Promise<void> => invoke("build_tools_image");
export const mermaidRendered = (id: number, svg: string | null): Promise<void> =>
  invoke("mermaid_rendered", { id, svg });

export interface WebTools {
  on: boolean;
  search: "missing" | "stopped" | "running";
}
export const getWebTools = (): Promise<WebTools> => invoke("get_web_tools");
export const setWebTools = (on: boolean): Promise<WebTools> => invoke("set_web_tools", { on });

/** The open file a chat message is about. */
export interface FilePart {
  folderId: number;
  path: string;
  selection: string | null;
}
