import { useState } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";
import { useApprovals } from "@/lib/assistantQueries";
import { ApprovalCard, useApprovalActions } from "./ApprovalCard";

const MAX_DECIDED_SHOWN = 20;

export function ApprovalsTab() {
  const { data: approvals = [], isLoading, isError } = useApprovals();
  const { cards, handleApprove, handleReject } = useApprovalActions();
  const [showDecided, setShowDecided] = useState(false);
  const [deferredIds, setDeferredIds] = useState<number[]>([]);

  const handleNotNow = (id: number) => {
    setDeferredIds((prev) => [...prev.filter((item) => item !== id), id]);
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
