import { useState } from "react";
import { Menu } from "@base-ui/react/menu";
import { useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import { IndicatorLamp, type Lamp } from "@/components/IndicatorLamp";
import { Button } from "@/components/ui/button";
import { ASSISTANT_KEYS, useModelServerStatus } from "@/lib/assistantQueries";
import {
  chooseLlamaServer,
  chooseModelsFile,
  chooseModelsFolder,
  clearLlamaServer,
  errorText,
  loadServerModel,
  setAssistantModel,
  setModelServerAutostart,
  startModelServer,
  stopModelServer,
  unloadServerModel,
  type ModelServerStatus,
  type ServerModelState,
} from "@/lib/commands";
import { useModules } from "@/lib/modules";
import { ConnectionReadout, SettingsPanel, SettingsZone, Switch } from "../SettingsPanel";

const MENU_POPUP_CLASS =
  "glass min-w-44 rounded-[12px] p-1 text-popover-foreground outline-none";
const MENU_ITEM_CLASS =
  "flex cursor-pointer items-center rounded-[8px] px-2.5 py-1.5 text-[13px] text-foreground outline-none select-none data-[highlighted]:bg-foreground/[0.06]";

function serverReadout(status: ModelServerStatus): { lamp: Lamp; text: string; detail?: string } {
  const detail = status.modelsName ?? undefined;
  switch (status.state) {
    case "starting":
      return { lamp: "warning", text: "Starting…", detail };
    case "running":
      return { lamp: "success", text: "Running", detail };
    case "outside":
      return { lamp: "info", text: "Running, started outside Astryn", detail };
    case "off":
    default:
      return { lamp: "off", text: "Off", detail };
  }
}

function modelStateInfo(state: ServerModelState): { lamp: Lamp; label: string } {
  switch (state) {
    case "loaded":
    case "sleeping":
      return { lamp: "success", label: "Loaded" };
    case "loading":
      return { lamp: "warning", label: "Loading" };
    case "failed":
      return { lamp: "danger", label: "Failed" };
    case "unloaded":
    default:
      return { lamp: "off", label: "Not loaded" };
  }
}

export function ModelServerPanel() {
  const qc = useQueryClient();
  const llmOn = useModules().isActive("llm");
  const { data: status } = useModelServerStatus();
  const [busy, setBusy] = useState(false);

  if (!llmOn || !status) return null;

  const isSetUp = status.programSet && status.modelsSet;

  const applyStatus = (next: ModelServerStatus, refreshDocs = false) => {
    qc.setQueryData(ASSISTANT_KEYS.modelServer, next);
    void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.status });
    void qc.invalidateQueries({ queryKey: ["llm-config"] });
    if (refreshDocs) {
      void qc.invalidateQueries({ queryKey: ["docs-gpu-status"] });
    }
  };

  const run = async (
    label: string,
    fn: () => Promise<ModelServerStatus>,
    refreshDocs = false,
  ) => {
    if (busy) return;
    setBusy(true);
    try {
      const next = await fn();
      applyStatus(next, refreshDocs);
    } catch (err) {
      gooeyToast.error(label, { description: errorText(err) });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.modelServer });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.status });
    } finally {
      setBusy(false);
    }
  };

  if (!isSetUp) {
    return (
      <SettingsPanel label="Model server">
        <SettingsZone
          title="Model server"
          hint="Astryn starts llama.cpp for you. Choose the program and your models once."
        />
        <SettingsZone
          title="llama-server"
          hint={status.programSet ? "Program selected" : undefined}
          aside={
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={busy}
              onClick={() => void run("Couldn't choose llama-server", chooseLlamaServer, true)}
            >
              {status.programSet ? "Change…" : "Choose…"}
            </Button>
          }
        />
        <SettingsZone
          title="Models"
          hint={status.modelsSet && status.modelsName ? status.modelsName : undefined}
          aside={
            <div className="flex flex-wrap items-center gap-1.5">
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => void run("Couldn't choose models list", chooseModelsFile)}
              >
                Choose list (.ini)…
              </Button>
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => void run("Couldn't choose models folder", chooseModelsFolder)}
              >
                Choose folder…
              </Button>
            </div>
          }
        />
      </SettingsPanel>
    );
  }

  const readout = serverReadout(status);
  const canShowModels = status.state === "running" || status.state === "outside";

  return (
    <SettingsPanel label="Model server">
      <ConnectionReadout
        {...readout}
        actions={
          <>
            {status.state === "off" && (
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => void run("Couldn't start the model server", startModelServer)}
              >
                Start
              </Button>
            )}
            {status.state === "starting" && (
              <Button type="button" variant="outline" size="sm" disabled>
                Starting…
              </Button>
            )}
            {status.state === "running" && (
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => void run("Couldn't stop the model server", stopModelServer)}
              >
                Stop
              </Button>
            )}
          </>
        }
      />

      {status.error && (
        <div className="dash-zone px-4 py-2.5">
          <p role="alert" className="text-[12px] text-destructive">
            {status.error}
          </p>
        </div>
      )}

      <SettingsZone
        title="Start it when the assistant needs it"
        hint="Also for scheduled briefs. It stops when Astryn closes."
        aside={
          <Switch
            label="Start it when the assistant needs it"
            checked={status.autostart}
            disabled={busy}
            onChange={(on) =>
              void run("Couldn't update automatic start", () => setModelServerAutostart(on))
            }
          />
        }
      />

      {canShowModels && (
        <SettingsZone title="Models">
          {status.models.length === 0 ? (
            <p className="text-[13px] text-muted-foreground">No models listed.</p>
          ) : (
            <ul className="flex flex-col gap-1.5">
              {status.models.map((m) => {
                const info = modelStateInfo(m.state);
                const isLoaded = m.state === "loaded" || m.state === "sleeping";
                const isLoading = m.state === "loading";
                const isAssistant = status.assistantModel === m.id;
                return (
                  <li
                    key={m.id}
                    className="-mx-2 flex flex-wrap items-center gap-x-3 gap-y-1.5 rounded-lg px-2 py-1.5 transition-colors hover:bg-foreground/[0.04]"
                  >
                    <IndicatorLamp tone={info.lamp} />
                    <span className="min-w-0 flex-1 truncate font-mono text-[12.5px] text-foreground">
                      {m.id}
                    </span>
                    <span className="shrink-0 text-[12px] text-muted-foreground">{info.label}</span>
                    {isAssistant ? (
                      <span className="shrink-0 text-[12px] font-medium text-foreground">
                        Used by the assistant
                      </span>
                    ) : (
                      <Button
                        type="button"
                        variant="ghost"
                        size="xs"
                        disabled={busy}
                        onClick={() =>
                          void run("Couldn't choose assistant model", () => setAssistantModel(m.id))
                        }
                      >
                        Use for assistant
                      </Button>
                    )}
                    {isLoaded ? (
                      <Button
                        type="button"
                        variant="outline"
                        size="xs"
                        disabled={busy}
                        onClick={() =>
                          void run("Couldn't unload model", () => unloadServerModel(m.id))
                        }
                      >
                        Unload
                      </Button>
                    ) : (
                      <Button
                        type="button"
                        variant="outline"
                        size="xs"
                        disabled={busy || isLoading}
                        onClick={() => void run("Couldn't load model", () => loadServerModel(m.id))}
                      >
                        {isLoading ? "Loading" : "Load"}
                      </Button>
                    )}
                  </li>
                );
              })}
            </ul>
          )}
        </SettingsZone>
      )}

      <div className="dash-zone flex flex-wrap items-center gap-1.5 px-4 py-2.5">
        <Button
          type="button"
          variant="ghost"
          size="sm"
          disabled={busy}
          onClick={() => void run("Couldn't choose llama-server", chooseLlamaServer, true)}
        >
          Change program…
        </Button>
        <Menu.Root>
          <Menu.Trigger
            disabled={busy}
            className="inline-flex h-7 items-center justify-center rounded-[min(var(--radius-md),12px)] px-2.5 text-[0.8rem] font-medium text-foreground transition-colors hover:bg-muted disabled:pointer-events-none disabled:opacity-50"
          >
            Change models…
          </Menu.Trigger>
          <Menu.Portal>
            <Menu.Positioner side="bottom" align="start" sideOffset={4} className="z-50">
              <Menu.Popup className={MENU_POPUP_CLASS}>
                <Menu.Item
                  className={MENU_ITEM_CLASS}
                  onClick={() => void run("Couldn't choose models list", chooseModelsFile)}
                >
                  Choose list (.ini)…
                </Menu.Item>
                <Menu.Item
                  className={MENU_ITEM_CLASS}
                  onClick={() => void run("Couldn't choose models folder", chooseModelsFolder)}
                >
                  Choose folder…
                </Menu.Item>
              </Menu.Popup>
            </Menu.Positioner>
          </Menu.Portal>
        </Menu.Root>
        <Button
          type="button"
          variant="ghost"
          size="sm"
          disabled={busy}
          onClick={() => void run("Couldn't remove model server", clearLlamaServer, true)}
        >
          Remove
        </Button>
      </div>
    </SettingsPanel>
  );
}
