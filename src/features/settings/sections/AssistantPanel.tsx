import { useEffect, useRef, useState, type FormEvent } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import { IndicatorLamp, type Lamp } from "@/components/IndicatorLamp";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  ASSISTANT_KEYS,
  useAssistantSettings,
  useAssistantStatus,
  useKnowledgeStatus,
  useLabelStats,
  useMemories,
  useModelServerStatus,
} from "@/lib/assistantQueries";
import {
  assistantClearHistory,
  chooseKnowledgeFolder,
  clearKnowledgeFolder,
  deleteAssistantMemory,
  errorText,
  setAssistantSettings,
  startModelServer,
  type AssistantStatus,
} from "@/lib/commands";
import { desktopReadout } from "@/lib/desktopModel";
import { useModules } from "@/lib/modules";
import { MailSortPanel } from "./MailSortPanel";
import { ConnectionReadout, SettingsPanel, SettingsZone, Switch } from "../SettingsPanel";

const MAX_BRIEF_TIMES = 4;
const MIN_IDLE_MINUTES = 1;
const MAX_IDLE_MINUTES = 120;
const CLEAR_CONFIRM_MS = 4000;
const TIME_RE = /^([01]\d|2[0-3]):[0-5]\d$/;

function assistantReadout(
  status: AssistantStatus,
  serverSetUp: boolean,
): { lamp: Lamp; text: string; detail?: string } {
  if (status.remote) return desktopReadout(status);
  if (!status.configured) {
    return {
      lamp: "off",
      text: "Set up the model on this computer to use the assistant",
    };
  }
  if (!status.enabled) {
    return {
      lamp: "off",
      text: "The assistant is off",
    };
  }
  if (status.router === "down") {
    return {
      lamp: "warning",
      text: "The model server isn't running",
      detail: serverSetUp ? undefined : "Choose llama-server in Model server above",
    };
  }
  if (status.router === "unauthorized") {
    return {
      lamp: "danger",
      text: "The model server rejected the key",
    };
  }
  if (status.router === "ready") {
    if (status.otherModel) {
      return {
        lamp: "warning",
        text: "Another model is loaded",
        detail: status.otherModel,
      };
    }
    if (status.ourModelLoaded) {
      return {
        lamp: "success",
        text: "Ready",
        detail: status.ourModel ?? undefined,
      };
    }
    return {
      lamp: "neutral",
      text: "Ready, model not loaded",
      detail: status.ourModel ?? undefined,
    };
  }
  return {
    lamp: "danger",
    text: "Couldn't reach the model server",
  };
}

export function AssistantPanel() {
  const qc = useQueryClient();
  const llmOn = useModules().isActive("llm");
  const { data: status } = useAssistantStatus();
  const { data: serverStatus } = useModelServerStatus();
  const { data: settings } = useAssistantSettings();
  const { data: labelStats } = useLabelStats();
  const { data: knowledge } = useKnowledgeStatus();
  const { data: memories = [] } = useMemories();

  const [draftTimes, setDraftTimes] = useState<string[] | null>(null);
  const [draftIdle, setDraftIdle] = useState<string | null>(null);
  const [draftCheckMinutes, setDraftCheckMinutes] = useState<number | null>(null);
  const [formError, setFormError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirmClear, setConfirmClear] = useState(false);
  const clearTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    return () => {
      if (clearTimerRef.current !== null) {
        clearTimeout(clearTimerRef.current);
      }
    };
  }, []);

  if (!llmOn || !status || !settings) return null;

  const briefTimes = draftTimes ?? settings.briefTimes;
  const idleText = draftIdle ?? String(settings.idleMinutes);
  const checkMinutes = draftCheckMinutes ?? settings.checkMinutes;
  const serverSetUp = Boolean(serverStatus?.programSet && serverStatus?.modelsSet);
  const readout = assistantReadout(status, serverSetUp);

  const handleStartServer = async () => {
    if (busy) return;
    setBusy(true);
    try {
      const next = await startModelServer();
      qc.setQueryData(ASSISTANT_KEYS.modelServer, next);
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.status });
    } catch (err) {
      gooeyToast.error("Couldn't start the model server", { description: errorText(err) });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.modelServer });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.status });
    } finally {
      setBusy(false);
    }
  };

  const toggleEnabled = async (on: boolean) => {
    if (busy) return;
    setBusy(true);
    try {
      const saved = await setAssistantSettings({
        enabled: on,
        briefTimes: settings.briefTimes,
        idleMinutes: settings.idleMinutes,
        calendarWrite: settings.calendarWrite,
        gmailWrite: settings.gmailWrite,
        chatWrite: settings.chatWrite,
        checkMinutes: settings.checkMinutes,
      });
      qc.setQueryData(ASSISTANT_KEYS.settings, saved);
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.status });
      void qc.invalidateQueries({ queryKey: ["assistant", "phone"] });
    } catch (err) {
      gooeyToast.error("Couldn't update the assistant", { description: errorText(err) });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.settings });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.status });
      void qc.invalidateQueries({ queryKey: ["assistant", "phone"] });
    } finally {
      setBusy(false);
    }
  };

  const toggleCalendarWrite = async (on: boolean) => {
    if (busy) return;
    setBusy(true);
    try {
      const saved = await setAssistantSettings({
        enabled: settings.enabled,
        briefTimes: settings.briefTimes,
        idleMinutes: settings.idleMinutes,
        calendarWrite: on,
        gmailWrite: settings.gmailWrite,
        chatWrite: settings.chatWrite,
        checkMinutes: settings.checkMinutes,
      });
      qc.setQueryData(ASSISTANT_KEYS.settings, saved);
      void qc.invalidateQueries({ queryKey: ["google-status"] });
    } catch (err) {
      gooeyToast.error("Couldn't update the assistant", { description: errorText(err) });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.settings });
      void qc.invalidateQueries({ queryKey: ["google-status"] });
    } finally {
      setBusy(false);
    }
  };

  const toggleGmailWrite = async (on: boolean) => {
    if (busy) return;
    setBusy(true);
    try {
      const saved = await setAssistantSettings({
        enabled: settings.enabled,
        briefTimes: settings.briefTimes,
        idleMinutes: settings.idleMinutes,
        calendarWrite: settings.calendarWrite,
        gmailWrite: on,
        chatWrite: settings.chatWrite,
        checkMinutes: settings.checkMinutes,
      });
      qc.setQueryData(ASSISTANT_KEYS.settings, saved);
      void qc.invalidateQueries({ queryKey: ["google-status"] });
    } catch (err) {
      gooeyToast.error("Couldn't update the assistant", { description: errorText(err) });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.settings });
      void qc.invalidateQueries({ queryKey: ["google-status"] });
    } finally {
      setBusy(false);
    }
  };

  const toggleChatWrite = async (on: boolean) => {
    if (busy) return;
    setBusy(true);
    try {
      const saved = await setAssistantSettings({
        enabled: settings.enabled,
        briefTimes: settings.briefTimes,
        idleMinutes: settings.idleMinutes,
        calendarWrite: settings.calendarWrite,
        gmailWrite: settings.gmailWrite,
        chatWrite: on,
        checkMinutes: settings.checkMinutes,
      });
      qc.setQueryData(ASSISTANT_KEYS.settings, saved);
      void qc.invalidateQueries({ queryKey: ["google-status"] });
    } catch (err) {
      gooeyToast.error("Couldn't update the assistant", { description: errorText(err) });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.settings });
      void qc.invalidateQueries({ queryKey: ["google-status"] });
    } finally {
      setBusy(false);
    }
  };

  const addBriefTime = () => {
    if (busy || briefTimes.length >= MAX_BRIEF_TIMES) return;
    setDraftTimes([...briefTimes, "09:00"]);
    setFormError(null);
  };

  const updateBriefTime = (index: number, value: string) => {
    setDraftTimes(briefTimes.map((t, i) => (i === index ? value : t)));
    setFormError(null);
  };

  const removeBriefTime = (index: number) => {
    setDraftTimes(briefTimes.filter((_, i) => i !== index));
    setFormError(null);
  };

  const handleSave = async (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;

    const trimmed = briefTimes.map((t) => t.trim());
    if (trimmed.some((t) => t === "")) {
      setFormError("Enter a time for each daily brief, or remove empty values.");
      return;
    }
    if (trimmed.some((t) => !TIME_RE.test(t))) {
      setFormError("Brief times must use HH:MM (24-hour).");
      return;
    }
    if (new Set(trimmed).size !== trimmed.length) {
      setFormError("Duplicate brief times aren't allowed.");
      return;
    }
    if (trimmed.length > MAX_BRIEF_TIMES) {
      setFormError("You can add up to 4 brief times.");
      return;
    }

    const idleRaw = idleText.trim();
    if (!/^\d+$/.test(idleRaw)) {
      setFormError("Unload after must be a whole number from 1 to 120 minutes.");
      return;
    }
    const idleMinutes = Number(idleRaw);
    if (idleMinutes < MIN_IDLE_MINUTES || idleMinutes > MAX_IDLE_MINUTES) {
      setFormError("Unload after must be between 1 and 120 minutes.");
      return;
    }

    setFormError(null);
    setBusy(true);
    try {
      const saved = await setAssistantSettings({
        enabled: settings.enabled,
        briefTimes: trimmed,
        idleMinutes,
        calendarWrite: settings.calendarWrite,
        gmailWrite: settings.gmailWrite,
        chatWrite: settings.chatWrite,
        checkMinutes,
      });
      qc.setQueryData(ASSISTANT_KEYS.settings, saved);
      setDraftTimes(null);
      setDraftIdle(null);
      setDraftCheckMinutes(null);
      gooeyToast.success("Assistant settings saved");
    } catch (err) {
      gooeyToast.error("Couldn't save assistant settings", { description: errorText(err) });
    } finally {
      setBusy(false);
    }
  };

  const handleChooseKnowledgeFolder = async () => {
    if (busy) return;
    setBusy(true);
    try {
      const picked = await chooseKnowledgeFolder();
      if (!picked) return; // picker cancelled
      qc.setQueryData(ASSISTANT_KEYS.knowledge, picked);
    } catch (err) {
      gooeyToast.error("Couldn't choose the knowledge folder", { description: errorText(err) });
    } finally {
      setBusy(false);
    }
  };

  const handleClearKnowledgeFolder = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await clearKnowledgeFolder();
      qc.setQueryData(ASSISTANT_KEYS.knowledge, {
        dataDir: null,
        available: false,
        pages: 0,
        skills: [],
      });
      gooeyToast.success("Folder removed from Astryn. Your files are still there.");
    } catch (err) {
      gooeyToast.error("Couldn't stop using the knowledge folder", { description: errorText(err) });
    } finally {
      setBusy(false);
    }
  };

  const removeMemory = async (id: number) => {
    if (busy) return;
    setBusy(true);
    try {
      await deleteAssistantMemory(id);
      await qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.memories });
    } catch (err) {
      gooeyToast.error("Couldn't delete memory", { description: errorText(err) });
    } finally {
      setBusy(false);
    }
  };

  const handleClearChat = async () => {
    if (busy) return;
    if (!confirmClear) {
      setConfirmClear(true);
      if (clearTimerRef.current !== null) clearTimeout(clearTimerRef.current);
      clearTimerRef.current = setTimeout(() => {
        setConfirmClear(false);
        clearTimerRef.current = null;
      }, CLEAR_CONFIRM_MS);
      return;
    }
    if (clearTimerRef.current !== null) {
      clearTimeout(clearTimerRef.current);
      clearTimerRef.current = null;
    }
    setConfirmClear(false);
    setBusy(true);
    try {
      await assistantClearHistory();
      await Promise.all([
        qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.history }),
        qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.channels }),
      ]);
      gooeyToast.success("Chats cleared");
    } catch (err) {
      gooeyToast.error("Couldn't clear chats", { description: errorText(err) });
    } finally {
      setBusy(false);
    }
  };

  const labelled = labelStats?.labelled ?? 0;

  return (
    <SettingsPanel label="Assistant">
      <ConnectionReadout
        {...readout}
        actions={
          status.enabled && status.router === "down" && serverSetUp ? (
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={busy || serverStatus?.state === "starting"}
              onClick={() => void handleStartServer()}
            >
              {serverStatus?.state === "starting" ? "Starting…" : "Start"}
            </Button>
          ) : undefined
        }
      />
      <SettingsZone
        title="Turn on the assistant"
        hint="Uses the model on this computer. It loads at your brief times and when you message it, and unloads when idle. Nothing is sent to another computer."
        aside={
          <Switch
            label="Turn on the assistant"
            checked={status.enabled}
            // Turning it off always works, also when the model isn't configured.
            disabled={busy || (!status.configured && !status.enabled)}
            onChange={(on) => void toggleEnabled(on)}
          />
        }
      />
      <SettingsZone
        title="Let the assistant change Gmail"
        hint="Send and reply, asking you each time. Gmail accounts must be signed in again once."
        aside={
          <Switch
            label="Let the assistant change Gmail"
            checked={settings.gmailWrite}
            disabled={busy}
            onChange={(on) => void toggleGmailWrite(on)}
          />
        }
      />
      {settings.gmailWrite ? <MailSortPanel /> : null}
      <SettingsZone
        title="Let the assistant send chat messages"
        hint="Google Chat only, asking you each time. That account must be signed in again once."
        aside={
          <Switch
            label="Let the assistant send chat messages"
            checked={settings.chatWrite}
            disabled={busy}
            onChange={(on) => void toggleChatWrite(on)}
          />
        }
      />
      <SettingsZone
        title="May create calendar events"
        hint="Asks you each time. Calendar accounts must be reconnected once."
        aside={
          <Switch
            label="May create calendar events"
            checked={settings.calendarWrite}
            disabled={busy}
            onChange={(on) => void toggleCalendarWrite(on)}
          />
        }
      />
      <form noValidate onSubmit={(e) => void handleSave(e)} className="dash-zone flex flex-col gap-4 px-4 py-4">
        <div className="flex flex-col gap-2">
          <div className="flex items-center justify-between gap-3">
            <h2 className="text-[13px] font-semibold tracking-tight text-foreground">Daily brief</h2>
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={busy || briefTimes.length >= MAX_BRIEF_TIMES}
              onClick={addBriefTime}
            >
              Add a time
            </Button>
          </div>
          {briefTimes.length === 0 ? (
            <p className="text-[13px] text-muted-foreground">No daily brief</p>
          ) : (
            <div className="flex flex-col gap-2">
              {briefTimes.map((time, index) => (
                <div key={index} className="flex items-center gap-2">
                  <Label htmlFor={`assistant-brief-time-${index}`} className="w-24 shrink-0">
                    Brief time {index + 1}
                  </Label>
                  <Input
                    id={`assistant-brief-time-${index}`}
                    type="time"
                    value={time}
                    disabled={busy}
                    className="w-36"
                    onChange={(e) => updateBriefTime(index, e.currentTarget.value)}
                  />
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    disabled={busy}
                    aria-label={`Remove brief time ${index + 1}`}
                    onClick={() => removeBriefTime(index)}
                  >
                    Remove
                  </Button>
                </div>
              ))}
            </div>
          )}
        </div>

        <div className="flex flex-col gap-1.5">
          <Label htmlFor="assistant-check-minutes">Check new mail and messages</Label>
          <select
            id="assistant-check-minutes"
            value={checkMinutes}
            disabled={busy}
            className="h-8 w-48 rounded-md border border-input bg-transparent px-2.5 text-[13px] text-foreground outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-50"
            onChange={(e) => {
              setDraftCheckMinutes(Number(e.currentTarget.value));
              setFormError(null);
            }}
          >
            <option value={0}>Off</option>
            <option value={15}>Every 15 minutes</option>
            <option value={30}>Every 30 minutes</option>
            <option value={60}>Every hour</option>
          </select>
          <p className="text-[12px] text-muted-foreground">
            Loads the model for a moment when something new came in.
          </p>
        </div>

        <div className="flex flex-col gap-1.5">
          <Label htmlFor="assistant-idle-minutes">Unload after</Label>
          <div className="flex items-center gap-2">
            <Input
              id="assistant-idle-minutes"
              type="number"
              min={MIN_IDLE_MINUTES}
              max={MAX_IDLE_MINUTES}
              step={1}
              value={idleText}
              disabled={busy}
              className="w-24 tabular-nums"
              onChange={(e) => {
                setDraftIdle(e.currentTarget.value);
                setFormError(null);
              }}
            />
            <span className="text-[13px] text-muted-foreground">minutes</span>
          </div>
        </div>

        {formError && (
          <p role="alert" className="text-[12px] text-destructive">
            {formError}
          </p>
        )}

        <div>
          <Button type="submit" size="sm" disabled={busy}>
            Save
          </Button>
        </div>
      </form>

      {status.enabled && (
        <>
          <SettingsZone title="How well it ranks">
            {labelled === 0 ? (
              <p className="text-[13px] text-muted-foreground">
                No items labelled yet. Mark items as urgent or not urgent on Today to see how well the assistant ranks them.
              </p>
            ) : (
              <dl className="grid grid-cols-2 gap-3 sm:grid-cols-4">
                <div className="flex flex-col gap-0.5">
                  <dt className="text-[12px] text-muted-foreground">Labelled</dt>
                  <dd className="text-[15px] font-medium tabular-nums text-foreground">{labelStats?.labelled ?? 0}</dd>
                </div>
                <div className="flex flex-col gap-0.5">
                  <dt className="text-[12px] text-muted-foreground">Urgent items missed</dt>
                  <dd className="text-[15px] font-medium tabular-nums text-foreground">{labelStats?.missedUrgent ?? 0}</dd>
                </div>
                <div className="flex flex-col gap-0.5">
                  <dt className="text-[12px] text-muted-foreground">False alarms</dt>
                  <dd className="text-[15px] font-medium tabular-nums text-foreground">{labelStats?.falseAlarms ?? 0}</dd>
                </div>
                <div className="flex flex-col gap-0.5">
                  <dt className="text-[12px] text-muted-foreground">Not scored</dt>
                  <dd className="text-[15px] font-medium tabular-nums text-foreground">{labelStats?.unscored ?? 0}</dd>
                </div>
              </dl>
            )}
          </SettingsZone>

          <SettingsZone
            title="Knowledge folder"
            hint="Pages the assistant can search and, with your OK, write. They are plain Markdown files you can open and edit."
            aside={
              knowledge && !knowledge.dataDir ? (
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={busy}
                  onClick={() => void handleChooseKnowledgeFolder()}
                >
                  Choose folder
                </Button>
              ) : undefined
            }
          >
            {!knowledge ? (
              <p className="text-[13px] text-muted-foreground">Loading…</p>
            ) : knowledge.dataDir ? (
              <div className="flex flex-col gap-2">
                <p className="break-all font-mono text-[12px] text-foreground">
                  {knowledge.dataDir}
                </p>
                {knowledge.available ? (
                  <>
                    <p className="text-[13px] tabular-nums text-muted-foreground">
                      {knowledge.pages === 1 ? "1 page" : `${knowledge.pages} pages`}
                    </p>
                    {knowledge.skills.length > 0 && (
                      <div className="flex flex-col gap-1.5 pt-1">
                        <h3 className="text-[12px] font-medium text-foreground">Skills</h3>
                        <ul className="flex flex-col gap-1">
                          {knowledge.skills.map((skill) => (
                            <li key={skill.name} className="text-[13px]">
                              <span className="font-mono text-[12px] text-foreground">
                                {skill.name}
                              </span>
                              <span className="text-muted-foreground">: {skill.description}</span>
                            </li>
                          ))}
                        </ul>
                        <p className="text-[12px] text-muted-foreground">
                          Each skill is a file in the Skills folder. Open it to edit it, or ask the assistant to change it.
                        </p>
                      </div>
                    )}
                  </>
                ) : (
                  <p className="flex items-start gap-2 text-[12px] text-warning">
                    <IndicatorLamp tone="warning" className="mt-1" />
                    This folder isn&apos;t available. Check that its drive is connected.
                  </p>
                )}
                <div className="flex flex-wrap items-center gap-2">
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={busy}
                    onClick={() => void handleChooseKnowledgeFolder()}
                  >
                    Change
                  </Button>
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    disabled={busy}
                    onClick={() => void handleClearKnowledgeFolder()}
                  >
                    Stop using
                  </Button>
                </div>
              </div>
            ) : null}
          </SettingsZone>

          <SettingsZone
            title="Memory"
            aside={
              <Button
                type="button"
                variant={confirmClear ? "destructive" : "outline"}
                size="sm"
                disabled={busy}
                onClick={() => void handleClearChat()}
              >
                {confirmClear ? "Clear all chats?" : "Clear all chats"}
              </Button>
            }
          >
            {memories.length === 0 ? (
              <p className="text-[13px] text-muted-foreground">No saved memories yet.</p>
            ) : (
              <ul className="flex flex-col gap-1">
                {memories.map((memory) => (
                  <li key={memory.id} className="-mx-2 flex items-center gap-2 rounded-lg px-2 py-1 text-[13px] transition-colors hover:bg-foreground/[0.04]">
                    <span className="min-w-0 flex-1 break-words text-foreground">{memory.text}</span>
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      disabled={busy}
                      aria-label={`Delete memory: ${memory.text}`}
                      onClick={() => void removeMemory(memory.id)}
                    >
                      Delete
                    </Button>
                  </li>
                ))}
              </ul>
            )}
          </SettingsZone>
        </>
      )}
    </SettingsPanel>
  );
}
