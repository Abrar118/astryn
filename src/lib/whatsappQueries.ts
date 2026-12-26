import { useEffect } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { listWhatsappAccounts } from "./commands";
import { useModules } from "./modules";

export const WHATSAPP_KEY = ["whatsapp-accounts"] as const;

/** Accounts with their unread counts; re-read when a WhatsApp window's title changes. */
export function useWhatsappAccounts() {
  const on = useModules().isActive("whatsapp");
  const qc = useQueryClient();
  useEffect(() => {
    if (!on) return;
    // Caught: outside a real Tauri webview (tests, plain `vite`) listen() rejects.
    const stop = listen("whatsapp-unread", () => void qc.invalidateQueries({ queryKey: WHATSAPP_KEY })).catch(
      () => undefined,
    );
    return () => void stop.then((unlisten) => unlisten?.());
  }, [on, qc]);
  return useQuery({ queryKey: WHATSAPP_KEY, queryFn: listWhatsappAccounts, enabled: on });
}
