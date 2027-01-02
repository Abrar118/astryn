import { useCallback, useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import {
  applyMailSort,
  errorText,
  getMailSort,
  previewMailSort,
  setMailSort,
  setMailSortSender,
  type MailSortAccount,
  type MailTag,
} from "@/lib/commands";
import { Switch } from "../SettingsPanel";

const TAG_LABELS: Record<MailTag, string> = {
  personal: "Personal",
  important: "Important",
  can_wait: "Can wait",
};

/** Sorting the inbox of personal Gmail accounts into three labels. */
export function MailSortPanel() {
  const [accounts, setAccounts] = useState<MailSortAccount[]>([]);
  const [busy, setBusy] = useState(false);
  const [left, setLeft] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const stopped = useRef(false);

  const load = useCallback(async () => {
    setAccounts(await getMailSort());
  }, []);
  useEffect(() => {
    stopped.current = false;
    load().catch((e) => setError(errorText(e)));
    return () => {
      // Leaving the page stops a running preview after its current batch.
      stopped.current = true;
    };
  }, [load]);

  const run = async (work: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await work();
    } catch (e) {
      setError(errorText(e));
    } finally {
      await load().catch(() => {});
      setLeft(null);
      setBusy(false);
    }
  };

  const preview = (accountId: string) =>
    run(async () => {
      for (;;) {
        const rest = await previewMailSort(accountId);
        if (rest === 0 || stopped.current) return;
        setLeft(rest);
        await load();
      }
    });

  const personal = accounts.filter((account) => account.personal);
  if (personal.length === 0 && !error) return null;

  return (
    <section aria-label="Sort mail" className="dash-zone flex flex-col gap-3 px-4 py-4">
      <div className="flex flex-col gap-0.5">
        <h2 className="text-[13px] font-semibold tracking-tight text-foreground">Sort mail</h2>
        <p className="text-[12px] text-muted-foreground">
          Labels inbox mail Personal, Important or Can wait. Nothing is archived, deleted or marked read.
        </p>
      </div>
      {personal.map((account) => (
        <div key={account.accountId} className="flex flex-col gap-2">
          <div className="flex items-center justify-between gap-3">
            <span className="min-w-0 truncate text-[13px] text-foreground">{account.email}</span>
            <Switch
              label={`Sort mail in ${account.email}`}
              checked={account.on}
              disabled={busy}
              onChange={(on) => void run(() => setMailSort(account.accountId, on))}
            />
          </div>
          {account.on && (
            <>
              <p className="text-[12px] text-muted-foreground">
                {account.cleanupDone
                  ? "New mail is sorted on its own. Change a label in Gmail and it learns from that."
                  : "Preview the inbox first. New mail is sorted once you apply the preview."}
              </p>
              {account.preview.length > 0 && (
                <ul className="drawer-scrollbar flex max-h-72 flex-col gap-2 overflow-y-auto">
                  {account.preview.map((group) => (
                    <li
                      key={`${group.sender} ${group.tag}`}
                      className="flex items-center justify-between gap-3"
                    >
                      <div className="min-w-0">
                        <p className="truncate text-[12px] text-foreground">
                          {group.sender || "Unknown sender"} · {group.count}
                        </p>
                        <p className="truncate text-[12px] text-muted-foreground">{group.subject}</p>
                      </div>
                      <select
                        aria-label={`Label for ${group.sender}`}
                        value={group.tag}
                        disabled={busy}
                        onChange={(e) =>
                          void run(() =>
                            setMailSortSender(account.accountId, group.sender, e.target.value as MailTag),
                          )
                        }
                        className="dash-control shrink-0 rounded-md bg-foreground/[0.06] px-2 py-1 text-[12px] text-foreground"
                      >
                        {group.tag === "none" && <option value="none">No label</option>}
                        {Object.entries(TAG_LABELS).map(([value, label]) => (
                          <option key={value} value={value}>
                            {label}
                          </option>
                        ))}
                      </select>
                    </li>
                  ))}
                </ul>
              )}
              <div className="flex items-center gap-2">
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={busy}
                  onClick={() => void preview(account.accountId)}
                >
                  Preview inbox
                </Button>
                {account.preview.length > 0 && (
                  <Button
                    type="button"
                    size="sm"
                    disabled={busy}
                    onClick={() => void run(() => applyMailSort(account.accountId))}
                  >
                    Apply labels
                  </Button>
                )}
                {busy && (
                  <span role="status" className="text-[12px] text-muted-foreground">
                    {left === null ? "Working…" : `Working… ${left} left`}
                  </span>
                )}
              </div>
            </>
          )}
        </div>
      ))}
      {error && (
        <p role="alert" className="text-[12px] text-destructive">
          {error}
        </p>
      )}
    </section>
  );
}
