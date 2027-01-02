import { useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ConnectionReadout, SettingsPanel } from "../SettingsPanel";
import {
  clearLlmConfig,
  errorText,
  getLlmConfig,
  setLlmConfig,
  testLlmConnection,
} from "@/lib/commands";
import { ASSISTANT_KEYS } from "@/lib/assistantQueries";
import { useModules } from "@/lib/modules";
import { FilesToolsPanel } from "@/features/files/FilesToolsPanel";
import { SectionHeader } from "../SectionHeader";
import { AssistantPanel } from "./AssistantPanel";
import { LangfusePanel } from "./LangfusePanel";
import { ModelServerPanel } from "./ModelServerPanel";
import { PhonePanel } from "./PhonePanel";
import { ProjectsPanel } from "./ProjectsPanel";
import { RemoteModelPanel, useRemoteModel } from "./RemoteModelPanel";

const DEFAULT_BASE_URL = "http://127.0.0.1:8080";
const DEFAULT_MODEL = "qwen4-35b-a3b";

export function AiSection() {
  const qc = useQueryClient();
  const remote = Boolean(useRemoteModel().data?.on);
  const { isActive } = useModules();
  // Local llama.cpp model connection (used by both the assistant and report write-ups).
  // The optional key is paste-once like other secrets — cleared from state immediately
  // and never echoed back.
  const { data: llmCfg } = useQuery({ queryKey: ["llm-config"], queryFn: getLlmConfig });
  const [urlInput, setUrlInput] = useState<string | null>(null);
  const [modelInput, setModelInput] = useState<string | null>(null);
  const [keyInput, setKeyInput] = useState("");
  const [editing, setEditing] = useState(false);
  const [saving, setSaving] = useState(false);

  const invalidateLlm = () => {
    void qc.invalidateQueries({ queryKey: ["llm-config"] });
    void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.status });
    void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.modelServer });
  };

  const resetForm = () => {
    setUrlInput(null);
    setModelInput(null);
    setKeyInput("");
  };

  const testMut = useMutation({
    mutationFn: () => testLlmConnection(),
    onSuccess: (models) =>
      gooeyToast.success(
        models.length === 0
          ? "Connection OK"
          : `Connection OK — ${models.length} model${models.length === 1 ? "" : "s"} available`,
      ),
    onError: (err) => gooeyToast.error("Connection test failed", { description: errorText(err) }),
  });

  const clearMut = useMutation({
    mutationFn: () => clearLlmConfig(),
    onSuccess: () => {
      resetForm();
      setEditing(false);
      gooeyToast.success("Model settings cleared");
      invalidateLlm();
    },
    onError: (err) => gooeyToast.error("Could not clear model settings", { description: errorText(err) }),
  });

  const busy = saving || testMut.isPending || clearMut.isPending;
  const unconfigured = llmCfg === null;
  const showForm = unconfigured || (Boolean(llmCfg) && editing);
  const baseUrlValue = urlInput ?? llmCfg?.baseUrl ?? DEFAULT_BASE_URL;
  const modelValue = modelInput ?? llmCfg?.model ?? DEFAULT_MODEL;

  const toggleEditing = () => {
    resetForm();
    setEditing((prev) => !prev);
  };

  // Direct async (not a TanStack mutation) so the key never enters the mutation cache.
  const handleSave = async (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    const baseUrl = baseUrlValue.trim();
    const model = modelValue.trim();
    if (!baseUrl || !model) return;
    const key = keyInput.trim() || null;
    setKeyInput(""); // clear the secret from component state immediately
    setSaving(true);
    try {
      await setLlmConfig(baseUrl, model, key);
      resetForm();
      setEditing(false);
      gooeyToast.success("Model settings saved");
      invalidateLlm();
    } catch (err) {
      gooeyToast.error("Could not save model settings", { description: errorText(err) });
    } finally {
      setSaving(false);
    }
  };

  const connectionPanel = (
    <section aria-labelledby="model-panel-title" className="flex flex-col gap-2">
      <h2 id="model-panel-title" className="text-[13px] font-semibold tracking-tight text-foreground">
        Advanced
      </h2>
      <SettingsPanel>
        <ConnectionReadout
          lamp={llmCfg ? "neutral" : "off"}
          text={
            llmCfg === undefined
              ? "Checking…"
              : llmCfg === null
                ? "No model configured — reports show plain facts"
                : llmCfg.model
          }
          detail={llmCfg ? `${llmCfg.baseUrl}${llmCfg.hasApiKey ? " · key saved" : ""}` : undefined}
          actions={
            llmCfg ? (
              <>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  aria-expanded={editing}
                  aria-controls={editing ? "llm-config-form" : undefined}
                  disabled={busy}
                  onClick={toggleEditing}
                >
                  Change
                </Button>
                <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => testMut.mutate()}>
                  Test connection
                </Button>
                <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={() => clearMut.mutate()}>
                  Clear
                </Button>
              </>
            ) : undefined
          }
        />
        {showForm && (
          <form
            id="llm-config-form"
            className="dash-zone grid gap-x-3 gap-y-3 px-4 py-4 sm:grid-cols-2"
            onSubmit={handleSave}
          >
            <div className="flex flex-col gap-2 sm:col-span-2">
              <Label htmlFor="llm-url">Address</Label>
              <Input
                id="llm-url"
                type="text"
                autoComplete="off"
                placeholder={DEFAULT_BASE_URL}
                value={baseUrlValue}
                onChange={(e) => setUrlInput(e.currentTarget.value)}
                disabled={busy}
              />
            </div>
            <div className="flex flex-col gap-2">
              <Label htmlFor="llm-model">Model</Label>
              <Input
                id="llm-model"
                type="text"
                autoComplete="off"
                placeholder={DEFAULT_MODEL}
                value={modelValue}
                onChange={(e) => setModelInput(e.currentTarget.value)}
                disabled={busy}
              />
            </div>
            <div className="flex flex-col gap-2">
              <Label htmlFor="llm-key">Key (optional)</Label>
              <Input
                id="llm-key"
                type="password"
                autoComplete="off"
                placeholder={
                  !llmCfg?.hasApiKey
                    ? "Optional"
                    : baseUrlValue.trim() === llmCfg.baseUrl
                      ? "Leave empty to keep the saved key"
                      : "Enter the key for the new address"
                }
                value={keyInput}
                onChange={(e) => setKeyInput(e.currentTarget.value)}
                disabled={busy}
              />
            </div>
            <p className="text-[12px] text-muted-foreground sm:col-span-2">
              Stored in the system keychain and never shown again.
            </p>
            <div className="flex items-center gap-2 sm:col-span-2">
              <Button type="submit" disabled={busy || !baseUrlValue.trim() || !modelValue.trim()}>
                Save
              </Button>
              {llmCfg && (
                <Button type="button" variant="ghost" disabled={busy} onClick={toggleEditing}>
                  Cancel
                </Button>
              )}
            </div>
          </form>
        )}
      </SettingsPanel>
    </section>
  );

  return (
    <>
      <SectionHeader
        title="Assistant"
        description={
          remote
            ? "Your assistant uses the model on your desktop. Its tools run on this computer."
            : "Your assistant runs on this computer with llama.cpp. It also writes up your reports."
        }
      />
      {/* As many columns as fit; each panel stays whole. */}
      <div className="columns-[420px] gap-5 [&>*]:mb-5 [&>*]:break-inside-avoid">
        <RemoteModelPanel />
        {isActive("files") && <FilesToolsPanel />}
        {!remote && <ModelServerPanel />}
        <AssistantPanel />
        <PhonePanel />
        <ProjectsPanel />
        <LangfusePanel />
        {!remote && connectionPanel}
      </div>
    </>
  );
}
