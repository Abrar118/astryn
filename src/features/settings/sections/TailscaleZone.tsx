import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { openUrl } from "@tauri-apps/plugin-opener";
import { gooeyToast } from "goey-toast";
import { Button } from "@/components/ui/button";
import { errorText, getTailscaleStatus, setTailscaleServe, type TailscaleStatus } from "@/lib/commands";
import { SettingsZone } from "../SettingsPanel";

const QUERY_KEY = ["assistant", "tailscale"] as const;

function describe(status: TailscaleStatus | undefined): string {
  if (!status) return "Checking Tailscale…";
  if (!status.installed) return "Tailscale isn't installed on this PC.";
  if (!status.signedIn) return "Open Tailscale and sign in, then check again.";
  if (status.approvalUrl) return "Tailscale needs your approval first. Approve it, then turn this on again.";
  if (status.serving === "astryn") return "On. Your devices can reach Astryn over your private network.";
  if (status.serving === "other")
    return "Tailscale is already serving something else on this PC, so Astryn left it alone.";
  return "Off.";
}

/** Turns `tailscale serve` on and off, so no terminal is needed. */
export function TailscaleZone({
  command,
  savedHost,
  onUseName,
  onCopy,
}: {
  command: string;
  savedHost: string;
  onUseName: (name: string) => void;
  onCopy: () => void;
}) {
  const qc = useQueryClient();
  const { data: status, refetch, isFetching } = useQuery({ queryKey: QUERY_KEY, queryFn: getTailscaleStatus });
  const [busy, setBusy] = useState(false);

  const set = async (on: boolean) => {
    setBusy(true);
    try {
      qc.setQueryData(QUERY_KEY, await setTailscaleServe(on));
    } catch (err) {
      gooeyToast.error("Couldn't change Tailscale", { description: errorText(err) });
    } finally {
      setBusy(false);
    }
  };

  const ready = status?.signedIn === true;
  const name = status?.name;

  return (
    <SettingsZone
      title="HTTPS access through Tailscale"
      hint="Lets your phone and other computers connect over your private network. Astryn never uses tailscale funnel."
      aside={
        ready && status.serving !== "other" ? (
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={busy}
            onClick={() => void set(status.serving !== "astryn")}
          >
            {busy ? "Working…" : status.serving === "astryn" ? "Turn off" : "Turn on"}
          </Button>
        ) : (
          <Button type="button" variant="ghost" size="sm" disabled={isFetching} onClick={() => void refetch()}>
            Check again
          </Button>
        )
      }
    >
      <p className="text-[13px] text-foreground">{describe(status)}</p>
      <div className="flex flex-wrap gap-2">
        {status && !status.installed && (
          <Button type="button" variant="outline" size="sm" onClick={() => void openUrl("https://tailscale.com/download")}>
            Get Tailscale
          </Button>
        )}
        {status?.approvalUrl && (
          <Button type="button" variant="outline" size="sm" onClick={() => void openUrl(status.approvalUrl!)}>
            Open approval page
          </Button>
        )}
        {name && name !== savedHost && (
          <Button type="button" variant="outline" size="sm" onClick={() => onUseName(name)}>
            Use {name}
          </Button>
        )}
      </div>
      <div className="flex items-center gap-2 rounded-lg bg-muted px-3 py-2">
        <code className="min-w-0 flex-1 overflow-x-auto font-mono text-[12px] text-muted-foreground">{command}</code>
        <Button type="button" variant="ghost" size="sm" onClick={onCopy}>
          Copy
        </Button>
      </div>
    </SettingsZone>
  );
}
