import { lazy, Suspense } from "react";
import { tabActive, useModules } from "@/lib/modules";
import type { Tab } from "@/lib/tabs";

const DashboardPage = lazy(() =>
  import("@/features/dashboard/DashboardPage").then((m) => ({ default: m.DashboardPage })),
);
const CalendarPage = lazy(() =>
  import("@/features/calendar/CalendarPage").then((m) => ({ default: m.CalendarPage })),
);
const IssuesView = lazy(() =>
  import("@/features/issues/IssuesView").then((m) => ({ default: m.IssuesView })),
);
const AgendaView = lazy(() =>
  import("@/features/agenda/AgendaView").then((m) => ({ default: m.AgendaView })),
);
const DependencyGraphPage = lazy(() =>
  import("@/features/agenda/DependencyGraphPage").then((m) => ({ default: m.DependencyGraphPage })),
);
const InboxPage = lazy(() =>
  import("@/features/inbox/InboxPage").then((m) => ({ default: m.InboxPage })),
);
const PrsPage = lazy(() =>
  import("@/features/prs/PrsPage").then((m) => ({ default: m.PrsPage })),
);
const BitbucketPrsPage = lazy(() =>
  Promise.all([import("@/features/prs/PrsPage"), import("@/features/prs/bitbucketHost")]).then(
    ([{ PrsPage: Page }, { BITBUCKET_HOST }]) => ({
      default: function BitbucketPrsScreen() {
        return <Page host={BITBUCKET_HOST} />;
      },
    }),
  ),
);
const GitlabMrsPage = lazy(() =>
  Promise.all([import("@/features/prs/PrsPage"), import("@/features/prs/gitlabHost")]).then(
    ([{ PrsPage: Page }, { GITLAB_HOST }]) => ({
      default: function GitlabMrsScreen() {
        return <Page host={GITLAB_HOST} />;
      },
    }),
  ),
);
const DocsPage = lazy(() =>
  import("@/features/docs/DocsPage").then((m) => ({ default: m.DocsPage })),
);
const ReportsPage = lazy(() =>
  import("@/features/reports/ReportsPage").then((m) => ({ default: m.ReportsPage })),
);
const Settings = lazy(() =>
  import("@/features/settings/Settings").then((m) => ({ default: m.Settings })),
);
const IssuePage = lazy(() =>
  import("@/features/drawer/IssuePage").then((m) => ({ default: m.IssuePage })),
);

function PaneFallback() {
  return (
    <div role="status" aria-busy="true" className="h-full w-full bg-background">
      <span className="sr-only">Loading…</span>
    </div>
  );
}

function PaneView({ tab }: { tab: Tab }) {
  switch (tab.view) {
    case "dashboard":
      return <DashboardPage />;
    case "calendar":
      return <CalendarPage />;
    case "list":
      return <IssuesView />;
    case "google-tasks":
      return <IssuesView lockedSource="google-tasks" />;
    case "this-week":
      return <AgendaView />;
    case "graph":
      return <DependencyGraphPage />;
    case "inbox":
      return <InboxPage />;
    case "prs":
      return <PrsPage />;
    case "bitbucket-prs":
      return <BitbucketPrsPage />;
    case "gitlab-mrs":
      return <GitlabMrsPage />;
    case "docs":
      return <DocsPage docPath={tab.docPath} docSourceId={tab.docSourceId} />;
    case "reports":
      return <ReportsPage />;
    case "settings":
      return <Settings />;
    case "issue":
      return tab.issueId ? <IssuePage issueId={tab.issueId} tabId={tab.id} /> : null;
  }
}

/** Renders the active tab's page lazily, never importing a view whose owner is inactive. */
export function PaneContent({ tab }: { tab: Tab }) {
  const { isActive, disabledScreens } = useModules();
  if (!tabActive(tab, isActive, disabledScreens)) return <PaneFallback />;
  return (
    <Suspense fallback={<PaneFallback />}>
      <PaneView tab={tab} />
    </Suspense>
  );
}
