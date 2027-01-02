import { useEffect, useRef, useState } from "react";
import {
  Conflict,
  SignedOut,
  Unreachable,
  decideApproval,
  type ApprovalView,
} from "./api";
import { formatDhakaDateTime } from "./events";
import { Icon, Segmented, Sheet, StatusMark, type StatusKind } from "./ui";
import { approvalKindLabel, cardFields, sendsSomething, shownOnCard } from "../lib/approvalLabels";
import { pageChange } from "../lib/lineDiff";

const LONG_TEXT_CHARS = 240;
const LONG_TEXT_LINES = 5;
const CONFIRM_ARM_DELAY_MS = 450;
const CHANGED_MSG = "This changed. Look at it again.";
const UNCERTAIN_MSG = "No answer yet. Check History before trying again.";

type ApprovalsSubTab = "waiting" | "history";

const SUB_TAB_OPTIONS = [
  { value: "waiting", label: "Waiting" },
  { value: "history", label: "History" },
] as const;

export interface ApprovalsProps {
  approvals: ApprovalView[];
  loading: boolean;
  loadError: string | null;
  embedded?: boolean;
  onReload: () => Promise<void> | void;
  onSignedOut: () => void;
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function isLongString(value: string): boolean {
  return value.length > LONG_TEXT_CHARS || value.split("\n").length > LONG_TEXT_LINES;
}

/** Direction overrides can make text read differently from what will be sent. */
function showHidden(text: string): string {
  return text.replace(/[\u061C\u200B-\u200F\u202A-\u202E\u2060\u2066-\u2069\uFEFF]/g, "\uFFFD");
}

function historyStatus(status: string): { label: string; kind: StatusKind } {
  switch (status) {
    case "done":
      return { label: "Done", kind: "ok" };
    case "running":
      return { label: "Running", kind: "wait" };
    case "rejected":
      return { label: "Rejected", kind: "off" };
    case "failed":
      return { label: "Failed", kind: "urgent" };
    default:
      return { label: status, kind: "off" };
  }
}

function PayloadValue({ value }: { value: unknown }) {
  if (value === null) {
    return <span className="payload-empty">cleared</span>;
  }
  if (typeof value === "string") {
    const text = showHidden(value);
    if (isLongString(text)) {
      return (
        <div className="payload-scroll mono" tabIndex={0}>
          {text}
        </div>
      );
    }
    return <span>{text}</span>;
  }
  if (typeof value === "number" || typeof value === "boolean") {
    return <span className="mono">{String(value)}</span>;
  }
  if (Array.isArray(value)) {
    if (value.length === 0) {
      return <span className="mono payload-empty">[]</span>;
    }
    return (
      <div className="payload-nested">
        {value.map((item, idx) => (
          <div key={idx} className="payload-item">
            <span className="payload-key mono">[{idx}]</span>
            <PayloadValue value={item} />
          </div>
        ))}
      </div>
    );
  }
  if (isPlainObject(value)) {
    const entries = Object.entries(value);
    if (entries.length === 0) {
      return <span className="mono payload-empty">{"{}"}</span>;
    }
    return (
      <div className="payload-nested">
        <PayloadObject entries={entries} />
      </div>
    );
  }
  return <span>{String(value)}</span>;
}

function PayloadObject({ entries }: { entries: [string, unknown][] }) {
  return (
    <dl className="fields">
      {entries.map(([key, value]) => (
        <div key={key}>
          <dt className="mono">{key}</dt>
          <dd>
            <PayloadValue value={value} />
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
    <div className="page-change">
      <p className="page-change-path mono">{showHidden(change.path)}</p>
      {change.lines.length === 0 ? (
        <p className="payload-empty">{change.isNew ? "Empty page" : "No changes"}</p>
      ) : (
        <div className="page-diff mono" tabIndex={0}>
          {change.lines.map((line, idx) => {
            if (line.op === "gap") {
              return (
                <div key={idx} className="page-diff-gap">
                  {`… ${line.count} unchanged lines`}
                </div>
              );
            }
            const text = showHidden(line.text);
            if (line.op === "add") {
              return (
                <div key={idx} className="page-diff-line page-diff-add">
                  <span className="page-diff-sign">+ </span>
                  {text}
                </div>
              );
            }
            if (line.op === "remove") {
              return (
                <div key={idx} className="page-diff-line page-diff-remove">
                  <span className="page-diff-sign">- </span>
                  {text}
                </div>
              );
            }
            return (
              <div key={idx} className="page-diff-line">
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
    const text = showHidden(raw);
    return isLongString(text) ? (
      <div className="payload-scroll mono" tabIndex={0}>
        {text}
      </div>
    ) : (
      <p className="payload-scroll mono">{text}</p>
    );
  }

  if (isPlainObject(parsed)) {
    const entries = Object.entries(cardFields(kind, parsed)).filter(([field]) => shownOnCard(kind, field));
    if (entries.length === 0) {
      return <p className="form-help">No fields</p>;
    }
    return <PayloadObject entries={entries} />;
  }

  return <PayloadValue value={parsed} />;
}

export function Approvals({
  approvals,
  loading,
  loadError,
  embedded = false,
  onReload,
  onSignedOut,
}: ApprovalsProps) {
  const [subTab, setSubTab] = useState<ApprovalsSubTab>("waiting");
  const [deferredIds, setDeferredIds] = useState<number[]>([]);
  const [busyIds, setBusyIds] = useState<Set<number>>(() => new Set());
  const [uncertainIds, setUncertainIds] = useState<Set<number>>(() => new Set());
  const [cardErrors, setCardErrors] = useState<Record<number, string>>({});
  const [confirming, setConfirming] = useState<ApprovalView | null>(null);
  const [confirmArmed, setConfirmArmed] = useState(false);

  const inFlightRef = useRef<Set<number>>(new Set());
  const armTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const cancelConfirmRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    return () => {
      if (armTimerRef.current !== null) {
        clearTimeout(armTimerRef.current);
      }
    };
  }, []);

  const clearArmTimer = () => {
    if (armTimerRef.current !== null) {
      clearTimeout(armTimerRef.current);
      armTimerRef.current = null;
    }
  };

  const setBusy = (id: number, value: boolean) => {
    setBusyIds((prev) => {
      const next = new Set(prev);
      if (value) {
        next.add(id);
      } else {
        next.delete(id);
      }
      return next;
    });
  };

  const setError = (id: number, message: string | null) => {
    setCardErrors((prev) => {
      if (message === null) {
        if (!(id in prev)) {
          return prev;
        }
        const next = { ...prev };
        delete next[id];
        return next;
      }
      return { ...prev, [id]: message };
    });
  };

  const markUncertain = (id: number) => {
    setUncertainIds((prev) => {
      const next = new Set(prev);
      next.add(id);
      return next;
    });
  };

  const openConfirm = (approval: ApprovalView) => {
    if (inFlightRef.current.has(approval.id) || uncertainIds.has(approval.id)) {
      return;
    }
    clearArmTimer();
    setConfirmArmed(false);
    setConfirming(approval);
    armTimerRef.current = setTimeout(() => {
      armTimerRef.current = null;
      setConfirmArmed(true);
    }, CONFIRM_ARM_DELAY_MS);
  };

  const closeConfirm = () => {
    if (confirming && inFlightRef.current.has(confirming.id)) {
      return;
    }
    clearArmTimer();
    setConfirmArmed(false);
    setConfirming(null);
  };

  const runDecision = async (
    approval: ApprovalView,
    body: { decision: "approve"; digest: string } | { decision: "reject" },
  ) => {
    if (inFlightRef.current.has(approval.id) || uncertainIds.has(approval.id)) {
      return;
    }
    inFlightRef.current.add(approval.id);
    setBusy(approval.id, true);
    setError(approval.id, null);

    try {
      await decideApproval(approval.id, body);
      clearArmTimer();
      setConfirmArmed(false);
      setConfirming((prev) => (prev && prev.id === approval.id ? null : prev));
      await onReload();
    } catch (err) {
      clearArmTimer();
      setConfirmArmed(false);
      setConfirming((prev) => (prev && prev.id === approval.id ? null : prev));

      if (err instanceof SignedOut) {
        onSignedOut();
        return;
      }
      if (err instanceof Unreachable) {
        markUncertain(approval.id);
        setError(approval.id, UNCERTAIN_MSG);
        await onReload();
        return;
      }
      if (err instanceof Conflict) {
        const message = err.text && err.text !== "Conflict." ? err.text : CHANGED_MSG;
        setError(approval.id, message);
        await onReload();
        return;
      }
      setError(
        approval.id,
        err instanceof Error && err.message ? err.message : "Could not send your decision.",
      );
      await onReload();
    } finally {
      inFlightRef.current.delete(approval.id);
      setBusy(approval.id, false);
    }
  };

  const handleNotNow = (id: number) => {
    if (inFlightRef.current.has(id)) {
      return;
    }
    setDeferredIds((prev) => [...prev.filter((item) => item !== id), id]);
  };

  const pendingBase = approvals
    .filter((a) => a.status === "pending")
    .sort((a, b) => a.id - b.id);
  const deferredSet = new Set(deferredIds);
  const waitingList = [
    ...pendingBase.filter((a) => !deferredSet.has(a.id)),
    ...deferredIds
      .map((id) => pendingBase.find((a) => a.id === id))
      .filter((a): a is ApprovalView => a !== undefined),
  ];

  const historyList = approvals
    .filter((a) => a.status !== "pending")
    .sort((a, b) => {
      const timeA = Date.parse(a.decidedAt ?? a.createdAt) || 0;
      const timeB = Date.parse(b.decidedAt ?? b.createdAt) || 0;
      return timeB - timeA || b.id - a.id;
    });

  const body = (
    <>
      <div className="tabs-s">
        <Segmented
          label="Which approvals"
          value={subTab}
          onChange={setSubTab}
          options={SUB_TAB_OPTIONS}
        />
      </div>

      {loadError && approvals.length === 0 ? (
        <p className="err" role="alert">
          <StatusMark kind="urgent" />
          <span>{loadError}</span>
        </p>
      ) : null}

      {loading && approvals.length === 0 ? (
        <p className="placeholder-note" role="status">
          Loading approvals…
        </p>
      ) : subTab === "waiting" ? (
        waitingList.length === 0 ? (
          <p className="placeholder-note">Nothing waiting for your OK.</p>
        ) : (
          <div className="approval-stack">
            {waitingList.map((approval) => {
              const busy = busyIds.has(approval.id);
              const uncertain = uncertainIds.has(approval.id);
              const error = cardErrors[approval.id];
              const createdLabel = formatDhakaDateTime(approval.createdAt);

              return (
                <article
                  key={approval.id}
                  className="decision"
                  aria-label={`Needs your OK: ${approval.summary}`}
                >
                  <div className="legend">
                    <StatusMark kind="wait" />
                    Needs your OK · {approvalKindLabel(approval.kind)}
                    {createdLabel ? (
                      <>
                        {" · "}
                        <time dateTime={approval.createdAt}>{createdLabel}</time>
                      </>
                    ) : null}
                  </div>
                  <h3>{approval.summary}</h3>

                  <div className={sendsSomething(approval.kind) ? "payload-all" : undefined}>
                    <PayloadDetails kind={approval.kind} raw={approval.payload} />
                  </div>

                  {error ? (
                    <p className="err decision-err" role="alert">
                      <StatusMark kind={uncertain ? "wait" : "urgent"} />
                      <span>{error}</span>
                    </p>
                  ) : null}

                  <div className="actions">
                    {uncertain ? (
                      <button
                        type="button"
                        className="btn outline block later"
                        onClick={() => setSubTab("history")}
                      >
                        Check History
                      </button>
                    ) : (
                      <>
                        <button
                          type="button"
                          className="btn primary"
                          disabled={busy}
                          onClick={() => openConfirm(approval)}
                        >
                          Approve
                        </button>
                        <button
                          type="button"
                          className="btn danger"
                          disabled={busy}
                          onClick={() => void runDecision(approval, { decision: "reject" })}
                        >
                          <Icon name="close" />
                          Reject
                        </button>
                        <button
                          type="button"
                          className="btn ghost later"
                          disabled={busy}
                          onClick={() => handleNotNow(approval.id)}
                        >
                          Not now
                        </button>
                      </>
                    )}
                  </div>
                </article>
              );
            })}
          </div>
        )
      ) : historyList.length === 0 ? (
        <p className="placeholder-note">No decided approvals yet.</p>
      ) : (
        <ul className="panel history-panel">
          {historyList.map((approval) => {
            const info = historyStatus(approval.status);
            const when = formatDhakaDateTime(approval.decidedAt ?? approval.createdAt);
            return (
              <li key={approval.id}>
                <div className="row">
                  <StatusMark kind={info.kind} />
                  <span className="body history-meta">
                    <span className="t">{approval.summary}</span>
                    <span className="d">
                      {info.label}
                      {when ? ` · ${when}` : ""}
                    </span>
                    {approval.result ? (
                      <span className="receipt-result">{showHidden(approval.result)}</span>
                    ) : null}
                  </span>
                </div>
              </li>
            );
          })}
        </ul>
      )}
    </>
  );

  const confirmSheet = (
    <Sheet
      open={confirming !== null}
      onClose={closeConfirm}
      title="Approve this request?"
      initialFocusRef={cancelConfirmRef}
      footer={
        confirming ? (
          <>
            <p className="note">Allows this one change only. Astryn asks again next time.</p>
            <button
              type="button"
              className="btn primary block"
              disabled={!confirmArmed || busyIds.has(confirming.id)}
              onClick={() =>
                void runDecision(confirming, {
                  decision: "approve",
                  digest: confirming.digest,
                })
              }
            >
              {busyIds.has(confirming.id) ? "Sending…" : "Allow once"}
            </button>
            <button
              ref={cancelConfirmRef}
              type="button"
              className="btn outline block"
              disabled={busyIds.has(confirming.id)}
              onClick={closeConfirm}
            >
              Cancel
            </button>
          </>
        ) : null
      }
    >
      {confirming ? (
        <div className="solid">
          <p className="confirm-title">{confirming.summary}</p>
          <div className={sendsSomething(confirming.kind) ? "payload-all" : undefined}>
            <PayloadDetails kind={confirming.kind} raw={confirming.payload} />
          </div>
        </div>
      ) : null}
    </Sheet>
  );

  if (embedded) {
    return (
      <section className="wide-approvals" aria-label="Approvals">
        <div className="wide-right-head">
          <h3>Approvals</h3>
          <span className="legend">
            <StatusMark kind={waitingList.length > 0 ? "wait" : "ok"} />
            {waitingList.length} waiting
          </span>
        </div>
        {body}
        {confirmSheet}
      </section>
    );
  }

  return (
    <>
      <header className="topbar head">
        <h2>Approvals</h2>
        <span className="legend">
          <StatusMark kind={waitingList.length > 0 ? "wait" : "ok"} />
          {waitingList.length} waiting
        </span>
      </header>
      <main className="scroll" tabIndex={0} aria-label="Approvals">
        <div className="face">{body}</div>
      </main>
      {confirmSheet}
    </>
  );
}
