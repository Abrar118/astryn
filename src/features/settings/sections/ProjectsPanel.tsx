import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import { Button } from "@/components/ui/button";
import { ASSISTANT_KEYS, useAssistantProjects } from "@/lib/assistantQueries";
import {
  addAssistantProject,
  errorText,
  removeAssistantProject,
} from "@/lib/commands";
import { useModules } from "@/lib/modules";
import { SettingsPanel, SettingsZone } from "../SettingsPanel";

const MAX_PROJECTS = 20;

export function ProjectsPanel() {
  const qc = useQueryClient();
  const llmOn = useModules().isActive("llm");
  const { data: projects = [], isLoading } = useAssistantProjects();
  const [busy, setBusy] = useState(false);

  if (!llmOn) return null;

  const atLimit = projects.length >= MAX_PROJECTS;

  const handleAdd = async () => {
    if (busy || atLimit) return;
    setBusy(true);
    try {
      const saved = await addAssistantProject();
      if (!saved) return; // picker cancelled
      await qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.projects });
      gooeyToast.success(`Added ${saved.name}`);
    } catch (err) {
      gooeyToast.error("Couldn't add the project", { description: errorText(err) });
    } finally {
      setBusy(false);
    }
  };

  const handleRemove = async (id: number) => {
    if (busy) return;
    setBusy(true);
    try {
      await removeAssistantProject(id);
      await qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.projects });
    } catch (err) {
      gooeyToast.error("Couldn't remove the project", { description: errorText(err) });
    } finally {
      setBusy(false);
    }
  };

  return (
    <SettingsPanel label="Projects the assistant may open">
      <SettingsZone
        title="Projects the assistant may open"
        hint="Only Git repositories you add here can be opened by the assistant. The model only sees project names and IDs, never paths. At most 20."
        aside={
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={busy || atLimit}
            onClick={() => void handleAdd()}
          >
            Add folder…
          </Button>
        }
      >
        {isLoading ? (
          <p className="text-[13px] text-muted-foreground">Loading…</p>
        ) : projects.length === 0 ? (
          <p className="text-[13px] text-muted-foreground">No projects added yet.</p>
        ) : (
          <ul className="flex flex-col gap-1.5">
            {projects.map((project) => (
              <li key={project.id} className="-mx-2 flex items-center gap-3 rounded-lg px-2 py-2 transition-colors hover:bg-foreground/[0.04]">
                <div className="min-w-0 flex-1">
                  <p className="truncate text-[13px] font-medium text-foreground">{project.name}</p>
                  <p className="break-all font-mono text-[12px] text-muted-foreground">{project.path}</p>
                </div>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  disabled={busy}
                  aria-label={`Remove ${project.name}`}
                  onClick={() => void handleRemove(project.id)}
                >
                  Remove
                </Button>
              </li>
            ))}
          </ul>
        )}
      </SettingsZone>
    </SettingsPanel>
  );
}
