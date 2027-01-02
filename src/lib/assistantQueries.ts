import { useEffect } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import {
  assistantHistory,
  assistantStatus,
  getAssistantBrief,
  getAssistantSettings,
  getKnowledgeStatus,
  getLabelStats,
  listAssistantApprovals,
  listAssistantChannels,
  listAssistantMemories,
  listAssistantProjects,
  listAssistantReminders,
  listDoneAssistantReminders,
  listAssistantSessions,
  listAttention,
  modelServerStatus,
} from "./commands";
import { useModules } from "./modules";

export const ASSISTANT_KEYS = {
  all: ["assistant"] as const,
  status: ["assistant", "status"] as const,
  modelServer: ["assistant", "model-server"] as const,
  remoteModel: ["assistant", "remote-model"] as const,
  settings: ["assistant", "settings"] as const,
  attention: ["assistant", "attention"] as const,
  brief: ["assistant", "brief"] as const,
  approvals: ["assistant", "approvals"] as const,
  reminders: ["assistant", "reminders"] as const,
  /** Under `reminders`, so refreshing that refreshes this too. */
  doneReminders: ["assistant", "reminders", "done"] as const,
  memories: ["assistant", "memories"] as const,
  knowledge: ["assistant", "knowledge"] as const,
  projects: ["assistant", "projects"] as const,
  sessions: ["assistant", "sessions"] as const,
  channels: ["assistant", "channels"] as const,
  history: ["assistant", "history"] as const,
  historyOf: (channelId: number) => ["assistant", "history", channelId] as const,
  labelStats: ["assistant", "label-stats"] as const,
};

const OTHER_MODEL_PREFIX = "Another model is loaded: ";

/** Returns the loaded model name from an `Another model is loaded: <name>` error, else null. */
export function otherModelName(error: unknown): string | null {
  const text = typeof error === "string" ? error : error instanceof Error ? error.message : null;
  if (!text || !text.startsWith(OTHER_MODEL_PREFIX)) return null;
  const name = text.slice(OTHER_MODEL_PREFIX.length).trim();
  return name || null;
}

export function useAssistantStatus() {
  const on = useModules().isActive("llm");
  return useQuery({
    queryKey: ASSISTANT_KEYS.status,
    queryFn: assistantStatus,
    enabled: on,
  });
}

export function useModelServerStatus() {
  const on = useModules().isActive("llm");
  const qc = useQueryClient();
  useEffect(() => {
    if (!on) return;
    const stop = listen("model-server-changed", () => {
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.modelServer });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.status });
      void qc.invalidateQueries({ queryKey: ["llm-config"] });
      void qc.invalidateQueries({ queryKey: ["docs-gpu-status"] });
    }).catch(() => undefined);
    return () => {
      void stop.then((unlisten) => unlisten?.());
    };
  }, [on, qc]);
  return useQuery({
    queryKey: ASSISTANT_KEYS.modelServer,
    queryFn: modelServerStatus,
    enabled: on,
    refetchInterval: (query) => {
      const data = query.state.data;
      if (!data) return false;
      if (data.state === "starting") return 2_000;
      if (data.models.some((m) => m.state === "loading")) return 2_000;
      return false;
    },
  });
}

export function useAssistantSettings() {
  const on = useModules().isActive("llm");
  return useQuery({
    queryKey: ASSISTANT_KEYS.settings,
    queryFn: getAssistantSettings,
    enabled: on,
  });
}

function useAssistantDataEnabled(): boolean {
  const llmOn = useModules().isActive("llm");
  const { data: status } = useAssistantStatus();
  return llmOn && Boolean(status?.enabled);
}

/** Attention items; also refreshes when `agent-data-changed` invalidates all queries in main.tsx. */
export function useAttention() {
  const enabled = useAssistantDataEnabled();
  return useQuery({
    queryKey: ASSISTANT_KEYS.attention,
    queryFn: listAttention,
    enabled,
    // Local data only, no model call: new mail and nearing meetings show up by themselves.
    refetchInterval: 60_000,
  });
}

export function useBrief() {
  const enabled = useAssistantDataEnabled();
  return useQuery({
    queryKey: ASSISTANT_KEYS.brief,
    queryFn: getAssistantBrief,
    enabled,
  });
}

export function useApprovals() {
  const enabled = useAssistantDataEnabled();
  return useQuery({
    queryKey: ASSISTANT_KEYS.approvals,
    queryFn: listAssistantApprovals,
    enabled,
  });
}

export function useReminders() {
  const enabled = useAssistantDataEnabled();
  return useQuery({
    queryKey: ASSISTANT_KEYS.reminders,
    queryFn: listAssistantReminders,
    enabled,
  });
}

export function useDoneReminders() {
  const enabled = useAssistantDataEnabled();
  return useQuery({
    queryKey: ASSISTANT_KEYS.doneReminders,
    queryFn: listDoneAssistantReminders,
    enabled,
  });
}

export function useMemories() {
  const enabled = useAssistantDataEnabled();
  return useQuery({
    queryKey: ASSISTANT_KEYS.memories,
    queryFn: listAssistantMemories,
    enabled,
  });
}

export function useKnowledgeStatus() {
  const enabled = useAssistantDataEnabled();
  return useQuery({
    queryKey: ASSISTANT_KEYS.knowledge,
    queryFn: getKnowledgeStatus,
    enabled,
  });
}

export function useAssistantProjects() {
  const on = useModules().isActive("llm");
  return useQuery({
    queryKey: ASSISTANT_KEYS.projects,
    queryFn: listAssistantProjects,
    enabled: on,
  });
}

export function useAssistantSessions() {
  const on = useModules().isActive("llm");
  return useQuery({
    queryKey: ASSISTANT_KEYS.sessions,
    queryFn: listAssistantSessions,
    enabled: on,
  });
}

export function useAssistantChannels() {
  const enabled = useAssistantDataEnabled();
  return useQuery({
    queryKey: ASSISTANT_KEYS.channels,
    queryFn: listAssistantChannels,
    enabled,
  });
}

export function useAssistantHistory(channelId: number) {
  const enabled = useAssistantDataEnabled();
  return useQuery({
    queryKey: ASSISTANT_KEYS.historyOf(channelId),
    queryFn: () => assistantHistory(channelId),
    enabled,
  });
}

export function useLabelStats() {
  const enabled = useAssistantDataEnabled();
  return useQuery({
    queryKey: ASSISTANT_KEYS.labelStats,
    queryFn: getLabelStats,
    enabled,
  });
}

/** Subscribes to assistant backend events to keep queries fresh without polling. */
export function useAssistantEvents(): void {
  const on = useModules().isActive("llm");
  const qc = useQueryClient();
  useEffect(() => {
    if (!on) return;
    // Caught: outside a real Tauri webview (tests, plain `vite`) listen() rejects.
    const stopBrief = listen("assistant-brief-changed", () => {
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.brief });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.attention });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.status });
    }).catch(() => undefined);
    const stopApprovals = listen("assistant-approvals-changed", () => {
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.approvals });
    }).catch(() => undefined);
    const stopSessions = listen("assistant-sessions-changed", () => {
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.sessions });
    }).catch(() => undefined);
    const stopServer = listen("model-server-changed", () => {
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.modelServer });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.status });
      void qc.invalidateQueries({ queryKey: ["llm-config"] });
      void qc.invalidateQueries({ queryKey: ["docs-gpu-status"] });
    }).catch(() => undefined);
    return () => {
      void stopBrief.then((unlisten) => unlisten?.());
      void stopApprovals.then((unlisten) => unlisten?.());
      void stopSessions.then((unlisten) => unlisten?.());
      void stopServer.then((unlisten) => unlisten?.());
    };
  }, [on, qc]);
}
