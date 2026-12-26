import { useSyncLoop } from "@/lib/queries";
import { useJiraSync } from "@/lib/jiraQueries";
import { useLocalBackup } from "@/lib/localTaskQueries";
import { useModules } from "@/lib/modules";
import { useBackgroundSync } from "@/lib/useBackgroundSync";
import { useAlerts } from "@/features/alerts/useAlerts";
import { WorkspaceProvider } from "@/lib/tabs";
import { SplitLayout } from "@/components/SplitLayout";
import { ModulePicker } from "@/features/onboarding/ModulePicker";
import { Dock } from "@/components/Dock";
import { TaskDrawer } from "@/features/drawer/TaskDrawer";
import { IssueMenuProvider } from "@/features/issues/IssueContextMenu";
import { CommandPaletteProvider } from "@/features/command/CommandPalette";

function Shell() {
  const { isActive } = useModules();
  // The background sync is Linear's; other trackers (local tasks) have nothing to pull.
  const { isSyncing, refresh } = useSyncLoop(isActive("linear"));
  // Jira pulls its picked projects in the background while the module is on.
  useJiraSync();
  // Code, chat and calendar stay fresh without their pages open, and new items notify.
  useBackgroundSync();
  useAlerts();
  // Local tasks exist only here: write the daily backup as soon as the app opens.
  useLocalBackup({ notify: true });

  return (
    <div className="relative flex h-screen flex-col bg-sidebar text-foreground">
      <SplitLayout />
      <Dock isSyncing={isSyncing} refresh={refresh} />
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
      {/* Palette outside the issue menu: the menu's "Create" actions open the
          seeded create modal via useCommandPalette. */}
      <CommandPaletteProvider>
        <IssueMenuProvider>
          <Shell />
        </IssueMenuProvider>
      </CommandPaletteProvider>
    </WorkspaceProvider>
  );
}
