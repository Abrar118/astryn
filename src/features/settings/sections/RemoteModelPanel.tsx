import { useState, type FormEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ASSISTANT_KEYS } from "@/lib/assistantQueries";
import {
  errorText,
  forgetRemoteModel,
  getRemoteModel,
  pairRemoteModel,
  setRemoteModelOn,
  type RemoteModelSettings,
} from "@/lib/commands";
import { useModules } from "@/lib/modules";
import { SettingsPanel, SettingsZone } from "../SettingsPanel";

export function useRemoteModel() {
  const on = useModules().isActive("llm");
  return useQuery({ queryKey: ASSISTANT_KEYS.remoteModel, queryFn: getRemoteModel, enabled: on });
}

/** Which computer runs the model: this one, or a paired desktop. */
export function RemoteModelPanel() {
  const qc = useQueryClient();
  const { data } = useRemoteModel();
  const [host, setHost] = useState("");
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);

  if (!data) return null;

  const run = async (action: () => Promise<RemoteModelSettings>, done?: string) => {
    if (busy) return;
    setBusy(true);
    setFormError(null);
    try {
      qc.setQueryData(ASSISTANT_KEYS.remoteModel, await action());
      await qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.status });
      setCode("");
      if (done) gooeyToast.success(done);
    } catch (err) {
      setFormError(errorText(err));
    } finally {
      setBusy(false);
    }
  };

  const pair = (e: FormEvent) => {
    e.preventDefault();
    if (!host.trim() || !code.trim()) return;
    void run(() => pairRemoteModel(host, code), "Paired with the desktop");
  };

  return (
    <SettingsPanel label="Where the model runs">
      <SettingsZone
        title="Model"
        hint="Use this computer's model, or the one on your desktop over Tailscale. Tools always run here."
      >
        <div role="group" aria-label="Where the model runs" className="flex gap-2">
          <Button
            type="button"
            size="sm"
            variant={data.on ? "outline" : "default"}
            aria-pressed={!data.on}
            disabled={busy}
            onClick={() => void run(() => setRemoteModelOn(false))}
          >
            This computer
          </Button>
          <Button
            type="button"
            size="sm"
            variant={data.on ? "default" : "outline"}
            aria-pressed={data.on}
            disabled={busy}
            onClick={() => void run(() => setRemoteModelOn(true))}
          >
            Another computer
          </Button>
        </div>

        {data.on && data.paired && (
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="min-w-0 break-all text-[13px] text-foreground">Paired with {data.host}</span>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              disabled={busy}
              onClick={() => void run(forgetRemoteModel)}
            >
              Forget
            </Button>
          </div>
        )}

        {data.on && (
          <form noValidate onSubmit={pair} className="flex flex-col gap-2.5">
            <p className="text-[12px] text-muted-foreground">
              On the desktop, open Settings, Assistant, Phone and other computers, and start pairing.
              {data.paired ? " Pair again here if the desktop asks for it." : ""}
            </p>
            <div className="flex flex-col gap-1">
              <Label htmlFor="remote-model-host">Desktop address</Label>
              <Input
                id="remote-model-host"
                value={host}
                placeholder={data.host ?? "pc.tail1234.ts.net"}
                onChange={(e) => setHost(e.currentTarget.value)}
                disabled={busy}
              />
            </div>
            <div className="flex flex-col gap-1">
              <Label htmlFor="remote-model-code">Pairing code</Label>
              <Input
                id="remote-model-code"
                inputMode="numeric"
                autoComplete="off"
                maxLength={8}
                value={code}
                onChange={(e) => setCode(e.currentTarget.value)}
                disabled={busy}
              />
            </div>
            <div>
              <Button type="submit" size="sm" disabled={busy || !host.trim() || !code.trim()}>
                Pair
              </Button>
            </div>
          </form>
        )}

        {formError && (
          <p role="alert" className="text-[12px] text-destructive">
            {formError}
          </p>
        )}
      </SettingsZone>
    </SettingsPanel>
  );
}
