import { useApprovals } from "@/lib/assistantQueries";
import { ApprovalCard, useApprovalActions } from "./ApprovalCard";

/** The cards an answer is waiting on, under that answer. One that was decided
    here stays, so its result shows; older decided ones are in the Approvals tab. */
export function ChatApprovals({ ids }: { ids: number[] }) {
  const { data: approvals = [] } = useApprovals();
  const { cards, handleApprove, handleReject } = useApprovalActions();
  const shown = approvals
    .filter((a) => ids.includes(a.id) && (a.status === "pending" || cards[a.id]))
    .sort((a, b) => a.id - b.id);

  if (shown.length === 0) return null;
  return (
    <div className="flex flex-col gap-2 pt-1">
      {shown.map((approval) => (
        <ApprovalCard
          key={approval.id}
          approval={approval}
          state={cards[approval.id]}
          onApprove={(item) => void handleApprove(item)}
          onReject={(item) => void handleReject(item)}
        />
      ))}
    </div>
  );
}
