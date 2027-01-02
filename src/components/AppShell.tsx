import { lazy, Suspense, useEffect, useState } from "react";
import { useSyncLoop } from "@/lib/queries";
import { useJiraSync } from "@/lib/jiraQueries";
import { useLocalBackup } from "@/lib/localTaskQueries";
import { useModules } from "@/lib/modules";
import { useAssistantEvents, useAssistantStatus } from "@/lib/assistantQueries";
import { AssistantPanelProvider, useAssistantPanel } from "@/lib/assistantPanel";
import { useBackgroundSync } from "@/lib/useBackgroundSync";
import { WorkspaceProvider } from "@/lib/tabs";
import { SplitLayout } from "@/components/SplitLayout";
import { ModulePicker } from "@/features/onboarding/ModulePicker";
import { Sidebar } from "@/components/Sidebar";
import { TaskDrawer } from "@/features/drawer/TaskDrawer";
import { IssueMenuProvider } from "@/features/issues/IssueContextMenu";
import { CommandPaletteProvider } from "@/features/command/CommandPalette";

const AssistantDrawer = lazy(() =>
  import("@/features/assistant/AssistantDrawer").then((m) => ({ default: m.AssistantDrawer })),
);

const MermaidRenderer = lazy(() =>
  import("@/features/files/MermaidRenderer").then((m) => ({ default: m.MermaidRenderer })),
);

function AssistantEvents() {
  useAssistantEvents();
  return null;
}

function Shell() {
  const { isActive } = useModules();
  const { data: assistantStatus } = useAssistantStatus();
  const assistantActive = isActive("llm") && Boolean(assistantStatus?.enabled);
  const { open: assistantOpen, setOpen: setAssistantOpen } = useAssistantPanel();
  const [assistantLoaded, setAssistantLoaded] = useState(false);

  useEffect(() => {
    if (!assistantActive) {
      setAssistantLoaded(false);
      if (assistantOpen) setAssistantOpen(false);
    } else if (assistantOpen) {
      setAssistantLoaded(true);
    }
  }, [assistantActive, assistantOpen, setAssistantOpen]);

  // The background sync is Linear's; other trackers (local tasks) have nothing to pull.
  const { isSyncing, refresh } = useSyncLoop(isActive("linear"));
  // Jira pulls its picked projects in the background while the module is on.
  useJiraSync();
  // Code, chat, mail and calendar stay fresh without their pages open; Rust sends notices.
  useBackgroundSync();
  // Local tasks exist only here: write the daily backup as soon as the app opens.
  useLocalBackup({ notify: true });

  return (
    <div className="relative flex h-screen bg-sidebar text-foreground">
      {assistantActive && <AssistantEvents />}
      {assistantActive && isActive("files") && (
        <Suspense fallback={null}>
          <MermaidRenderer />
        </Suspense>
      )}
      <Sidebar isSyncing={isSyncing} refresh={refresh} />
      <SplitLayout />
      {assistantActive && (assistantLoaded || assistantOpen) && (
        <Suspense fallback={null}>
          <AssistantDrawer />
        </Suspense>
      )}
      <TaskDrawer />
    </div>
  );
}

export function AppShell() {
  const { ready, data } = useModules();
  // The picker renders outside the providers so their global shortcuts are not registered behind it.
  if (ready && data?.onboarded === false) return <ModulePicker />;

  return (
    <WorkspaceProvider>
      <AssistantPanelProvider>
        {/* Palette outside the issue menu: the menu's "Create" actions open the
            seeded create modal via useCommandPalette. */}
        <CommandPaletteProvider>
          <IssueMenuProvider>
            <Shell />
          </IssueMenuProvider>
        </CommandPaletteProvider>
      </AssistantPanelProvider>
    </WorkspaceProvider>
  );
}
