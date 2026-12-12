import { useEffect, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { gooeyToast } from "goey-toast";
import { Button } from "@/components/ui/button";
import {
  cancelLocalModelDownload,
  downloadLocalModel,
  errorText,
  getLocalModelStatus,
  removeLocalModel,
  type LocalModelProgress,
} from "@/lib/commands";

const gb = (bytes: number) => `${(bytes / 1e9).toFixed(1)} GB`;

/**
 * The on-device model: shows what it is and how big, downloads only after an
 * explicit confirmation, reports progress, and removes the files again.
 */
export function LocalModelPanel() {
  const qc = useQueryClient();
  const { data: status } = useQuery({ queryKey: ["local-model"], queryFn: getLocalModelStatus });
  const [progress, setProgress] = useState<LocalModelProgress | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    // Caught: outside a real Tauri webview (e.g. component tests) listen() rejects.
    const unlisten = listen<LocalModelProgress>("local-model:progress", ({ payload }) => {
      if (payload.state === "downloading") {
        setProgress(payload);
        return;
      }
      setProgress(null);
      void qc.invalidateQueries({ queryKey: ["local-model"] });
      if (payload.state === "done") gooeyToast.success("On-device model downloaded");
      if (payload.state === "failed") {
        gooeyToast.error("Model download failed", { description: payload.error ?? undefined });
      }
    }).catch(() => () => {});
    return () => void unlisten.then((f) => f());
  }, [qc]);

  if (!status) return null;
  const downloading = progress !== null || status.downloading;
  const total = progress?.total ?? status.totalBytes;
  const done = progress?.done ?? status.partialBytes;
  const pct = total > 0 ? Math.min(100, Math.round((done / total) * 100)) : 0;

  const start = async () => {
    setConfirming(false);
    setBusy(true);
    try {
      setProgress({ state: "downloading", done: status.partialBytes, total: status.totalBytes, error: null });
      await downloadLocalModel();
    } catch (err) {
      setProgress(null);
      gooeyToast.error("Could not start the download", { description: errorText(err) });
    } finally {
      setBusy(false);
    }
  };
  const remove = async () => {
    setBusy(true);
    try {
      await removeLocalModel();
      gooeyToast.success("On-device model removed");
      await qc.invalidateQueries({ queryKey: ["local-model"] });
      await qc.invalidateQueries({ queryKey: ["llm-config"] });
    } catch (err) {
      gooeyToast.error("Could not remove the model", { description: errorText(err) });
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="flex flex-col gap-3 sm:col-span-2">
      <p className="text-[13px] text-foreground">
        Qwen2.5-1.5B-Instruct (Q4_K_M, Apache-2.0)
        <span className="text-muted-foreground"> · {gb(status.totalBytes)}</span>
      </p>
      <p className="text-[12px] text-muted-foreground">
        Runs entirely on this computer, with no account or key. It is loaded only while a report is being written and
        freed right after. A small model: expect plainer prose than a hosted one.
      </p>
      {downloading ? (
        <div className="flex flex-col gap-2">
          <progress
            value={done}
            max={total || 1}
            aria-label="Model download progress"
            className="h-1.5 w-full accent-primary"
          />
          <div className="flex items-center justify-between gap-3 text-[12px] text-muted-foreground">
            <span>
              {gb(done)} of {gb(total)} · {pct}%
            </span>
            <Button type="button" variant="outline" size="sm" onClick={() => void cancelLocalModelDownload()}>
              Cancel
            </Button>
          </div>
        </div>
      ) : status.present ? (
        <div className="flex items-center justify-between gap-3">
          <span className="text-[12px] text-muted-foreground">Downloaded and verified.</span>
          <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => void remove()}>
            Remove model
          </Button>
        </div>
      ) : confirming ? (
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-[12px] text-foreground">
            Download {gb(status.totalBytes)} from huggingface.co? It is checked against a pinned checksum.
          </span>
          <Button type="button" size="sm" disabled={busy} onClick={() => void start()}>
            Download
          </Button>
          <Button type="button" variant="ghost" size="sm" onClick={() => setConfirming(false)}>
            Not now
          </Button>
        </div>
      ) : (
        <div>
          <Button type="button" variant="outline" size="sm" onClick={() => setConfirming(true)}>
            {status.partialBytes > 0 ? `Resume download (${gb(status.partialBytes)} done)` : `Download model (${gb(status.totalBytes)})`}
          </Button>
        </div>
      )}
    </div>
  );
}
