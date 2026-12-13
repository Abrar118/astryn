import {
  createContext,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
  type ReactNode,
} from "react";
import { useSearchParams } from "react-router-dom";
import { openUrl } from "@tauri-apps/plugin-opener";
import { useWorkspace } from "@/lib/tabs";
import { gooeyToast } from "goey-toast";
import {
  Ban,
  Box,
  Calendar,
  Check,
  ChevronLeft,
  ChevronRight,
  ChevronsDown,
  ChevronsUp,
  CircleSlash,
  Copy,
  ExternalLink,
  Files,
  Flag,
  Gauge,
  GitPullRequest,
  IterationCcw,
  Link2,
  ListChecks,
  Maximize2,
  PanelRight,
  Paperclip,
  Plus,
  SignalHigh,
  SquareSplitHorizontal,
  Tag,
  Trash2,
  User as UserIcon,
  Users,
} from "lucide-react";
import {
  useCreateAttachmentLink,
  useCycles,
  useGithubPrs,
  useFilterOptions,
  useIssues,
  useLabels,
  useUsers,
} from "@/lib/queries";
import { useCreateTaskRelation, useDeleteTask, useUpdateTask } from "@/lib/taskQueries";
import { useLocalTasks } from "@/lib/localTaskQueries";
import { useJiraTasks } from "@/lib/jiraQueries";
import { JiraTaskMenu } from "@/features/jira/JiraTaskMenu";
import { trackerOf } from "@/lib/tracker";
import { LocalTaskMenu } from "@/features/local-tasks/LocalTaskMenu";
import { GoogleTaskMenu } from "@/features/google-tasks/GoogleTaskMenu";
import { useGoogleTasks } from "@/lib/googleQueries";
import { useQueryClient } from "@tanstack/react-query";
import { dhakaToday } from "@/lib/dates";
import { PRIORITIES, STATE_RANK, DUE_PRESETS } from "@/features/issues/issueFields";
import { useCommandPalette, type CreateSeed } from "@/features/command/CommandPalette";
import { attachDocumentsToIssue } from "@/features/drawer/attachUpload";
import type { GithubPr, IssueListItem, UpdateIssuePatch, User } from "@/lib/commands";
import { Avatar } from "@/components/Avatar";

const ESTIMATES = [0, 1, 2, 3, 5, 8];

async function copyText(text: string, label: string) {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    // WKWebView clipboard can be flaky; fall back to execCommand.
    const ta = document.createElement("textarea");
    ta.value = text;
    document.body.appendChild(ta);
    ta.select();
    try {
      document.execCommand("copy");
    } finally {
      ta.remove();
    }
  }
  gooeyToast.success(`${label} copied`);
}

/** An optional contextual action injected by the caller (e.g. graph collapse). */
export type MenuExtraAction = { label: string; icon: ReactNode; onSelect: () => void };

type Ctx = { openMenu: (e: ReactMouseEvent, id: string, extra?: MenuExtraAction | null) => void };
const MenuCtx = createContext<Ctx | null>(null);

export function useIssueMenu(): Ctx {
  const ctx = useContext(MenuCtx);
  if (!ctx) throw new Error("useIssueMenu must be used within IssueMenuProvider");
  return ctx;
}

type MenuState = { id: string; x: number; y: number; extra: MenuExtraAction | null };

export function IssueMenuProvider({ children }: { children: ReactNode }) {
  const { data: issues } = useIssues({});
  const { data: localTasks } = useLocalTasks({});
  const { data: googleTasks } = useGoogleTasks({});
  const { data: jiraTasks } = useJiraTasks();
  const { data: users } = useUsers();
  const [menu, setMenu] = useState<MenuState | null>(null);

  const openMenu = (e: ReactMouseEvent, id: string, extra: MenuExtraAction | null = null) => {
    e.preventDefault();
    e.stopPropagation();
    setMenu({ id, x: e.clientX, y: e.clientY, extra });
  };

  // Each tracker brings its own menu; local tasks get the ClickUp-style one.
  const owner = menu ? trackerOf(menu.id) : null;
  const jiraTask = menu && owner === "jira" ? (jiraTasks ?? []).find((t) => t.id === menu.id) ?? null : null;
  const issue = menu && owner === "linear" ? (issues ?? []).find((i) => i.id === menu.id) ?? null : null;
  const localTask = menu && owner === "local-tasks" ? (localTasks ?? []).find((t) => t.id === menu.id) ?? null : null;
  const googleTask = menu && owner === "google-tasks" ? (googleTasks ?? []).find((t) => t.id === menu.id) ?? null : null;

  return (
    <MenuCtx.Provider value={{ openMenu }}>
      {children}
      {menu && jiraTask && <JiraTaskMenu task={jiraTask} x={menu.x} y={menu.y} onClose={() => setMenu(null)} />}
      {menu && localTask && <LocalTaskMenu task={localTask} x={menu.x} y={menu.y} onClose={() => setMenu(null)} />}
      {menu && googleTask && <GoogleTaskMenu task={googleTask} x={menu.x} y={menu.y} onClose={() => setMenu(null)} />}
      {menu && issue && (
        <Menu
          issue={issue}
          users={users ?? []}
          allIssues={issues ?? []}
          extra={menu.extra}
          x={menu.x}
          y={menu.y}
          onClose={() => setMenu(null)}
        />
      )}
    </MenuCtx.Provider>
  );
}

function Row({
  icon,
  label,
  onClick,
  onMouseEnter,
  hasSub,
  active,
}: {
  icon: ReactNode;
  label: ReactNode;
  onClick?: () => void;
  onMouseEnter?: () => void;
  hasSub?: boolean;
  active?: boolean;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      onMouseEnter={onMouseEnter}
      className="flex w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 py-1.5 text-left text-[13px] text-foreground transition-colors hover:bg-accent"
    >
      <span className="flex size-4 shrink-0 items-center justify-center text-muted-foreground">{icon}</span>
      <span className="flex-1 truncate">{label}</span>
      {active && <Check className="size-3.5 shrink-0 text-primary" />}
      {hasSub && <ChevronRight className="size-3.5 shrink-0 text-muted-foreground" />}
    </button>
  );
}

function SubMenu({ flip, children }: { flip: boolean; children: ReactNode }) {
  return (
    <div
      className={`absolute -top-1 z-10 max-h-80 w-56 overflow-y-auto issues-overlay rounded-lg border border-border bg-popover p-1 ${
        flip ? "right-full mr-1" : "left-full ml-1"
      }`}
    >
      {children}
    </div>
  );
}

/** One "Mark as" relation action; `run` fires once a target issue is picked. */
type RelAction = { key: string; label: string; icon: ReactNode; run: (target: IssueListItem) => void };

/**
 * The "Mark as" submenu: first lists the six relation types, then (on selecting
 * one) swaps to a searchable picker of other issues. Parent/sub-issue re-parent
 * via issueUpdate; the rest create an issueRelation with direction baked in.
 */
function MarkAsSubmenu({
  issue,
  allIssues,
  flip,
  onClose,
}: {
  issue: IssueListItem;
  allIssues: IssueListItem[];
  flip: boolean;
  onClose: () => void;
}) {
  const update = useUpdateTask();
  const createRel = useCreateTaskRelation();
  const [action, setAction] = useState<RelAction | null>(null);
  const [query, setQuery] = useState("");

  const reparent = (id: string, parentId: string | null) => {
    update.mutate({ id, patch: { parentId } });
    onClose();
  };
  const relate = (issueId: string, relatedIssueId: string, type: "related" | "blocks" | "duplicate") => {
    createRel.mutate({ issueId, relatedIssueId, type });
    onClose();
  };

  const actions: RelAction[] = [
    { key: "parent", label: "Parent of…", icon: <ChevronsUp className="size-4" />, run: (t) => reparent(t.id, issue.id) },
    { key: "sub", label: "Sub-issue of…", icon: <ChevronsDown className="size-4" />, run: (t) => reparent(issue.id, t.id) },
    { key: "related", label: "Related to…", icon: <Link2 className="size-4" />, run: (t) => relate(issue.id, t.id, "related") },
    { key: "blocked_by", label: "Blocked by…", icon: <Ban className="size-4" />, run: (t) => relate(t.id, issue.id, "blocks") },
    { key: "blocking", label: "Blocking…", icon: <CircleSlash className="size-4" />, run: (t) => relate(issue.id, t.id, "blocks") },
    { key: "duplicate", label: "Duplicate of…", icon: <Files className="size-4" />, run: (t) => relate(issue.id, t.id, "duplicate") },
  ];

  if (!action) {
    return (
      <SubMenu flip={flip}>
        {actions.map((a) => (
          <Row key={a.key} icon={a.icon} label={a.label} hasSub onClick={() => { setAction(a); setQuery(""); }} />
        ))}
      </SubMenu>
    );
  }

  const q = query.trim().toLowerCase();
  const candidates = allIssues
    .filter((i) => i.id !== issue.id)
    .filter((i) => !q || i.identifier.toLowerCase().includes(q) || i.title.toLowerCase().includes(q))
    .slice(0, 50);

  return (
    <SubMenu flip={flip}>
      <button
        type="button"
        onClick={() => setAction(null)}
        className="mb-1 flex w-full items-center gap-1.5 rounded-md px-2.5 py-1.5 text-left text-[12px] text-muted-foreground transition-colors hover:bg-accent"
      >
        <ChevronLeft className="size-3.5" />
        <span className="truncate">{action.label}</span>
      </button>
      <input
        autoFocus
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        placeholder="Search issues…"
        className="mb-1 w-full rounded-md border border-border bg-secondary/40 px-2 py-1.5 text-[13px] text-foreground outline-none placeholder:text-muted-foreground focus:border-foreground/25"
      />
      {candidates.length === 0 && <div className="px-2.5 py-1.5 text-[12px] text-muted-foreground">No issues</div>}
      {candidates.map((c) => (
        <Row
          key={c.id}
          icon={<span className="size-2.5 rounded-full" style={{ backgroundColor: c.stateColor || "var(--muted-foreground)" }} />}
          label={
            <span className="flex items-center gap-1.5">
              <span className="shrink-0 text-[11px] text-muted-foreground">{c.identifier}</span>
              <span className="truncate">{c.title}</span>
            </span>
          }
          onClick={() => action.run(c)}
        />
      ))}
    </SubMenu>
  );
}

/** "Add link…": a small URL + optional-title form → Linear attachmentLinkUrl. */
function AddLinkSubmenu({ issueId, flip, onClose }: { issueId: string; flip: boolean; onClose: () => void }) {
  const addLink = useCreateAttachmentLink();
  const [url, setUrl] = useState("");
  const [title, setTitle] = useState("");

  const submit = () => {
    const u = url.trim();
    if (!u) return;
    addLink.mutate({ issueId, url: u, title: title.trim() || null });
    onClose();
  };

  return (
    <SubMenu flip={flip}>
      <div className="px-1 py-0.5">
        <label className="mb-1 block text-[11px] font-medium text-muted-foreground">URL</label>
        <input
          autoFocus
          value={url}
          onChange={(e) => setUrl(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && submit()}
          placeholder="https://…"
          className="mb-2 w-full rounded-md border border-border bg-secondary/40 px-2 py-1.5 text-[13px] text-foreground outline-none placeholder:text-muted-foreground focus:border-foreground/25"
        />
        <label className="mb-1 block text-[11px] font-medium text-muted-foreground">Title (optional)</label>
        <input
          value={title}
          onChange={(e) => setTitle(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && submit()}
          placeholder="Title"
          className="mb-2 w-full rounded-md border border-border bg-secondary/40 px-2 py-1.5 text-[13px] text-foreground outline-none placeholder:text-muted-foreground focus:border-foreground/25"
        />
        <button
          type="button"
          onClick={submit}
          disabled={!url.trim()}
          className="w-full cursor-pointer rounded-md bg-foreground px-2 py-1.5 text-[13px] font-medium text-background transition-opacity hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-40"
        >
          Add link
        </button>
      </div>
    </SubMenu>
  );
}

/** "Add pull request…": search the cached GitHub PRs, link the chosen PR's URL. */
function AddPrSubmenu({ issueId, flip, onClose }: { issueId: string; flip: boolean; onClose: () => void }) {
  const addLink = useCreateAttachmentLink();
  const { data: dashboard } = useGithubPrs();
  const [query, setQuery] = useState("");

  // PRs appear once per bucket; dedupe by URL (the linkable identity).
  const prs = useMemo(() => {
    const seen = new Map<string, GithubPr>();
    for (const pr of dashboard?.prs ?? []) {
      if (pr.url && !seen.has(pr.url)) seen.set(pr.url, pr);
    }
    return [...seen.values()];
  }, [dashboard]);

  const q = query.trim().toLowerCase();
  const candidates = prs
    .filter((pr) => {
      if (!q) return true;
      const hay = `${pr.repo} ${pr.number} ${pr.title ?? ""} ${pr.branch ?? ""}`.toLowerCase();
      return hay.includes(q);
    })
    .slice(0, 50);

  const link = (pr: GithubPr) => {
    if (!pr.url) return;
    addLink.mutate({ issueId, url: pr.url, title: pr.title ?? `${pr.repo}#${pr.number}` });
    onClose();
  };

  return (
    <SubMenu flip={flip}>
      <input
        autoFocus
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        placeholder="Search for pull request…"
        className="mb-1 w-full rounded-md border border-border bg-secondary/40 px-2 py-1.5 text-[13px] text-foreground outline-none placeholder:text-muted-foreground focus:border-foreground/25"
      />
      {candidates.length === 0 && (
        <div className="px-2.5 py-1.5 text-[12px] text-muted-foreground">
          {prs.length === 0 ? "No cached pull requests" : "No matches"}
        </div>
      )}
      {candidates.map((pr) => (
        <Row
          key={pr.url}
          icon={<GitPullRequest className="size-4" />}
          label={
            <span className="flex items-center gap-1.5">
              <span className="shrink-0 text-[11px] text-muted-foreground">{pr.repo}#{pr.number}</span>
              <span className="truncate">{pr.title ?? ""}</span>
            </span>
          }
          onClick={() => link(pr)}
        />
      ))}
    </SubMenu>
  );
}

function Menu({
  issue,
  users,
  allIssues,
  extra,
  x,
  y,
  onClose,
}: {
  issue: IssueListItem;
  users: User[];
  allIssues: IssueListItem[];
  extra: MenuExtraAction | null;
  x: number;
  y: number;
  onClose: () => void;
}) {
  const update = useUpdateTask();
  const del = useDeleteTask();
  const { data: labels } = useLabels();
  const { data: cycles } = useCycles();
  const { data: filterOpts } = useFilterOptions();
  const [params, setParams] = useSearchParams();
  const { openIssueTab, openIssueInRightSplit } = useWorkspace();
  const { openCreate } = useCommandPalette();
  const qc = useQueryClient();

  const createLinked = (relation: CreateSeed["relation"]) => {
    openCreate({ relation, issue: { id: issue.id, identifier: issue.identifier, teamId: issue.teamId } });
    onClose();
  };
  const ref = useRef<HTMLDivElement>(null);
  const [sub, setSub] = useState<string | null>(null);

  useEffect(() => {
    const onDoc = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) onClose();
    };
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    document.addEventListener("mousedown", onDoc);
    document.addEventListener("keydown", onKey);
    window.addEventListener("resize", onClose);
    return () => {
      document.removeEventListener("mousedown", onDoc);
      document.removeEventListener("keydown", onKey);
      window.removeEventListener("resize", onClose);
    };
  }, [onClose]);

  const patch = (p: UpdateIssuePatch) => {
    update.mutate({ id: issue.id, patch: p });
    onClose();
  };

  // Labels are multi-select: toggle without closing so several can be set.
  const toggleLabel = (labelId: string) => {
    const has = issue.labels.some((l) => l.id === labelId);
    const ids = has
      ? issue.labels.filter((l) => l.id !== labelId).map((l) => l.id)
      : [...issue.labels.map((l) => l.id), labelId];
    update.mutate({ id: issue.id, patch: { labelIds: ids } });
  };

  const removeIssue = () => {
    del.mutate(issue.id, {
      onSuccess: () => {
        if (params.get("issue") === issue.id) setParams({});
      },
    });
    onClose();
  };

  const teamCycles = useMemo(
    () =>
      (cycles ?? [])
        .filter((c) => c.teamId === issue.teamId)
        .sort((a, b) => (b.number ?? 0) - (a.number ?? 0)),
    [cycles, issue.teamId],
  );

  // Available states for this issue's team, derived from the cached issues.
  const teamStates = useMemo(() => {
    const seen = new Map<string, { id: string; name: string; type: string; color: string }>();
    for (const i of allIssues) {
      if (i.teamId === issue.teamId && i.stateId && i.stateName) {
        seen.set(i.stateId, { id: i.stateId, name: i.stateName, type: i.stateType, color: i.stateColor });
      }
    }
    return [...seen.values()].sort((a, b) => (STATE_RANK[a.type] ?? 9) - (STATE_RANK[b.type] ?? 9));
  }, [allIssues, issue.teamId, issue.stateId, issue.stateName, issue.stateType, issue.stateColor]);

  const today = dhakaToday();
  const left = Math.min(x, window.innerWidth - 236);
  const flip = left > window.innerWidth - 236 - 232;
  // Clamp vertically using the menu's MEASURED height (row count varies, so a
  // fixed offset cut the menu off near the bottom). useLayoutEffect runs before
  // paint, so the menu never visibly jumps; flips up when it would overflow.
  const [top, setTop] = useState(y);
  useLayoutEffect(() => {
    const h = ref.current?.offsetHeight ?? 0;
    setTop(Math.max(8, Math.min(y, window.innerHeight - h - 8)));
  }, [y]);

  return (
    <div
      ref={ref}
      data-command-shortcut-blocker
      className="fixed z-50 w-56 issues-overlay rounded-lg border border-border bg-popover p-1 text-foreground"
      style={{ left, top }}
    >
      {/* Caller-injected contextual action (e.g. graph collapse) */}
      {extra && (
        <>
          <Row
            icon={extra.icon}
            label={extra.label}
            onMouseEnter={() => setSub(null)}
            onClick={() => {
              extra.onSelect();
              onClose();
            }}
          />
          <div className="my-1 border-t border-border/60" />
        </>
      )}

      {/* Team (move to another team) */}
      <div className="relative" onMouseEnter={() => setSub("team")}>
        <Row icon={<Users className="size-4" />} label="Team" hasSub />
        {sub === "team" && (
          <SubMenu flip={flip}>
            {(filterOpts?.teams ?? []).length === 0 && (
              <div className="px-2.5 py-1.5 text-[12px] text-muted-foreground">No teams</div>
            )}
            {(filterOpts?.teams ?? []).map((t) => (
              <Row
                key={t.id}
                icon={<Users className="size-4" />}
                label={t.key}
                active={t.id === issue.teamId}
                onClick={() => patch({ teamId: t.id })}
              />
            ))}
          </SubMenu>
        )}
      </div>

      {/* Status */}
      <div className="relative" onMouseEnter={() => setSub("status")}>
        <Row icon={<ListChecks className="size-4" />} label="Status" hasSub />
        {sub === "status" && (
          <SubMenu flip={flip}>
            {teamStates.length === 0 && <div className="px-2.5 py-1.5 text-[12px] text-muted-foreground">No states cached</div>}
            {teamStates.map((s) => (
              <Row
                key={s.id}
                icon={<span className="size-2.5 rounded-full" style={{ backgroundColor: s.color }} />}
                label={s.name}
                active={s.id === issue.stateId}
                onClick={() => patch({ stateId: s.id })}
              />
            ))}
          </SubMenu>
        )}
      </div>

      {/* Priority */}
      <div className="relative" onMouseEnter={() => setSub("priority")}>
        <Row icon={<SignalHigh className="size-4" />} label="Priority" hasSub />
        {sub === "priority" && (
          <SubMenu flip={flip}>
            {PRIORITIES.map((p) => (
              <Row
                key={p.value}
                icon={<span className="size-2.5 rounded-full" style={{ backgroundColor: p.color }} />}
                label={p.label}
                active={p.value === issue.priority}
                onClick={() => patch({ priority: p.value })}
              />
            ))}
          </SubMenu>
        )}
      </div>

      {/* Assignee */}
      <div className="relative" onMouseEnter={() => setSub("assignee")}>
        <Row icon={<UserIcon className="size-4" />} label="Assignee" hasSub />
        {sub === "assignee" && (
          <SubMenu flip={flip}>
            <Row
              icon={<span className="size-4 rounded-full border border-dashed border-border" />}
              label="Unassigned"
              active={!issue.assigneeId}
              onClick={() => patch({ assigneeId: null })}
            />
            {users.map((u) => (
              <Row
                key={u.id}
                icon={<Avatar name={u.name} src={u.avatarUrl} size={16} />}
                label={u.name}
                active={u.id === issue.assigneeId}
                onClick={() => patch({ assigneeId: u.id })}
              />
            ))}
          </SubMenu>
        )}
      </div>

      {/* Due date */}
      <div className="relative" onMouseEnter={() => setSub("due")}>
        <Row icon={<Calendar className="size-4" />} label="Due date" hasSub />
        {sub === "due" && (
          <SubMenu flip={flip}>
            {DUE_PRESETS.map((p) => (
              <Row
                key={p.label}
                icon={<Calendar className="size-4" />}
                label={p.label}
                active={p.label === "No due date" ? !issue.dueDate : undefined}
                onClick={() => patch({ dueDate: p.resolve(today) })}
              />
            ))}
          </SubMenu>
        )}
      </div>

      {/* Labels (multi-select, stays open) */}
      <div className="relative" onMouseEnter={() => setSub("labels")}>
        <Row icon={<Tag className="size-4" />} label="Labels" hasSub />
        {sub === "labels" && (
          <SubMenu flip={flip}>
            {(labels ?? []).length === 0 && (
              <div className="px-2.5 py-1.5 text-[12px] text-muted-foreground">No labels</div>
            )}
            {(labels ?? []).map((l) => (
              <Row
                key={l.id}
                icon={<span className="size-2.5 rounded-full" style={{ backgroundColor: l.color ?? "var(--muted-foreground)" }} />}
                label={l.name ?? "label"}
                active={issue.labels.some((x) => x.id === l.id)}
                onClick={() => toggleLabel(l.id)}
              />
            ))}
          </SubMenu>
        )}
      </div>

      {/* Project */}
      <div className="relative" onMouseEnter={() => setSub("project")}>
        <Row icon={<Box className="size-4" />} label="Project" hasSub />
        {sub === "project" && (
          <SubMenu flip={flip}>
            <Row icon={<Box className="size-4" />} label="No project" active={!issue.projectId} onClick={() => patch({ projectId: null })} />
            {(filterOpts?.projects ?? []).map((p) => (
              <Row
                key={p.id}
                icon={<Box className="size-4" />}
                label={p.name}
                active={p.id === issue.projectId}
                onClick={() => patch({ projectId: p.id })}
              />
            ))}
          </SubMenu>
        )}
      </div>

      {/* Estimate */}
      <div className="relative" onMouseEnter={() => setSub("estimate")}>
        <Row icon={<Gauge className="size-4" />} label="Estimate" hasSub />
        {sub === "estimate" && (
          <SubMenu flip={flip}>
            <Row icon={<Gauge className="size-4" />} label="No estimate" active={issue.estimate == null} onClick={() => patch({ estimate: null })} />
            {ESTIMATES.map((n) => (
              <Row
                key={n}
                icon={<Gauge className="size-4" />}
                label={`${n} ${n === 1 ? "point" : "points"}`}
                active={issue.estimate === n}
                onClick={() => patch({ estimate: n })}
              />
            ))}
          </SubMenu>
        )}
      </div>

      {/* Cycle */}
      <div className="relative" onMouseEnter={() => setSub("cycle")}>
        <Row icon={<IterationCcw className="size-4" />} label="Cycle" hasSub />
        {sub === "cycle" && (
          <SubMenu flip={flip}>
            <Row icon={<IterationCcw className="size-4" />} label="No cycle" active={issue.cycleNumber == null} onClick={() => patch({ cycleId: null })} />
            {teamCycles.length === 0 && (
              <div className="px-2.5 py-1.5 text-[12px] text-muted-foreground">No cycles</div>
            )}
            {teamCycles.map((c) => (
              <Row
                key={c.id}
                icon={<IterationCcw className="size-4" />}
                label={c.name ?? `Cycle ${c.number ?? "?"}`}
                active={c.number != null && c.number === issue.cycleNumber}
                onClick={() => patch({ cycleId: c.id })}
              />
            ))}
          </SubMenu>
        )}
      </div>

      {/* Mark as (relations: parent / sub-issue / related / blocked-by / blocking / duplicate) */}
      <div className="relative" onMouseEnter={() => setSub("markas")}>
        <Row icon={<Flag className="size-4" />} label="Mark as" hasSub />
        {sub === "markas" && (
          <MarkAsSubmenu issue={issue} allIssues={allIssues} flip={flip} onClose={onClose} />
        )}
      </div>

      {/* Create a NEW issue pre-linked to this one (vs "Mark as", which links existing ones) */}
      <div className="relative" onMouseEnter={() => setSub("createlinked")}>
        <Row icon={<Plus className="size-4" />} label="Create" hasSub />
        {sub === "createlinked" && (
          <SubMenu flip={flip}>
            <Row icon={<ChevronsDown className="size-4" />} label="Sub-issue…" onClick={() => createLinked("sub")} />
            <Row icon={<ChevronsUp className="size-4" />} label="Parent issue…" onClick={() => createLinked("parent")} />
            <Row icon={<Ban className="size-4" />} label="Blocked issue…" onClick={() => createLinked("blocked")} />
          </SubMenu>
        )}
      </div>

      <div className="my-1 border-t border-border/60" />

      {/* Add link (Linear attachment) */}
      <div className="relative" onMouseEnter={() => setSub("addlink")}>
        <Row icon={<Link2 className="size-4" />} label="Add link…" hasSub />
        {sub === "addlink" && <AddLinkSubmenu issueId={issue.id} flip={flip} onClose={onClose} />}
      </div>

      {/* Add pull request (link a cached GitHub PR's URL) */}
      <div className="relative" onMouseEnter={() => setSub("addpr")}>
        <Row icon={<GitPullRequest className="size-4" />} label="Add pull request…" hasSub />
        {sub === "addpr" && <AddPrSubmenu issueId={issue.id} flip={flip} onClose={onClose} />}
      </div>

      {/* Attach document (upload files → Linear attachments in Resources) */}
      <Row
        icon={<Paperclip className="size-4" />}
        label="Attach document…"
        onMouseEnter={() => setSub(null)}
        onClick={() => {
          onClose();
          void attachDocumentsToIssue(issue.id, qc);
        }}
      />

      <div className="my-1 border-t border-border/60" />

      {/* Copy */}
      <div className="relative" onMouseEnter={() => setSub("copy")}>
        <Row icon={<Copy className="size-4" />} label="Copy" hasSub />
        {sub === "copy" && (
          <SubMenu flip={flip}>
            <Row icon={<Copy className="size-4" />} label="Copy ID" onClick={() => { copyText(issue.identifier, "ID"); onClose(); }} />
            <Row icon={<Copy className="size-4" />} label="Copy title" onClick={() => { copyText(issue.title, "Title"); onClose(); }} />
            <Row icon={<Copy className="size-4" />} label="Copy link" onClick={() => { copyText(issue.url, "Link"); onClose(); }} />
          </SubMenu>
        )}
      </div>

      {/* Open in Linear */}
      <Row
        icon={<ExternalLink className="size-4" />}
        label="Open in Linear"
        onMouseEnter={() => setSub(null)}
        onClick={() => {
          openUrl(issue.url).catch(() => gooeyToast.error("Couldn't open the link"));
          onClose();
        }}
      />

      <div className="my-1 border-t border-border/60" />

      {/* Open details (drawer) */}
      <Row
        icon={<PanelRight className="size-4" />}
        label="Open details"
        onMouseEnter={() => setSub(null)}
        onClick={() => {
          setParams({ issue: issue.id });
          onClose();
        }}
      />

      {/* Open in full page (workspace tab) */}
      <Row
        icon={<Maximize2 className="size-4" />}
        label="Open in full page"
        onMouseEnter={() => setSub(null)}
        onClick={() => {
          openIssueTab(issue.id);
          onClose();
        }}
      />

      {/* Open in the right split pane */}
      <Row
        icon={<SquareSplitHorizontal className="size-4" />}
        label="Open in right split"
        onMouseEnter={() => setSub(null)}
        onClick={() => {
          openIssueInRightSplit(issue.id);
          onClose();
        }}
      />

      <div className="my-1 border-t border-border/60" />

      {/* Delete (confirm via submenu) */}
      <div className="relative" onMouseEnter={() => setSub("delete")}>
        <button
          type="button"
          className="flex w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 py-1.5 text-left text-[13px] text-destructive transition-colors hover:bg-destructive/10"
        >
          <span className="flex size-4 shrink-0 items-center justify-center">
            <Trash2 className="size-4" />
          </span>
          <span className="flex-1">Delete</span>
          <ChevronRight className="size-3.5 shrink-0 text-destructive/70" />
        </button>
        {sub === "delete" && (
          <SubMenu flip={flip}>
            <button
              type="button"
              onClick={removeIssue}
              className="flex w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 py-1.5 text-left text-[13px] text-destructive transition-colors hover:bg-destructive/10"
            >
              <Trash2 className="size-4" />
              <span className="flex-1">Delete issue</span>
            </button>
          </SubMenu>
        )}
      </div>
    </div>
  );
}
