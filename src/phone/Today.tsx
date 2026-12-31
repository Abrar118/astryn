import { useState } from "react";
import { SignedOut, labelAttention, type BriefRow, type RankedItem } from "./api";
import {
  dhakaDayKey,
  formatDhakaDateTime,
  formatDhakaHeaderDate,
  formatDhakaTime,
} from "./events";
import { Icon, Segmented, StatusMark } from "./ui";

export interface TodayProps {
  brief: BriefRow | null;
  attention: RankedItem[];
  pendingApprovals: number;
  connected: boolean;
  embedded?: boolean;
  onOpenApprovals: () => void;
  onAttentionChanged: (itemKey: string, urgent: boolean) => void;
  onSignedOut: () => void;
}

const URGENCY_OPTIONS = [
  { value: "urgent", label: "Urgent" },
  { value: "normal", label: "Not urgent" },
] as const;

function isItemUrgent(item: RankedItem): boolean {
  if (item.labelled !== null) {
    return item.labelled;
  }
  return item.priority === "urgent";
}

function formatBriefTimestamp(iso: string): string {
  const todayKey = dhakaDayKey(new Date());
  if (dhakaDayKey(iso) === todayKey) {
    return formatDhakaTime(iso);
  }
  return formatDhakaDateTime(iso);
}

function formatItemDetail(item: RankedItem): string {
  const parts: string[] = [];
  if (item.context) {
    parts.push(item.context);
  } else if (item.source) {
    parts.push(item.source);
  }
  if (item.reason) {
    parts.push(item.reason);
  } else if (item.detail) {
    parts.push(item.detail);
  }
  return parts.join(" · ");
}

export function Today({
  brief,
  attention,
  pendingApprovals,
  connected,
  embedded = false,
  onOpenApprovals,
  onAttentionChanged,
  onSignedOut,
}: TodayProps) {
  const [expandedKey, setExpandedKey] = useState<string | null>(null);
  const [savingKey, setSavingKey] = useState<string | null>(null);
  const [labelError, setLabelError] = useState<string | null>(null);

  const briefParagraphs = brief
    ? brief.content
        .split(/\n{2,}/)
        .map((part) => part.trim())
        .filter((part) => part.length > 0)
    : [];

  const handleUrgency = async (item: RankedItem, nextValue: "urgent" | "normal") => {
    const nextUrgent = nextValue === "urgent";
    if (savingKey === item.key) {
      return;
    }
    const previousUrgent = isItemUrgent(item);
    setLabelError(null);
    setSavingKey(item.key);
    onAttentionChanged(item.key, nextUrgent);

    try {
      await labelAttention(item.key, nextUrgent);
    } catch (err) {
      onAttentionChanged(item.key, previousUrgent);
      if (err instanceof SignedOut) {
        onSignedOut();
        return;
      }
      setLabelError(
        err instanceof Error && err.message ? err.message : "Could not save that label.",
      );
    } finally {
      setSavingKey(null);
    }
  };

  const statusLegend = (
    <span className="legend">
      {connected ? (
        <>
          <span className="dot" aria-hidden="true" />
          Connected
        </>
      ) : (
        <>
          <StatusMark kind="off" />
          Offline
        </>
      )}
    </span>
  );

  const briefSection = (
    <section className="brief" aria-label="Morning brief">
      <div className="legend">
        Morning brief{" "}
        {brief ? (
          <time dateTime={brief.createdAt}>{formatBriefTimestamp(brief.createdAt)}</time>
        ) : null}
      </div>
      {briefParagraphs.length > 0 ? (
        briefParagraphs.map((paragraph, idx) => <p key={idx}>{paragraph}</p>)
      ) : (
        <p className="placeholder-note">No brief yet today.</p>
      )}
    </section>
  );

  const attentionSection = (
    <section aria-label="Needs you">
      <div className="group-head">
        <h3>
          Needs you
          <span className="count">{attention.length}</span>
        </h3>
      </div>
      {labelError ? (
        <p className="err decision-err" role="alert">
          <StatusMark kind="urgent" />
          <span>{labelError}</span>
        </p>
      ) : null}
      {attention.length === 0 ? (
        <p className="placeholder-note">Nothing needs you right now.</p>
      ) : (
        <ul className="panel">
          {attention.map((item) => {
            const urgent = isItemUrgent(item);
            const expanded = expandedKey === item.key;
            const detail = formatItemDetail(item);
            return (
              <li key={item.key}>
                <button
                  type="button"
                  className="row"
                  aria-expanded={expanded}
                  onClick={() => setExpandedKey(expanded ? null : item.key)}
                >
                  <StatusMark kind={urgent ? "urgent" : "normal"} />
                  <span className="body">
                    <span className="t">{item.title}</span>
                    {detail ? <span className="d">{detail}</span> : null}
                  </span>
                  <span className={urgent ? "u urgent" : "u"}>
                    {urgent ? "Urgent" : "Not urgent"}
                  </span>
                </button>
                {expanded ? (
                  <div className="row-more">
                    <Segmented
                      label={`How urgent is ${item.title}?`}
                      value={urgent ? "urgent" : "normal"}
                      options={URGENCY_OPTIONS}
                      onChange={(value) => {
                        if (savingKey !== item.key) {
                          void handleUrgency(item, value);
                        }
                      }}
                    />
                  </div>
                ) : null}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );

  if (embedded) {
    return (
      <section className="wide-today" aria-label="Today">
        <div className="wide-right-head">
          <h3>{formatDhakaHeaderDate()}</h3>
          {statusLegend}
        </div>
        {briefSection}
        {attentionSection}
      </section>
    );
  }

  return (
    <>
      <header className="topbar head date">
        <h2>{formatDhakaHeaderDate()}</h2>
        {statusLegend}
      </header>
      <main className="scroll" tabIndex={0} aria-label="Today">
        <div className="face">
          {briefSection}

          {pendingApprovals > 0 ? (
            <button type="button" className="ok-row" onClick={onOpenApprovals}>
              <span className="n">{pendingApprovals}</span>
              <span className="body">
                <b>Waiting for your OK</b>
                <span className="d">
                  {pendingApprovals === 1 ? "1 request to review" : `${pendingApprovals} requests to review`}
                </span>
              </span>
              <Icon name="chevron" />
            </button>
          ) : null}

          {attentionSection}
        </div>
      </main>
    </>
  );
}
