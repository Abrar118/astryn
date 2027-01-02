// What the assistant did on the way to an answer: shared by the desktop and web chats.
// Thinking, arguments and results are other people's data, so they are only ever plain text.
import { useState } from "react";

export type ChatEvent =
  | { type: "text"; delta: string }
  | { type: "thinking"; delta: string }
  | { type: "tool"; id: string; name: string; args: string }
  | { type: "toolResult"; id: string; ok: boolean; result: string }
  | { type: "context"; used: number; max: number | null };

export type ToolStep = {
  kind: "tool";
  /** Only while the answer is being written. */
  id?: string;
  name: string;
  args: string;
  /** null while the tool is running. */
  ok: boolean | null;
  result: string;
  /** The approval this call is waiting on, kept with a saved answer. */
  approval?: number;
};

export type ActivityStep = { kind: "thinking"; text: string } | ToolStep;

export type ContextUse = { used: number; max: number | null };

export type LiveActivity = { steps: ActivityStep[]; context: ContextUse | null };

export const NO_ACTIVITY: LiveActivity = { steps: [], context: null };

export function addChatEvents(live: LiveActivity, events: ChatEvent[]): LiveActivity {
  const steps = [...live.steps];
  let context = live.context;
  for (const event of events) {
    if (event.type === "thinking") {
      const last = steps[steps.length - 1];
      if (last?.kind === "thinking") {
        steps[steps.length - 1] = { kind: "thinking", text: last.text + event.delta };
      } else {
        steps.push({ kind: "thinking", text: event.delta });
      }
    } else if (event.type === "tool") {
      const { id, name, args } = event;
      steps.push({ kind: "tool", id, name, args, ok: null, result: "" });
    } else if (event.type === "toolResult") {
      const at = steps.findIndex((s) => s.kind === "tool" && s.id === event.id && s.ok === null);
      const step = steps[at];
      if (step?.kind === "tool") {
        steps[at] = { ...step, ok: event.ok, result: event.result };
      }
    } else if (event.type === "context") {
      context = { used: event.used, max: event.max };
    }
  }
  return { steps, context };
}

/** The context use saved with the newest answer, if the model server gave it. */
export function latestContext(
  messages: { role: string; contextUsed?: number | null; contextMax?: number | null }[],
): ContextUse | null {
  for (let i = messages.length - 1; i >= 0; i -= 1) {
    const { role, contextUsed, contextMax } = messages[i];
    if (role === "assistant") {
      return contextUsed == null ? null : { used: contextUsed, max: contextMax ?? null };
    }
  }
  return null;
}

/** Which approval cards go under which answer. An approval asked for again
 * gets its card only under the newest answer. */
export function approvalsByMessage(
  messages: { id: number; activity?: ActivityStep[] | null }[],
): Map<number, number[]> {
  const seen = new Set<number>();
  const out = new Map<number, number[]>();
  for (let i = messages.length - 1; i >= 0; i -= 1) {
    const ids: number[] = [];
    for (const step of messages[i].activity ?? []) {
      if (step.kind === "tool" && step.approval != null && !seen.has(step.approval)) {
        seen.add(step.approval);
        ids.push(step.approval);
      }
    }
    if (ids.length > 0) out.set(messages[i].id, ids);
  }
  return out;
}

function shortCount(n: number): string {
  if (n < 1_000) return String(n);
  if (n >= 100_000) return `${Math.round(n / 1_000)}k`;
  return `${(n / 1_000).toFixed(1).replace(/\.0$/, "")}k`;
}

export function contextLine(context: ContextUse | null): string | null {
  if (!context) return null;
  const { used, max } = context;
  if (!max) return `Context ${shortCount(used)} tokens`;
  return `Context ${shortCount(used)} of ${shortCount(max)} · ${Math.round((used / max) * 100)}%`;
}

/** True for an answer written without reading anything. `contextUsed` marks
 * answers saved since lookups were recorded; older ones can't be judged. */
export function noLookup(message: {
  role: string;
  contextUsed?: number | null;
  activity?: ActivityStep[] | null;
}): boolean {
  if (message.role !== "assistant" || message.contextUsed == null) return false;
  return !(message.activity ?? []).some((step) => step.kind === "tool");
}

/** How full the context is, drawn as a ring. Nothing if the size is unknown. */
export function ContextRing({ context }: { context: ContextUse | null }) {
  if (!context?.max) return null;
  const share = Math.min(context.used / context.max, 1);
  const ring = { cx: 8, cy: 8, r: 6, fill: "none", strokeWidth: 2.5 };
  return (
    <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true" style={{ flex: "none", transform: "rotate(-90deg)" }}>
      <circle {...ring} stroke="currentColor" strokeOpacity="0.25" />
      <circle
        {...ring}
        stroke={share >= 0.9 ? "var(--destructive)" : "var(--primary, var(--accent))"}
        strokeLinecap="round"
        pathLength={100}
        strokeDasharray={`${share * 100} 100`}
      />
    </svg>
  );
}

/** "search_mail" reads as "Search mail". */
function toolName(name: string): string {
  const words = name.replace(/[_-]+/g, " ").trim() || "tool";
  return words.charAt(0).toUpperCase() + words.slice(1);
}

function summary(steps: ActivityStep[]): string {
  const tools = steps.filter((s) => s.kind === "tool").length;
  const parts: string[] = [];
  if (tools < steps.length) parts.push("Thought");
  if (tools > 0) parts.push(`${tools} ${tools === 1 ? "tool" : "tools"}`);
  return parts.join(" · ");
}

function ToolRow({ step }: { step: ToolStep }) {
  const [open, setOpen] = useState(false);
  const state = step.ok === null ? "Running" : step.ok ? "Done" : "Failed";
  return (
    <>
      <button
        type="button"
        className="activity-toggle"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        <span className="activity-chevron" aria-hidden="true">
          ›
        </span>
        <span className="activity-name">{toolName(step.name)}</span>{" "}
        <span className={`activity-state ${state.toLowerCase()}`}>{state}</span>
      </button>
      {open ? (
        <div className="activity-detail">
          <span>Arguments</span>
          <pre tabIndex={0}>{step.args}</pre>
          {step.ok !== null ? (
            <>
              <span>Result</span>
              <pre tabIndex={0}>{step.result}</pre>
            </>
          ) : null}
        </div>
      ) : null}
    </>
  );
}

/** Open while the answer is being written, one summary line afterwards. */
export function ActivitySteps({ steps, live }: { steps: ActivityStep[]; live: boolean }) {
  const [chosen, setChosen] = useState<boolean | null>(null);
  const open = chosen ?? live;
  if (steps.length === 0) return null;
  // Not announced: a screen reader would otherwise read out every new word of the thinking.
  return (
    <div className="activity" aria-live="off">
      <button
        type="button"
        className="activity-toggle"
        aria-expanded={open}
        onClick={() => setChosen(!open)}
      >
        <span className="activity-chevron" aria-hidden="true">
          ›
        </span>
        <span>{summary(steps)}</span>
      </button>
      {open ? (
        <ol className="activity-list">
          {steps.map((step, index) => (
            <li key={index}>
              {step.kind === "thinking" ? (
                <p className="activity-thinking">{step.text}</p>
              ) : (
                <ToolRow step={step} />
              )}
            </li>
          ))}
        </ol>
      ) : null}
    </div>
  );
}
