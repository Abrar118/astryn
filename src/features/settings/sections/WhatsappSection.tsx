import { useState, type FormEvent } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { gooeyToast } from "goey-toast";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { addWhatsappAccount, errorText, openWhatsappAccount, removeWhatsappAccount } from "@/lib/commands";
import { useWhatsappAccounts, WHATSAPP_KEY } from "@/lib/whatsappQueries";
import { SectionHeader } from "../SectionHeader";
import { SettingsPanel, SettingsZone } from "../SettingsPanel";

export function WhatsappSection() {
  const qc = useQueryClient();
  const { data: accounts = [] } = useWhatsappAccounts();
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);

  const run = async (title: string, action: () => Promise<void>) => {
    setBusy(true);
    try {
      await action();
    } catch (err) {
      gooeyToast.error(title, { description: errorText(err) });
    } finally {
      setBusy(false);
      await qc.invalidateQueries({ queryKey: WHATSAPP_KEY });
    }
  };

  const add = (e: FormEvent) => {
    e.preventDefault();
    const value = name.trim();
    if (!value || busy) return;
    setName("");
    void run("Couldn't add the account", () => addWhatsappAccount(value));
  };

  return (
    <>
      <SectionHeader
        title="WhatsApp"
        description="WhatsApp's own web page, one window and one login per account. Astryn reads only the unread count."
      />
      <SettingsPanel label="WhatsApp accounts">
        <SettingsZone title="Accounts" hint="Closing a WhatsApp window hides it, so it keeps counting.">
          {accounts.length === 0 && <p className="text-[13px] text-muted-foreground">No accounts yet.</p>}
          <ul className="flex flex-col gap-1.5">
            {accounts.map((a) => (
              <li key={a.id} className="-mx-2 flex items-center gap-2 rounded-lg px-2 py-1 text-[13px] transition-colors hover:bg-foreground/[0.04]">
                <span className="flex-1 truncate text-foreground">{a.name}</span>
                {a.unread > 0 && <span className="tabular-nums text-muted-foreground">{a.unread} unread</span>}
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={busy}
                  onClick={() => void run("Couldn't open WhatsApp", () => openWhatsappAccount(a.id))}
                >
                  Open
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={busy}
                  aria-label={`Remove ${a.name}`}
                  onClick={() => void run("Couldn't remove the account", () => removeWhatsappAccount(a.id))}
                >
                  Remove
                </Button>
              </li>
            ))}
          </ul>
          <form onSubmit={add} className="flex items-end gap-2">
            <div className="flex flex-1 flex-col gap-1">
              <Label htmlFor="whatsapp-name">Account name</Label>
              <Input id="whatsapp-name" value={name} maxLength={40} placeholder="Personal" onChange={(e) => setName(e.target.value)} />
            </div>
            <Button type="submit" size="sm" disabled={busy || !name.trim()}>
              Add account
            </Button>
          </form>
        </SettingsZone>
      </SettingsPanel>
    </>
  );
}
