import { useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import { ChevronDown } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ConnectionReadout, SettingsPanel } from "../SettingsPanel";
import {
  clearLlmConfig,
  errorText,
  getLlmConfig,
  getLlmPresets,
  getLocalModelStatus,
  setLlmConfig,
  testLlmConnection,
} from "@/lib/commands";
import { ASSISTANT_KEYS } from "@/lib/assistantQueries";
import { SectionHeader } from "../SectionHeader";
import { AssistantPanel } from "./AssistantPanel";
import { LocalModelPanel } from "./LocalModelPanel";
import { PhonePanel } from "./PhonePanel";
import { ProjectsPanel } from "./ProjectsPanel";

const DEFAULT_PROVIDER = "ollama";

export function AiSection() {
  const qc = useQueryClient();
  // AI provider (report generators). Provider/URL/model prefill from the saved
  // config (null local state = "not edited yet"); picking a preset fills its URL
  // and default model. The API key is paste-once like the other secrets —
  // cleared from state immediately and never echoed back.
  const { data: llmCfg } = useQuery({ queryKey: ["llm-config"], queryFn: getLlmConfig });
  const { data: presets } = useQuery({
    queryKey: ["llm-presets"],
    queryFn: getLlmPresets,
    staleTime: Infinity,
  });
  const { data: localModel } = useQuery({ queryKey: ["local-model"], queryFn: getLocalModelStatus });
  const [providerSel, setProviderSel] = useState<string | null>(null);
  const [llmUrl, setLlmUrl] = useState<string | null>(null);
  const [llmModel, setLlmModel] = useState<string | null>(null);
  const [llmKeyInput, setLlmKeyInput] = useState("");
  const [llmSaving, setLlmSaving] = useState(false);
  const invalidateLlm = () => {
    void qc.invalidateQueries({ queryKey: ["llm-config"] });
    void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.status });
  };

  const provider = providerSel ?? llmCfg?.provider ?? DEFAULT_PROVIDER;
  const preset = presets?.find((p) => p.id === provider);
  const onDevice = preset?.onDevice ?? false;
  const sameAsSaved = llmCfg?.provider === provider;

  const pickProvider = (id: string) => {
    setProviderSel(id);
    setLlmKeyInput("");
    const next = presets?.find((p) => p.id === id);
    if (llmCfg?.provider === id) {
      // Back to what is saved.
      setLlmUrl(null);
      setLlmModel(null);
    } else {
      setLlmUrl(next?.baseUrl ?? "");
      setLlmModel(next?.defaultModel ?? "");
    }
  };

  const llmTestMut = useMutation({
    mutationFn: () => testLlmConnection(),
    onSuccess: (models) =>
      gooeyToast.success(
        models.length === 0
          ? "Endpoint OK"
          : `Endpoint OK — ${models.length} model${models.length === 1 ? "" : "s"} available`,
      ),
    onError: (err) => gooeyToast.error("Endpoint test failed", { description: errorText(err) }),
  });
  const llmClearMut = useMutation({
    mutationFn: () => clearLlmConfig(),
    onSuccess: () => {
      setProviderSel(null);
      setLlmUrl(null);
      setLlmModel(null);
      gooeyToast.success("AI provider cleared");
      invalidateLlm();
    },
    onError: (err) => gooeyToast.error("Could not clear the provider", { description: errorText(err) }),
  });
  const llmBusy = llmSaving || llmTestMut.isPending || llmClearMut.isPending;

  // Direct async (not a TanStack mutation) so the key never enters the mutation cache.
  const handleLlmSave = async (e: FormEvent) => {
    e.preventDefault();
    if (llmBusy) return;
    const baseUrl = onDevice ? "" : (llmUrl ?? (sameAsSaved ? llmCfg?.baseUrl : "") ?? "").trim();
    const model = onDevice ? "" : (llmModel ?? (sameAsSaved ? llmCfg?.model : "") ?? "").trim();
    if (!onDevice && (!baseUrl || !model)) return;
    const key = onDevice ? null : llmKeyInput.trim() || null;
    setLlmKeyInput(""); // clear the secret from component state immediately
    setLlmSaving(true);
    try {
      await setLlmConfig(provider, baseUrl, model, key);
      gooeyToast.success("AI provider saved");
      invalidateLlm();
    } catch (err) {
      gooeyToast.error("Could not save the provider", { description: errorText(err) });
    } finally {
      setLlmSaving(false);
    }
  };

  return (
    <>
      <SectionHeader
        title="AI"
        description="The model that writes up your generated reports: a hosted API, Ollama, or a model on this computer."
      />
      <SettingsPanel label="AI connection">
        <ConnectionReadout
          lamp={llmCfg ? "neutral" : "off"}
          text={
            llmCfg === undefined
              ? "Checking…"
              : llmCfg === null
                ? "No AI provider — reports show plain facts"
                : llmCfg.model
          }
          detail={
            llmCfg
              ? llmCfg.provider === "local"
                ? "On this computer"
                : `${llmCfg.baseUrl}${llmCfg.hasApiKey ? " · key saved" : ""}`
              : undefined
          }
          actions={llmCfg ? (
            <>
              <Button type="button" variant="outline" size="sm" disabled={llmBusy} onClick={() => llmTestMut.mutate()}>
                Test connection
              </Button>
              <Button type="button" variant="ghost" size="sm" disabled={llmBusy} onClick={() => llmClearMut.mutate()}>
                Clear
              </Button>
            </>
          ) : undefined}
        />
        <form className="dash-zone grid gap-x-3 gap-y-3 px-4 py-4 sm:grid-cols-2" onSubmit={handleLlmSave}>
          <div className="flex flex-col gap-2 sm:col-span-2">
            <Label htmlFor="llm-provider">Provider</Label>
            <div className="relative">
              <select
                id="llm-provider"
                value={provider}
                onChange={(e) => pickProvider(e.currentTarget.value)}
                disabled={llmBusy || !presets}
                className="h-[34px] w-full appearance-none cursor-pointer rounded-lg border-0 bg-muted pl-2.5 pr-8 text-[13px] text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50"
              >
                {(presets ?? []).map((p) => (
                  <option key={p.id} value={p.id} className="bg-popover text-foreground">
                    {p.label}
                  </option>
                ))}
              </select>
              <ChevronDown
                aria-hidden
                className="pointer-events-none absolute top-1/2 right-2.5 size-4 -translate-y-1/2 text-muted-foreground"
              />
            </div>
          </div>
          {onDevice ? (
            <LocalModelPanel />
          ) : (
            <>
              <div className="flex flex-col gap-2 sm:col-span-2">
                <Label htmlFor="llm-url">AI endpoint (OpenAI-compatible)</Label>
                <Input
                  id="llm-url"
                  type="text"
                  autoComplete="off"
                  placeholder="http://localhost:11434"
                  value={llmUrl ?? (sameAsSaved ? llmCfg?.baseUrl : "") ?? ""}
                  onChange={(e) => setLlmUrl(e.currentTarget.value)}
                  disabled={llmBusy}
                />
              </div>
              <div className="flex flex-col gap-2">
                <Label htmlFor="llm-model">Model</Label>
                <Input
                  id="llm-model"
                  type="text"
                  autoComplete="off"
                  placeholder="model name"
                  value={llmModel ?? (sameAsSaved ? llmCfg?.model : "") ?? ""}
                  onChange={(e) => setLlmModel(e.currentTarget.value)}
                  disabled={llmBusy}
                />
              </div>
              <div className="flex flex-col gap-2">
                <Label htmlFor="llm-key">{preset?.needsKey ? "API key" : "API key (optional)"}</Label>
                <Input
                  id="llm-key"
                  type="password"
                  autoComplete="off"
                  placeholder={
                    sameAsSaved && llmCfg?.hasApiKey
                      ? "Saved — leave blank to keep it"
                      : preset?.needsKey
                        ? "Paste your key"
                        : "Not needed for Ollama"
                  }
                  value={llmKeyInput}
                  onChange={(e) => setLlmKeyInput(e.currentTarget.value)}
                  disabled={llmBusy}
                />
              </div>
              <p className="text-[12px] text-muted-foreground sm:col-span-2">
                The key is stored in the system keychain and never shown again. Switching provider
                drops the old key so it is never sent to a different service.
              </p>
            </>
          )}
          <div className="sm:col-span-2">
            <Button type="submit" disabled={llmBusy || (onDevice && !localModel?.present)}>
              {onDevice ? "Use on-device model" : "Save provider"}
            </Button>
          </div>
        </form>
      </SettingsPanel>
      <AssistantPanel />
      <PhonePanel />
      <ProjectsPanel />
    </>
  );
}
