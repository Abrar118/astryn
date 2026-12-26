import { useState } from "react";
import { ownerActive, useModules } from "@/lib/modules";
import { SettingsNav } from "./SettingsNav";
import { DEFAULT_SECTION, SETTINGS_GROUPS, takeRequestedSection, type SettingsSection } from "./settingsSection";
import { AgentAccessSection } from "./sections/AgentAccessSection";
import { AiSection } from "./sections/AiSection";
import { AppearanceSection } from "./sections/AppearanceSection";
import { JiraSection } from "./sections/JiraSection";
import { BitbucketSection } from "./sections/BitbucketSection";
import { CalendarSection } from "./sections/CalendarSection";
import { ClickupSection } from "./sections/ClickupSection";
import { DocsSection } from "./sections/DocsSection";
import { GithubSection } from "./sections/GithubSection";
import { GitlabSection } from "./sections/GitlabSection";
import { GoogleSection } from "./sections/GoogleSection";
import { LinearSection } from "./sections/LinearSection";
import { LocalTasksSection } from "./sections/LocalTasksSection";
import { ModulesSection } from "./sections/ModulesSection";
import { SlackSection } from "./sections/SlackSection";
import { TeamsSection } from "./sections/TeamsSection";
import { WhatsappSection } from "./sections/WhatsappSection";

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
        {/* pb-28 keeps the last panel clear of the floating dock that overlaps the bottom */}
        <div className="mx-auto flex max-w-[760px] flex-col gap-4 px-6 pt-8 pb-28">
          <SectionBody section={section} />
        </div>
      </div>
    </main>
  );
}
