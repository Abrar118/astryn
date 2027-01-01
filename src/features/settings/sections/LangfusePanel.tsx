import { useState, type FormEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import {
  errorText,
  getLangfuseSettings,
  removeLangfuseKeys,
  sendLangfuseTestTrace,
  setLangfuseSettings,
  type LangfuseStatus,
} from "@/lib/commands";
import { useModules } from "@/lib/modules";
import { SettingsPanel, SettingsZone, Switch } from "../SettingsPanel";

const LANGFUSE_QUERY_KEY = ["assistant", "langfuse"] as const;

const FIELD_CLASS =
  "w-full rounded-lg border-0 bg-muted px-2.5 py-2 text-[13px] text-foreground outline-none ring-0 placeholder:text-muted-foreground focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50";

export function LangfusePanel() {
  const qc = useQueryClient();
  const llmOn = useModules().isActive("llm");
  const { data: status } = useQuery({
    queryKey: LANGFUSE_QUERY_KEY,
    queryFn: getLangfuseSettings,
    enabled: llmOn,
  });
  const [hostDraft, setHostDraft] = useState<string | null>(null);
  const [publicDraft, setPublicDraft] = useState<string | null>(null);
  const [secretKey, setSecretKey] = useState("");
  const [busy, setBusy] = useState(false);

  if (!llmOn || !status) return null;

  const host = hostDraft ?? status.host;
  const publicKey = publicDraft ?? status.publicKey;
  const hasKeys = status.publicKey !== "" && status.hasSecretKey;
  const hasAnyKey = status.publicKey !== "" || status.hasSecretKey;

  const run = async (failure: string, action: () => Promise<void>) => {
    if (busy) return;
    setBusy(true);
    try {
      await action();
    } catch (err) {
      gooeyToast.error(failure, { description: errorText(err) });
    } finally {
      setBusy(false);
    }
  };

  const apply = (next: LangfuseStatus) => qc.setQueryData(LANGFUSE_QUERY_KEY, next);

  const handleSave = (event: FormEvent) => {
    event.preventDefault();
    void run("Couldn't save Langfuse", async () => {
      apply(await setLangfuseSettings({ enabled: status.enabled, host, publicKey, secretKey }));
      setHostDraft(null);
      setPublicDraft(null);
      setSecretKey("");
      gooeyToast.success("Saved");
    });
  };

  // The switch uses what is saved, so turning it off never depends on the fields.
  const handleToggle = (enabled: boolean) =>
    void run("Couldn't change Langfuse", async () => {
      apply(
        await setLangfuseSettings({ enabled, host: status.host, publicKey: "", secretKey: "" }),
      );
    });

  const handleTest = () =>
    void run("Test trace failed", async () => {
      gooeyToast.success(await sendLangfuseTestTrace());
      await qc.invalidateQueries({ queryKey: LANGFUSE_QUERY_KEY });
    });

  const handleRemove = () =>
    void run("Couldn't remove the keys", async () => {
      apply(await removeLangfuseKeys());
      setPublicDraft(null);
      setSecretKey("");
    });

  return (
    <SettingsPanel label="Langfuse">
      <SettingsZone
        title="Langfuse"
        hint="Sends the assistant's full prompts, thinking and tool results, including mail and messages, to this server."
        aside={
          <Switch
            label="Send traces to Langfuse"
            checked={status.enabled}
            disabled={busy || (!hasKeys && !status.enabled)}
            onChange={handleToggle}
          />
        }
      >
        <form className="flex flex-col gap-2" onSubmit={handleSave}>
          <Label htmlFor="langfuse-host">Host</Label>
          <input
            id="langfuse-host"
            type="url"
            autoComplete="off"
            spellCheck={false}
            placeholder="https://cloud.langfuse.com"
            value={host}
            disabled={busy}
            onChange={(e) => setHostDraft(e.currentTarget.value)}
            className={FIELD_CLASS}
          />
          <Label htmlFor="langfuse-public-key">Public key</Label>
          <input
            id="langfuse-public-key"
            type="text"
            autoComplete="off"
            spellCheck={false}
            value={publicKey}
            disabled={busy}
            onChange={(e) => setPublicDraft(e.currentTarget.value)}
            className={FIELD_CLASS}
          />
          <Label htmlFor="langfuse-secret-key">Secret key</Label>
          <input
            id="langfuse-secret-key"
            type="password"
            autoComplete="off"
            placeholder={status.hasSecretKey ? "Saved. Leave empty to keep it." : ""}
            value={secretKey}
            disabled={busy}
            onChange={(e) => setSecretKey(e.currentTarget.value)}
            className={FIELD_CLASS}
          />
          <div className="flex flex-wrap gap-2 pt-1">
            <Button type="submit" size="sm" disabled={busy}>
              Save
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={busy || !hasKeys}
              onClick={handleTest}
            >
              Send a test trace
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              disabled={busy || !hasAnyKey}
              onClick={handleRemove}
            >
              Remove keys
            </Button>
          </div>
        </form>
        {status.lastError && (
          <p className="text-[13px] text-muted-foreground">Last send problem: {status.lastError}</p>
        )}
      </SettingsZone>
    </SettingsPanel>
  );
}
