import { useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { ChevronDown, ChevronRight } from "lucide-react";
import { Button } from "@/components/ui/button";
import { ASSISTANT_KEYS, useApprovals } from "@/lib/assistantQueries";
import {
  approveAssistantAction,
  errorText,
  rejectAssistantAction,
  type AssistantApproval,
} from "@/lib/commands";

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
        className={`whitespace-pre-wrap break-words rounded border border-border bg-background px-2 py-1 font-mono text-[12px] text-foreground ${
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
      <div className="mt-1 flex flex-col gap-1 border-l border-border pl-3">
        {value.map((item, idx) => (
          <div key={idx} className="flex flex-col gap-0.5">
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
      <div className="mt-1 border-l border-border pl-3">
        <PayloadObject entries={entries} />
      </div>
    );
  }
  return <span className="break-words text-[12px] text-foreground">{String(value)}</span>;
}

function PayloadObject({ entries }: { entries: [string, unknown][] }) {
  return (
    <dl className="flex flex-col gap-1.5">
      {entries.map(([key, val]) => (
        <div key={key} className="flex min-w-0 flex-col gap-0.5">
          <dt className="font-mono text-[11px] text-muted-foreground">{key}</dt>
          <dd className="min-w-0">
            <PayloadValue value={val} />
          </dd>
        </div>
      ))}
    </dl>
  );
}

function PayloadDetails({ raw }: { raw: string }) {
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
      <pre className="whitespace-pre-wrap break-words rounded border border-border bg-background px-2 py-1 font-mono text-[12px] text-foreground">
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
}: {
  approval: AssistantApproval;
  state: CardState | undefined;
  onApprove: (approval: AssistantApproval) => void;
  onReject: (approval: AssistantApproval) => void;
}) {
  const status = state?.status ?? approval.status;
  const result = state?.result ?? approval.result;
  const error = state?.error ?? null;
  const busy = Boolean(state?.busy);
  const pending = status === "pending";
  const createdLabel = formatDhakaDateTime(approval.createdAt);
  const decidedLabel = formatDhakaDateTime(approval.decidedAt);

  return (
    <article
      aria-label={approval.summary}
      className="flex flex-col gap-2.5 rounded-lg border border-border bg-card p-3"
    >
      <div className="flex flex-col gap-1">
        <div className="flex items-start justify-between gap-2">
          <p className="min-w-0 flex-1 break-words text-[13px] font-medium text-foreground">
            {approval.summary}
          </p>
          <span
            className={`shrink-0 rounded border px-1.5 py-0.5 text-[11px] font-medium ${
              status === "failed"
                ? "border-destructive/40 text-destructive"
                : status === "pending"
                  ? "border-border text-foreground"
                  : "border-border text-muted-foreground"
            }`}
          >
            {status}
          </span>
        </div>
        <p className="text-[11px] tabular-nums text-muted-foreground">
          {createdLabel}
          {decidedLabel ? ` · decided ${decidedLabel}` : ""}
        </p>
      </div>

      <div className="rounded-md border border-border bg-background/60 px-2.5 py-2">
        <PayloadDetails raw={approval.payload} />
      </div>

      {result && (
        <p
          className={`whitespace-pre-wrap break-words rounded-md border px-2.5 py-1.5 text-[12px] ${
            status === "failed"
              ? "border-destructive/40 text-destructive"
              : "border-border text-foreground"
          }`}
        >
          {result}
        </p>
      )}

      {error && (
        <p
          role="alert"
          className="whitespace-pre-wrap break-words rounded-md border border-destructive/40 px-2.5 py-1.5 text-[12px] text-destructive"
        >
          {error}
        </p>
      )}

      {pending && (
        <div className="flex items-center gap-2 pt-0.5">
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
            variant="outline"
            size="sm"
            disabled={busy}
            onClick={() => onReject(approval)}
          >
            Reject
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
  const inFlightRef = useRef<Set<number>>(new Set());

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
  const pending = approvals.filter((a) => a.status === "pending").sort((a, b) => a.id - b.id);
  const decided = approvals.filter((a) => a.status !== "pending").slice(0, MAX_DECIDED_SHOWN);

  return (
    <div className="drawer-scrollbar flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-4 py-3">
      {isLoading && approvals.length === 0 && (
        <p className="text-[13px] text-muted-foreground">Loading approvals…</p>
      )}
      {isError && approvals.length === 0 && (
        <p role="alert" className="text-[13px] text-destructive">
          Couldn&apos;t load approvals.
        </p>
      )}

      {!isLoading && !isError && pending.length === 0 && (
        <p className="text-[13px] text-muted-foreground">Nothing waiting for approval.</p>
      )}

      {pending.length > 0 && (
        <div className="flex flex-col gap-2.5">
          {pending.map((approval) => (
            <ApprovalCard
              key={approval.id}
              approval={approval}
              state={cards[approval.id]}
              onApprove={(item) => void handleApprove(item)}
              onReject={(item) => void handleReject(item)}
            />
          ))}
        </div>
      )}

      {decided.length > 0 && (
        <section className="flex flex-col gap-2 border-t border-border pt-2">
          <button
            type="button"
            aria-expanded={showDecided}
            onClick={() => setShowDecided((prev) => !prev)}
            className="dash-control flex w-fit items-center gap-1 rounded px-1 py-0.5 text-[12px] font-medium text-muted-foreground hover:text-foreground"
          >
            {showDecided ? (
              <ChevronDown className="size-3.5" aria-hidden />
            ) : (
              <ChevronRight className="size-3.5" aria-hidden />
            )}
            Decided ({decided.length})
          </button>

          {showDecided && (
            <div className="flex flex-col gap-2.5">
              {decided.map((approval) => (
                <ApprovalCard
                  key={approval.id}
                  approval={approval}
                  state={cards[approval.id]}
                  onApprove={(item) => void handleApprove(item)}
                  onReject={(item) => void handleReject(item)}
                />
              ))}
            </div>
          )}
        </section>
      )}
    </div>
  );
}
