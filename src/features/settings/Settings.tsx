import { lazy, Suspense, useState } from "react";
import { cn } from "@/lib/utils";
import { ownerActive, useModules } from "@/lib/modules";
import { SettingsNav } from "./SettingsNav";
import { DEFAULT_SECTION, SETTINGS_GROUPS, takeRequestedSection, type SettingsSection } from "./settingsSection";
import { ModulesSection } from "./sections/ModulesSection";

const AgentAccessSection = lazy(() =>
  import("./sections/AgentAccessSection").then((m) => ({ default: m.AgentAccessSection })),
);
const AiSection = lazy(() =>
  import("./sections/AiSection").then((m) => ({ default: m.AiSection })),
);
const AppearanceSection = lazy(() =>
  import("./sections/AppearanceSection").then((m) => ({ default: m.AppearanceSection })),
);
const BitbucketSection = lazy(() =>
  import("./sections/BitbucketSection").then((m) => ({ default: m.BitbucketSection })),
);
const CalendarSection = lazy(() =>
  import("./sections/CalendarSection").then((m) => ({ default: m.CalendarSection })),
);
const ClickupSection = lazy(() =>
  import("./sections/ClickupSection").then((m) => ({ default: m.ClickupSection })),
);
const DocsSection = lazy(() =>
  import("./sections/DocsSection").then((m) => ({ default: m.DocsSection })),
);
const GithubSection = lazy(() =>
  import("./sections/GithubSection").then((m) => ({ default: m.GithubSection })),
);
const GitlabSection = lazy(() =>
  import("./sections/GitlabSection").then((m) => ({ default: m.GitlabSection })),
);
const GoogleSection = lazy(() =>
  import("./sections/GoogleSection").then((m) => ({ default: m.GoogleSection })),
);
const JiraSection = lazy(() =>
  import("./sections/JiraSection").then((m) => ({ default: m.JiraSection })),
);
const LinearSection = lazy(() =>
  import("./sections/LinearSection").then((m) => ({ default: m.LinearSection })),
);
const LocalTasksSection = lazy(() =>
  import("./sections/LocalTasksSection").then((m) => ({ default: m.LocalTasksSection })),
);
const SlackSection = lazy(() =>
  import("./sections/SlackSection").then((m) => ({ default: m.SlackSection })),
);
const TeamsSection = lazy(() =>
  import("./sections/TeamsSection").then((m) => ({ default: m.TeamsSection })),
);
const WhatsappSection = lazy(() =>
  import("./sections/WhatsappSection").then((m) => ({ default: m.WhatsappSection })),
);

function SectionFallback() {
  return (
    <div role="status" aria-busy="true" className="min-h-48">
      <span className="sr-only">Loading section…</span>
    </div>
  );
}

function SectionBody({ section }: { section: SettingsSection }) {
  switch (section) {
    case "modules":
      return <ModulesSection />;
    case "linear":
      return <LinearSection />;
    case "github":
      return <GithubSection />;
    case "jira":
      return <JiraSection />;
    case "bitbucket":
      return <BitbucketSection />;
    case "gitlab":
      return <GitlabSection />;
    case "slack":
      return <SlackSection />;
    case "local-tasks":
      return <LocalTasksSection />;
    case "teams":
      return <TeamsSection />;
    case "google":
      return <GoogleSection />;
    case "clickup":
      return <ClickupSection />;
    case "whatsapp":
      return <WhatsappSection />;
    case "documentation":
      return <DocsSection />;
    case "ai":
      return <AiSection />;
    case "agents":
      return <AgentAccessSection />;
    case "appearance":
      return <AppearanceSection />;
    case "calendar":
      return <CalendarSection />;
  }
}

export function Settings() {
  // Consumed once on mount so a deep-link (Docs' "add a repository") lands on the
  // right section; ordinary visits open on the default.
  const { isActive, ready } = useModules();
  const [selected, setSection] = useState<SettingsSection>(
    () => takeRequestedSection() ?? DEFAULT_SECTION,
  );

  // A section whose module was just turned off falls back to Modules.
  const owner = SETTINGS_GROUPS.flatMap((g) => g.items).find((i) => i.id === selected)?.module ?? "core";
  const section: SettingsSection = !ready || ownerActive(owner, isActive) ? selected : "modules";

  return (
    <main className="flex h-full min-h-0">
      <SettingsNav active={section} onSelect={setSection} />
      <div className="drawer-scrollbar min-w-0 flex-1 overflow-y-auto">
        <div
          className={cn(
            "mx-auto flex flex-col gap-5 px-7 pt-8 pb-10",
            section === "modules" ? "max-w-[1440px]" : "max-w-[720px]",
          )}
        >
          <Suspense fallback={<SectionFallback />}>
            <SectionBody section={section} />
          </Suspense>
        </div>
      </div>
    </main>
  );
}
