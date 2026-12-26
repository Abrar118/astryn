import { useBitbucketPrs } from "@/lib/bitbucketQueries";
import { useGitlabMrs } from "@/lib/gitlabQueries";
import type { GithubPr } from "@/lib/commands";
import { MODULES, useModules } from "@/lib/modules";
import { useGithubPrs } from "@/lib/queries";
import { useWorkspace, type ViewKind } from "@/lib/tabs";
import { IndicatorLamp, type Lamp } from "@/components/IndicatorLamp";
import { DrawerSection } from "@/features/drawer/TaskDetailView";
import type { CodeHostApi } from "@/features/prs/codeHost";
import { PrHealthLamp, prHealth } from "@/features/prs/prBadges";
import { requestPr } from "@/features/prs/requestedPr";
import { linkedPrs, type LinkedPr } from "./linkedPrs";

const VIEW: Record<CodeHostApi["id"], ViewKind> = {
  github: "prs",
  gitlab: "gitlab-mrs",
  bitbucket: "bitbucket-prs",
};

const PIPELINE: Record<NonNullable<GithubPr["ciStatus"]>, { tone: Lamp; label: string }> = {
  success: { tone: "success", label: "Pipeline passed" },
  failure: { tone: "danger", label: "Pipeline failed" },
  pending: { tone: "info", label: "Pipeline running" },
  none: { tone: "off", label: "No pipeline status" },
};

function LinkedPrRow({ host, pr, onOpen }: LinkedPr & { onOpen: () => void }) {
  const Icon = MODULES[host].icon;
  const pipeline = PIPELINE[pr.ciStatus ?? "none"];
  const title = pr.title ?? "Untitled";
  // The lists of merged ones carry no pipeline.
  const merged = pr.bucket === "merged";
  return (
    <li className="issue-row">
      <button
        type="button"
        onClick={onOpen}
        aria-label={`Open ${title}, ${prHealth(pr).label}${merged ? "" : `, ${pipeline.label}`}`}
        className="dash-control flex w-full min-w-0 items-center gap-3 px-4 py-2.5 text-left transition-colors hover:bg-accent"
      >
        <Icon className="size-4 shrink-0 text-muted-foreground" />
        <span className="min-w-0 flex-1">
          <span className="block truncate text-sm font-medium text-foreground">{title}</span>
          <span className="block truncate font-mono text-[12px] text-muted-foreground">
            {pr.repo}
            {host === "gitlab" ? "!" : "#"}
            {pr.number}
          </span>
        </span>
        <span className="flex shrink-0 flex-col gap-1 text-[12px] text-muted-foreground">
          <span className="flex items-center gap-1.5">
            <PrHealthLamp pr={pr} />
            {prHealth(pr).label}
          </span>
          {!merged && (
            <span className={`flex items-center gap-1.5 ${pipeline.tone === "danger" ? "text-destructive" : ""}`}>
              <IndicatorLamp tone={pipeline.tone} />
              {pipeline.label}
            </span>
          )}
        </span>
      </button>
    </li>
  );
}

/** The merge requests (and their pipelines) that name this ticket, from every code host that is on. */
export function JiraCode({ ticketId, identifier, onNavigate }: { ticketId: string; identifier: string; onNavigate?: () => void }) {
  const { hasCapability } = useModules();
  const { setActiveView } = useWorkspace();
  const github = useGithubPrs().data?.prs;
  const gitlab = useGitlabMrs().data?.prs;
  const bitbucket = useBitbucketPrs().data?.prs;
  if (!hasCapability("code-host")) return null;

  const links = linkedPrs(ticketId, [
    { host: "gitlab", prs: gitlab },
    { host: "github", prs: github },
    { host: "bitbucket", prs: bitbucket },
  ]);
  return (
    <DrawerSection title="Merge requests" meta={links.length > 0 ? String(links.length) : undefined}>
      {links.length === 0 ? (
        <p className="text-[13px] text-muted-foreground">
          None yet. Put {identifier} in a branch name or title to link it.
        </p>
      ) : (
        <ul className="-mx-4">
          {links.map((link) => (
            <LinkedPrRow
              key={`${link.host}:${link.pr.id}`}
              {...link}
              onOpen={() => {
                requestPr(link.host, link.pr.id);
                setActiveView(VIEW[link.host]);
                onNavigate?.();
              }}
            />
          ))}
        </ul>
      )}
    </DrawerSection>
  );
}
