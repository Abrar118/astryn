import { useEffect, useState, type FormEvent } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import { ChevronDown, ChevronRight } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ASSISTANT_KEYS, useDoneReminders, useReminders } from "@/lib/assistantQueries";
import {
  addAssistantReminder,
  completeAssistantReminder,
  deleteAssistantReminder,
  errorText,
  reopenAssistantReminder,
} from "@/lib/commands";

const MAX_REMINDER_CHARS = 300;
const TICK_MS = 30_000;

/** Convert an `<input type="datetime-local">` value to RFC 3339 with Asia/Dhaka (+06:00). */
export function toDhakaRfc3339(localValue: string): string | null {
  const trimmed = localValue.trim();
  if (/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$/.test(trimmed)) {
    return `${trimmed}:00+06:00`;
  }
  if (/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}$/.test(trimmed)) {
    return `${trimmed}+06:00`;
  }
  return null;
}

function formatDhakaDateTime(iso: string): string {
  const ms = Date.parse(iso);
  if (Number.isNaN(ms)) return iso;
  return new Intl.DateTimeFormat("en-GB", {
    timeZone: "Asia/Dhaka",
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  }).format(new Date(ms));
}

export function RemindersTab() {
  const qc = useQueryClient();
  const { data: reminders = [], isLoading, isError } = useReminders();
  const { data: done = [] } = useDoneReminders();
  const [showDone, setShowDone] = useState(false);
  const [text, setText] = useState("");
  const [dueInput, setDueInput] = useState("");
  const [formError, setFormError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [busyIds, setBusyIds] = useState<Record<number, boolean>>({});
  const [nowMs, setNowMs] = useState(() => Date.now());

  useEffect(() => {
    const timer = window.setInterval(() => setNowMs(Date.now()), TICK_MS);
    return () => window.clearInterval(timer);
  }, []);

  const sorted = [...reminders].sort((a, b) => {
    const diff = Date.parse(a.dueAt) - Date.parse(b.dueAt);
    if (!Number.isNaN(diff) && diff !== 0) return diff;
    return a.id - b.id;
  });

  const handleAdd = async (e: FormEvent) => {
    e.preventDefault();
    if (submitting) return;
    const cleanText = text.trim();
    if (!cleanText || [...cleanText].length > MAX_REMINDER_CHARS) {
      setFormError("Reminder text must be 1 to 300 characters.");
      return;
    }
    const dueAt = toDhakaRfc3339(dueInput);
    if (!dueAt) {
      setFormError("Pick a valid date and time.");
      return;
    }

    setFormError(null);
    setSubmitting(true);
    try {
      await addAssistantReminder(cleanText, dueAt);
      setText("");
      setDueInput("");
      await qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.reminders });
    } catch (err) {
      setFormError(errorText(err));
    } finally {
      setSubmitting(false);
    }
  };

  const runRowAction = async (id: number, action: () => Promise<void>, failureTitle: string) => {
    if (busyIds[id]) return;
    setBusyIds((prev) => ({ ...prev, [id]: true }));
    try {
      await action();
      await qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.reminders });
    } catch (err) {
      gooeyToast.error(failureTitle, { description: errorText(err) });
    } finally {
      setBusyIds((prev) => ({ ...prev, [id]: false }));
    }
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="drawer-scrollbar flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto px-3 pt-1 pb-3">
        {isLoading && sorted.length === 0 && (
          <p className="px-1 text-[13px] text-muted-foreground">Loading reminders…</p>
        )}
        {isError && sorted.length === 0 && (
          <p role="alert" className="px-1 text-[13px] text-destructive">
            Couldn&apos;t load reminders.
          </p>
        )}
        {!isLoading && !isError && sorted.length === 0 && (
          <p className="px-1.5 py-2 text-[13px] text-muted-foreground">No reminders set.</p>
        )}

        {sorted.length > 0 && (
          <ul aria-label="Reminders" className="flex flex-col gap-2">
            {sorted.map((r) => {
              const dueMs = Date.parse(r.dueAt);
              const overdue = !r.doneAt && !Number.isNaN(dueMs) && dueMs < nowMs;
              const busy = Boolean(busyIds[r.id]);
              return (
                <li
                  key={r.id}
                  className="flex flex-col gap-2 rounded-xl bg-card p-3.5 shadow-[0_1px_2px_var(--overlay-shadow)] dark:bg-muted dark:shadow-none"
                >
                  <div className="flex items-start justify-between gap-2">
                    <p className="min-w-0 flex-1 break-words text-[13px] font-medium text-foreground">
                      {r.text}
                    </p>
                    {overdue && (
                      <span className="inline-flex shrink-0 items-center gap-1.5 text-[11px] font-medium text-destructive">
                        <span aria-hidden className="size-1.5 rounded-full bg-destructive" />
                        Overdue
                      </span>
                    )}
                  </div>
                  <div className="flex items-center justify-between gap-2">
                    <span
                      className={`text-[12px] tabular-nums ${
                        overdue ? "text-foreground" : "text-muted-foreground"
                      }`}
                    >
                      {formatDhakaDateTime(r.dueAt)}
                    </span>
                    <div className="flex items-center gap-1.5">
                      <Button
                        type="button"
                        variant="ghost"
                        size="xs"
                        disabled={busy}
                        aria-label={`Mark done: ${r.text}`}
                        className="bg-foreground/[0.08] text-foreground hover:bg-foreground/[0.14]"
                        onClick={() =>
                          void runRowAction(
                            r.id,
                            () => completeAssistantReminder(r.id),
                            "Couldn't complete reminder",
                          )
                        }
                      >
                        Done
                      </Button>
                      <Button
                        type="button"
                        variant="ghost"
                        size="xs"
                        disabled={busy}
                        aria-label={`Delete reminder: ${r.text}`}
                        onClick={() =>
                          void runRowAction(
                            r.id,
                            () => deleteAssistantReminder(r.id),
                            "Couldn't delete reminder",
                          )
                        }
                      >
                        Delete
                      </Button>
                    </div>
                  </div>
                </li>
              );
            })}
          </ul>
        )}

        {done.length > 0 && (
          <section className="flex flex-col gap-2 pt-1">
            <button
              type="button"
              aria-expanded={showDone}
              onClick={() => setShowDone((prev) => !prev)}
              className="dash-control flex w-fit items-center gap-1.5 rounded-lg px-2 py-1 text-[12px] font-medium text-muted-foreground hover:bg-foreground/[0.06] hover:text-foreground"
            >
              {showDone ? (
                <ChevronDown className="size-3.5" aria-hidden />
              ) : (
                <ChevronRight className="size-3.5" aria-hidden />
              )}
              Done ({done.length})
            </button>
            {showDone && (
              <ul aria-label="Done reminders" className="flex flex-col gap-1">
                {done.map((r) => (
                  <li key={r.id} className="flex items-center justify-between gap-2 px-2">
                    <span className="min-w-0 break-words text-[13px] text-muted-foreground">
                      {r.text}
                    </span>
                    <Button
                      type="button"
                      variant="ghost"
                      size="xs"
                      disabled={Boolean(busyIds[r.id])}
                      aria-label={`Undo done: ${r.text}`}
                      onClick={() =>
                        void runRowAction(
                          r.id,
                          () => reopenAssistantReminder(r.id),
                          "Couldn't reopen reminder",
                        )
                      }
                    >
                      Undo
                    </Button>
                  </li>
                ))}
              </ul>
            )}
          </section>
        )}
      </div>

      <form
        noValidate
        onSubmit={(e) => void handleAdd(e)}
        className="flex shrink-0 flex-col gap-2.5 px-3.5 pt-2 pb-3.5"
      >
        <div className="flex flex-col gap-1">
          <Label htmlFor="assistant-reminder-text" className="text-[12px]">
            Reminder
          </Label>
          <Input
            id="assistant-reminder-text"
            type="text"
            value={text}
            disabled={submitting}
            placeholder="Remind me to…"
            onChange={(e) => {
              setText(e.currentTarget.value);
              if (formError) setFormError(null);
            }}
          />
        </div>
        <div className="flex flex-col gap-1">
          <Label htmlFor="assistant-reminder-due" className="text-[12px]">
            When (Asia/Dhaka)
          </Label>
          <Input
            id="assistant-reminder-due"
            type="datetime-local"
            value={dueInput}
            disabled={submitting}
            onChange={(e) => {
              setDueInput(e.currentTarget.value);
              if (formError) setFormError(null);
            }}
          />
        </div>
        {formError && (
          <p role="alert" className="text-[12px] text-destructive">
            {formError}
          </p>
        )}
        <div>
          <Button type="submit" size="sm" disabled={submitting}>
            Add reminder
          </Button>
        </div>
      </form>
    </div>
  );
}
