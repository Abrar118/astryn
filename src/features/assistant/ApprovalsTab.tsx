import { useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { ChevronDown, ChevronRight, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { ASSISTANT_KEYS, useApprovals } from "@/lib/assistantQueries";
import {
  approveAssistantAction,
  errorText,
  rejectAssistantAction,
  type AssistantApproval,
} from "@/lib/commands";
import { approvalKindLabel } from "@/lib/approvalLabels";
import { pageChange } from "@/lib/lineDiff";

const MAX_DECIDED_SHOWN = 20;
const LONG_TEXT_CHARS = 240;
const LONG_TEXT_LINES = 5;

type CardState = {
  busy: boolean;
  error?: string | null;
  result?: string | null;
  status?: string;
};

function formatDhakaDateTime(iso: string | null): string {
  if (!iso) return "";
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

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function isLongString(value: string): boolean {
  return value.length > LONG_TEXT_CHARS || value.split("\n").length > LONG_TEXT_LINES;
}

function LongTextValue({ text }: { text: string }) {
  const [expanded, setExpanded] = useState(false);
  return (
    <div className="flex flex-col gap-1">
      <div
        className={`whitespace-pre-wrap break-words rounded-lg bg-foreground/[0.04] px-2.5 py-1.5 font-mono text-[12px] text-foreground ${
          expanded ? "" : "max-h-32 overflow-y-auto drawer-scrollbar"
        }`}
      >
        {text}
      </div>
      <button
        type="button"
        onClick={() => setExpanded((prev) => !prev)}
        className="dash-control w-fit rounded text-[11px] font-medium text-muted-foreground underline-offset-2 hover:text-foreground hover:underline"
      >
        {expanded ? "Collapse" : "Show all"}
      </button>
    </div>
  );
}

/** Direction overrides can make text read differently from what will be sent. */
function showHidden(text: string): string {
  return text.replace(/[\u061C\u200B-\u200F\u202A-\u202E\u2060\u2066-\u2069\uFEFF]/g, "\uFFFD");
}

function PayloadValue({ value }: { value: unknown }) {
  if (value === null) {
    return <span className="text-[12px] italic text-muted-foreground">cleared</span>;
  }
  if (typeof value === "string") {
    const text = showHidden(value);
    if (isLongString(text)) {
      return <LongTextValue text={text} />;
    }
    return <span className="whitespace-pre-wrap break-words text-[12px] text-foreground">{text}</span>;
  }
  if (typeof value === "number" || typeof value === "boolean") {
    return <span className="font-mono text-[12px] text-foreground">{String(value)}</span>;
  }
  if (Array.isArray(value)) {
    if (value.length === 0) {
      return <span className="font-mono text-[12px] text-muted-foreground">[]</span>;
    }
    return (
      <div className="mt-1 flex flex-col gap-1.5 pl-3">
        {value.map((item, idx) => (
          <div key={idx} className="grid grid-cols-[minmax(36px,auto)_minmax(0,1fr)] items-baseline gap-2">
            <span className="font-mono text-[11px] text-muted-foreground">[{idx}]</span>
            <PayloadValue value={item} />
          </div>
        ))}
      </div>
    );
  }
  if (isPlainObject(value)) {
    const entries = Object.entries(value);
    if (entries.length === 0) {
      return <span className="font-mono text-[12px] text-muted-foreground">{"{}"}</span>;
    }
    return (
      <div className="mt-1 pl-3">
        <PayloadObject entries={entries} />
      </div>
    );
  }
  return <span className="break-words text-[12px] text-foreground">{String(value)}</span>;
}

function PayloadObject({ entries }: { entries: [string, unknown][] }) {
  return (
    <dl className="grid gap-2">
      {entries.map(([key, val]) => (
        <div key={key} className="grid min-w-0 grid-cols-[minmax(68px,38%)_minmax(0,1fr)] items-baseline gap-3">
          <dt className="break-words font-mono text-[12px] text-muted-foreground">{key}</dt>
          <dd className="min-w-0">
            <PayloadValue value={val} />
          </dd>
        </div>
      ))}
    </dl>
  );
}

function PageChangeView({
  change,
}: {
  change: NonNullable<ReturnType<typeof pageChange>>;
}) {
  return (
    <div className="flex flex-col gap-1.5">
      <p className="break-all font-mono text-[12px] text-foreground">
        {showHidden(change.path)}
      </p>
      {change.lines.length === 0 ? (
        <p className="text-[12px] italic text-muted-foreground">
          {change.isNew ? "Empty page" : "No changes"}
        </p>
      ) : (
        <div
          tabIndex={0}
          className="drawer-scrollbar max-h-64 overflow-y-auto rounded-lg bg-foreground/[0.04] py-1 font-mono text-[12px] leading-relaxed focus-visible:outline-2 focus-visible:outline-ring"
        >
          {change.lines.map((line, idx) => {
            if (line.op === "gap") {
              return (
                <div key={idx} className="px-2.5 text-muted-foreground">
                  {`… ${line.count} unchanged lines`}
                </div>
              );
            }
            const text = showHidden(line.text);
            if (line.op === "add") {
              return (
                <div
                  key={idx}
                  className="whitespace-pre-wrap break-words bg-success/15 px-2.5 text-foreground"
                >
                  <span className="font-semibold text-success">+ </span>
                  {text}
                </div>
              );
            }
            if (line.op === "remove") {
              return (
                <div
                  key={idx}
                  className="whitespace-pre-wrap break-words bg-destructive/15 px-2.5 text-foreground"
                >
                  <span className="font-semibold text-destructive">- </span>
                  {text}
                </div>
              );
            }
            return (
              <div key={idx} className="whitespace-pre-wrap break-words px-2.5 text-foreground">
                {`  ${text}`}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

function PayloadDetails({ kind, raw }: { kind: string; raw: string }) {
  if (kind === "save_knowledge_page" || kind === "save_skill") {
    const change = pageChange(raw);
    if (change) {
      return <PageChangeView change={change} />;
    }
  }

  let parsed: unknown;
  let validJson = true;
  try {
    parsed = JSON.parse(raw);
  } catch {
    validJson = false;
  }

  if (!validJson) {
    return isLongString(raw) ? (
      <LongTextValue text={raw} />
    ) : (
      <pre className="whitespace-pre-wrap break-words rounded-lg bg-foreground/[0.04] px-2.5 py-1.5 font-mono text-[12px] text-foreground">
        {raw}
      </pre>
    );
  }

  if (isPlainObject(parsed)) {
    const entries = Object.entries(parsed);
    if (entries.length === 0) {
      return <p className="text-[12px] text-muted-foreground">No fields</p>;
    }
    return <PayloadObject entries={entries} />;
  }

  return <PayloadValue value={parsed} />;
}

function ApprovalCard({
  approval,
  state,
  onApprove,
  onReject,
  onNotNow,
}: {
  approval: AssistantApproval;
  state: CardState | undefined;
  onApprove: (approval: AssistantApproval) => void;
  onReject: (approval: AssistantApproval) => void;
  onNotNow: (id: number) => void;
}) {
  const status = state?.status ?? approval.status;
  const result = state?.result ?? approval.result;
  const error = state?.error ?? null;
  const busy = Boolean(state?.busy);
  const pending = status === "pending";
  const createdLabel = formatDhakaDateTime(approval.createdAt);
  const decidedLabel = formatDhakaDateTime(approval.decidedAt);
  const dotClass =
    status === "pending"
      ? "bg-warning"
      : status === "failed"
        ? "bg-destructive"
        : status === "done" || status === "approved"
          ? "bg-success"
          : "bg-muted-foreground";

  return (
    <article
      aria-label={approval.summary}
      className="flex flex-col gap-3 rounded-xl bg-card p-4 shadow-[0_1px_2px_var(--overlay-shadow)] dark:bg-muted dark:shadow-none"
    >
      <div className="flex flex-col gap-1.5">
        <div className="flex items-center gap-2 text-[11.5px] text-muted-foreground">
          <span aria-hidden className={`size-[7px] shrink-0 rounded-full ${dotClass}`} />
          <span className={status === "failed" ? "font-medium text-destructive" : "text-muted-foreground"}>
            {status}
          </span>
          <span className="text-muted-foreground">· {approvalKindLabel(approval.kind)}</span>
          {createdLabel && (
            <span className="tabular-nums text-muted-foreground">
              {createdLabel}
              {decidedLabel ? ` · decided ${decidedLabel}` : ""}
            </span>
          )}
        </div>
        <h3 className="break-words text-[15px] font-semibold leading-snug tracking-tight text-foreground">
          {approval.summary}
        </h3>
      </div>

      <PayloadDetails kind={approval.kind} raw={approval.payload} />

      {result && (
        <p
          className={`whitespace-pre-wrap break-words rounded-lg bg-foreground/[0.05] px-2.5 py-1.5 text-[12px] ${
            status === "failed" ? "text-destructive" : "text-foreground"
          }`}
        >
          {result}
        </p>
      )}

      {error && (
        <p
          role="alert"
          className="whitespace-pre-wrap break-words rounded-lg bg-destructive/10 px-2.5 py-1.5 text-[12px] text-destructive"
        >
          {error}
        </p>
      )}

      {pending && (
        <div className="flex items-center gap-2 pt-1">
          <Button
            type="button"
            size="sm"
            disabled={busy}
            onClick={() => onApprove(approval)}
          >
            Approve
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={busy}
            onClick={() => onReject(approval)}
            className="bg-foreground/[0.08] text-foreground hover:bg-foreground/[0.14]"
          >
            <X className="size-3.5 text-destructive" aria-hidden />
            Reject
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={busy}
            onClick={() => onNotNow(approval.id)}
            className="ml-auto text-muted-foreground hover:bg-foreground/[0.06] hover:text-foreground"
          >
            Not now
          </Button>
        </div>
      )}
    </article>
  );
}

export function ApprovalsTab() {
  const qc = useQueryClient();
  const { data: approvals = [], isLoading, isError } = useApprovals();
  const [cards, setCards] = useState<Record<number, CardState>>({});
  const [showDecided, setShowDecided] = useState(false);
  const [deferredIds, setDeferredIds] = useState<number[]>([]);
  const inFlightRef = useRef<Set<number>>(new Set());

  const handleNotNow = (id: number) => {
    setDeferredIds((prev) => [...prev.filter((item) => item !== id), id]);
  };

  const setCardState = (id: number, next: CardState | ((prev: CardState | undefined) => CardState)) => {
    setCards((prev) => ({
      ...prev,
      [id]: typeof next === "function" ? next(prev[id]) : next,
    }));
  };

  const handleApprove = async (approval: AssistantApproval) => {
    if (inFlightRef.current.has(approval.id)) return;
    inFlightRef.current.add(approval.id);
    setCardState(approval.id, (prev) => ({ ...prev, busy: true, error: null }));
    try {
      const updated = await approveAssistantAction(approval.id, approval.digest);
      setCardState(approval.id, {
        busy: false,
        status: updated.status,
        result: updated.result,
        error: null,
      });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.approvals });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.memories });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.knowledge });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.sessions });
    } catch (err) {
      inFlightRef.current.delete(approval.id);
      setCardState(approval.id, {
        busy: false,
        error: errorText(err),
      });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.approvals });
    }
  };

  const handleReject = async (approval: AssistantApproval) => {
    if (inFlightRef.current.has(approval.id)) return;
    inFlightRef.current.add(approval.id);
    setCardState(approval.id, (prev) => ({ ...prev, busy: true, error: null }));
    try {
      const updated = await rejectAssistantAction(approval.id);
      setCardState(approval.id, {
        busy: false,
        status: updated.status,
        result: updated.result,
        error: null,
      });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.approvals });
    } catch (err) {
      inFlightRef.current.delete(approval.id);
      setCardState(approval.id, {
        busy: false,
        error: errorText(err),
      });
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.approvals });
    }
  };

  // Oldest first: a new one lands at the end and never moves a button under the pointer.
  // "Not now" moves a card to the end while this panel stays open.
  const basePending = approvals.filter((a) => a.status === "pending").sort((a, b) => a.id - b.id);
  const deferredSet = new Set(deferredIds);
  const deferredRank = new Map(deferredIds.map((id, idx) => [id, idx]));
  const pending = [
    ...basePending.filter((a) => !deferredSet.has(a.id)),
    ...basePending
      .filter((a) => deferredSet.has(a.id))
      .sort((a, b) => (deferredRank.get(a.id) ?? 0) - (deferredRank.get(b.id) ?? 0)),
  ];
  const decided = approvals.filter((a) => a.status !== "pending").slice(0, MAX_DECIDED_SHOWN);

  return (
    <div className="drawer-scrollbar flex min-h-0 flex-1 flex-col gap-2.5 overflow-y-auto px-3 pt-1 pb-3">
      {isLoading && approvals.length === 0 && (
        <p className="px-1 text-[13px] text-muted-foreground">Loading approvals…</p>
      )}
      {isError && approvals.length === 0 && (
        <p role="alert" className="px-1 text-[13px] text-destructive">
          Couldn&apos;t load approvals.
        </p>
      )}

      {!isLoading && !isError && pending.length === 0 && (
        <p className="px-1.5 py-2 text-[13px] text-muted-foreground">Nothing waiting for approval.</p>
      )}

      {pending.length > 0 && (
        <div className="flex flex-col gap-2">
          {pending.map((approval) => (
            <ApprovalCard
              key={approval.id}
              approval={approval}
              state={cards[approval.id]}
              onApprove={(item) => void handleApprove(item)}
              onReject={(item) => void handleReject(item)}
              onNotNow={handleNotNow}
            />
          ))}
        </div>
      )}

      {decided.length > 0 && (
        <section className="flex flex-col gap-2 pt-1">
          <button
            type="button"
            aria-expanded={showDecided}
            onClick={() => setShowDecided((prev) => !prev)}
            className="dash-control flex w-fit items-center gap-1.5 rounded-lg px-2 py-1 text-[12px] font-medium text-muted-foreground hover:bg-foreground/[0.06] hover:text-foreground"
          >
            {showDecided ? (
              <ChevronDown className="size-3.5" aria-hidden />
            ) : (
              <ChevronRight className="size-3.5" aria-hidden />
            )}
            Decided ({decided.length})
          </button>

          {showDecided && (
            <div className="flex flex-col gap-2">
              {decided.map((approval) => (
                <ApprovalCard
                  key={approval.id}
                  approval={approval}
                  state={cards[approval.id]}
                  onApprove={(item) => void handleApprove(item)}
                  onReject={(item) => void handleReject(item)}
                  onNotNow={handleNotNow}
                />
              ))}
            </div>
          )}
        </section>
      )}
    </div>
  );
}
