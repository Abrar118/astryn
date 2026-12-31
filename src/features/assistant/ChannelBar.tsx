import { useId, useState, type FormEvent } from "react";
import { Dialog } from "@base-ui/react/dialog";
import { Menu } from "@base-ui/react/menu";
import { useQueryClient } from "@tanstack/react-query";
import { Check, ChevronDown, MoreHorizontal, Pencil, Plus, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { ASSISTANT_KEYS } from "@/lib/assistantQueries";
import {
  MAIN_CHANNEL_ID,
  createAssistantChannel,
  deleteAssistantChannel,
  errorText,
  updateAssistantChannel,
  type AssistantChannel,
} from "@/lib/commands";
import { cn } from "@/lib/utils";

const MAX_NAME_CHARS = 40;
const MAX_PURPOSE_CHARS = 1_000;

const CHANNEL_DOT_COLORS = [
  "bg-primary-text",
  "bg-info",
  "bg-warning",
  "bg-success",
  "bg-merged",
  "bg-destructive",
] as const;

export function channelDotClass(channelId: number): string {
  const index = Math.abs(Math.trunc(channelId) - 1) % CHANNEL_DOT_COLORS.length;
  return CHANNEL_DOT_COLORS[index];
}

const MENU_POPUP_CLASS =
  "glass drawer-scrollbar max-h-72 min-w-52 max-w-72 overflow-y-auto rounded-[14px] p-1.5 text-popover-foreground outline-none";
const MENU_ITEM_CLASS =
  "flex cursor-pointer items-center gap-2.5 rounded-[9px] px-2.5 py-1.5 text-[13px] text-foreground outline-none select-none data-[highlighted]:bg-foreground/[0.06]";
const FIELD_CLASS =
  "w-full rounded-lg border-0 bg-muted px-3 py-2 text-[13px] text-foreground outline-none ring-0 placeholder:text-muted-foreground focus-visible:ring-2 focus-visible:ring-ring read-only:opacity-70";
const DIALOG_POPUP_CLASS =
  "glass fixed top-1/2 left-1/2 z-50 w-[min(420px,92vw)] -translate-x-1/2 -translate-y-1/2 rounded-[18px] p-5 text-popover-foreground outline-none";

type EditorState =
  | { mode: "create" }
  | { mode: "edit"; id: number; name: string; purpose: string; isMain: boolean };

type DeleteState = { id: number; name: string };

export function ChannelBar({
  channels,
  currentChannelId,
  onSelectChannel,
}: {
  channels: AssistantChannel[];
  currentChannelId: number;
  onSelectChannel: (id: number) => void;
}) {
  const qc = useQueryClient();
  const nameId = useId();
  const purposeId = useId();
  const purposeHintId = useId();

  const currentChannel = channels.find((c) => c.id === currentChannelId);
  const currentName = currentChannel?.name ?? "Main";
  const isCurrentMain = currentChannelId === MAIN_CHANNEL_ID;

  const [editor, setEditor] = useState<EditorState | null>(null);
  const [name, setName] = useState("");
  const [purpose, setPurpose] = useState("");
  const [formError, setFormError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  const [deleteTarget, setDeleteTarget] = useState<DeleteState | null>(null);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const [deleting, setDeleting] = useState(false);

  const openCreate = () => {
    setName("");
    setPurpose("");
    setFormError(null);
    setEditor({ mode: "create" });
  };

  const openEdit = () => {
    const channel = currentChannel ?? {
      id: currentChannelId,
      name: currentName,
      purpose: "",
    };
    setName(channel.name);
    setPurpose(channel.purpose);
    setFormError(null);
    setEditor({
      mode: "edit",
      id: channel.id,
      name: channel.name,
      purpose: channel.purpose,
      isMain: channel.id === MAIN_CHANNEL_ID,
    });
  };

  const closeEditor = () => {
    if (saving) return;
    setEditor(null);
    setFormError(null);
  };

  const openDelete = () => {
    if (isCurrentMain) return;
    setDeleteError(null);
    setDeleteTarget({ id: currentChannelId, name: currentName });
  };

  const closeDelete = () => {
    if (deleting) return;
    setDeleteTarget(null);
    setDeleteError(null);
  };

  const editorIsMain = editor?.mode === "edit" && editor.isMain;
  const trimmedName = name.trim();
  const canSave = !saving && (editorIsMain || trimmedName.length > 0);

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!editor || saving) return;

    let nextName: string;
    if (editor.mode === "edit" && editor.isMain) {
      nextName = editor.name;
    } else {
      if (trimmedName.length === 0) {
        setFormError("Enter a name for the channel.");
        return;
      }
      nextName = trimmedName;
    }

    const nextPurpose = purpose.trim();
    setFormError(null);
    setSaving(true);
    try {
      if (editor.mode === "create") {
        const created = await createAssistantChannel(nextName, nextPurpose);
        // An older list still loading would not hold the new channel and would drop the user in Main.
        await qc.cancelQueries({ queryKey: ASSISTANT_KEYS.channels });
        qc.setQueryData<AssistantChannel[]>(ASSISTANT_KEYS.channels, (old) =>
          old ? [...old.filter((c) => c.id !== created.id), created] : [created],
        );
        onSelectChannel(created.id);
        setEditor(null);
        void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.channels });
      } else {
        const updated = await updateAssistantChannel(editor.id, nextName, nextPurpose);
        qc.setQueryData<AssistantChannel[]>(ASSISTANT_KEYS.channels, (old) =>
          old ? old.map((c) => (c.id === updated.id ? updated : c)) : [updated],
        );
        setEditor(null);
        void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.channels });
      }
    } catch (err) {
      setFormError(errorText(err));
    } finally {
      setSaving(false);
    }
  };

  const handleDelete = async () => {
    if (!deleteTarget || deleting) return;
    const targetId = deleteTarget.id;
    setDeleteError(null);
    setDeleting(true);
    try {
      await deleteAssistantChannel(targetId);
      setDeleteTarget(null);
      qc.setQueryData<AssistantChannel[]>(ASSISTANT_KEYS.channels, (old) =>
        old ? old.filter((c) => c.id !== targetId) : undefined,
      );
      qc.removeQueries({ queryKey: ASSISTANT_KEYS.historyOf(targetId) });
      onSelectChannel(MAIN_CHANNEL_ID);
      void qc.invalidateQueries({ queryKey: ASSISTANT_KEYS.channels });
    } catch (err) {
      setDeleteError(errorText(err));
    } finally {
      setDeleting(false);
    }
  };

  return (
    <div className="flex shrink-0 items-center justify-between gap-2 px-3 pt-0.5 pb-1.5">
      <Menu.Root>
        <Menu.Trigger className="dash-control flex min-w-0 max-w-[calc(100%-2.5rem)] items-center gap-2 rounded-lg px-2 py-1 text-[13.5px] font-semibold text-foreground transition-colors hover:bg-foreground/[0.06] motion-reduce:transition-none">
          <span aria-hidden className={cn("size-2 shrink-0 rounded-full", channelDotClass(currentChannelId))} />
          <span className="truncate">{currentName}</span>
          <ChevronDown className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
        </Menu.Trigger>
        <Menu.Portal>
          <Menu.Positioner side="bottom" align="start" sideOffset={4} className="z-50">
            <Menu.Popup data-command-shortcut-blocker className={MENU_POPUP_CLASS}>
              {channels.map((ch) => {
                const isCurrent = ch.id === currentChannelId;
                return (
                  <Menu.Item
                    key={ch.id}
                    onClick={() => onSelectChannel(ch.id)}
                    className={cn(MENU_ITEM_CLASS, isCurrent && "bg-primary/15")}
                  >
                    <span aria-hidden className={cn("size-2 shrink-0 rounded-full", channelDotClass(ch.id))} />
                    <span className="min-w-0 flex-1 truncate">{ch.name}</span>
                    {ch.unread && (
                      <span className="flex shrink-0 items-center">
                        <span className="size-2 rounded-full bg-primary" aria-hidden />
                        <span className="sr-only">unread</span>
                      </span>
                    )}
                    <span className="flex size-4 shrink-0 items-center justify-center">
                      {isCurrent && <Check className="size-3.5 text-primary-text" aria-hidden />}
                    </span>
                  </Menu.Item>
                );
              })}
              {channels.length > 0 && <Menu.Separator className="my-1.5 h-0" />}
              <Menu.Item onClick={openCreate} className={MENU_ITEM_CLASS}>
                <span className="flex size-4 shrink-0 items-center justify-center text-muted-foreground">
                  <Plus className="size-3.5" aria-hidden />
                </span>
                <span className="flex-1 truncate">New channel</span>
              </Menu.Item>
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.Root>

      <Menu.Root>
        <Menu.Trigger
          aria-label="Channel options"
          title="Channel options"
          className="dash-control flex size-7 shrink-0 items-center justify-center rounded-lg text-muted-foreground transition-colors hover:bg-foreground/[0.06] hover:text-foreground motion-reduce:transition-none"
        >
          <MoreHorizontal className="size-4" aria-hidden />
        </Menu.Trigger>
        <Menu.Portal>
          <Menu.Positioner side="bottom" align="end" sideOffset={4} className="z-50">
            <Menu.Popup data-command-shortcut-blocker className={cn(MENU_POPUP_CLASS, "min-w-40")}>
              <Menu.Item onClick={openEdit} className={MENU_ITEM_CLASS}>
                <Pencil className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
                <span className="flex-1 truncate">Edit</span>
              </Menu.Item>
              {!isCurrentMain && (
                <Menu.Item
                  onClick={openDelete}
                  className="flex cursor-pointer items-center gap-2.5 rounded-[9px] px-2.5 py-1.5 text-[13px] text-foreground outline-none select-none data-[highlighted]:bg-foreground/[0.06]"
                >
                  <Trash2 className="size-3.5 shrink-0 text-destructive" aria-hidden />
                  <span className="flex-1 truncate">Delete</span>
                </Menu.Item>
              )}
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.Root>

      <Dialog.Root
        open={editor !== null}
        onOpenChange={(open) => {
          if (!open) closeEditor();
        }}
      >
        <Dialog.Portal>
          <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/50" />
          <Dialog.Popup data-command-shortcut-blocker className={DIALOG_POPUP_CLASS}>
            <Dialog.Title className="text-[18px] font-semibold tracking-tight text-foreground">
              {editor?.mode === "edit" ? "Edit channel" : "New channel"}
            </Dialog.Title>
            <form noValidate onSubmit={(e) => void handleSubmit(e)} className="mt-3 flex flex-col gap-3">
              <div className="flex flex-col gap-1.5">
                <Label htmlFor={nameId} className="text-[12px]">
                  Name
                </Label>
                <input
                  id={nameId}
                  type="text"
                  value={name}
                  readOnly={editorIsMain}
                  disabled={saving}
                  maxLength={MAX_NAME_CHARS}
                  onChange={(e) => {
                    setName(e.currentTarget.value);
                    if (formError) setFormError(null);
                  }}
                  className={FIELD_CLASS}
                />
              </div>

              <div className="flex flex-col gap-1.5">
                <Label htmlFor={purposeId} className="text-[12px]">
                  What is it for? (optional)
                </Label>
                <textarea
                  id={purposeId}
                  value={purpose}
                  disabled={saving}
                  maxLength={MAX_PURPOSE_CHARS}
                  rows={3}
                  aria-describedby={purposeHintId}
                  onChange={(e) => {
                    setPurpose(e.currentTarget.value);
                    if (formError) setFormError(null);
                  }}
                  className={`${FIELD_CLASS} resize-none`}
                />
                <p id={purposeHintId} className="text-[12px] text-muted-foreground">
                  The assistant follows this in this channel only.
                </p>
              </div>

              {formError && (
                <p role="alert" className="text-[12px] text-destructive">
                  {formError}
                </p>
              )}

              <div className="flex items-center justify-end gap-2 pt-1">
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  disabled={saving}
                  onClick={closeEditor}
                >
                  Cancel
                </Button>
                <Button type="submit" size="sm" disabled={!canSave}>
                  Save
                </Button>
              </div>
            </form>
          </Dialog.Popup>
        </Dialog.Portal>
      </Dialog.Root>

      <Dialog.Root
        open={deleteTarget !== null}
        onOpenChange={(open) => {
          if (!open) closeDelete();
        }}
      >
        <Dialog.Portal>
          <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/50" />
          <Dialog.Popup data-command-shortcut-blocker className={DIALOG_POPUP_CLASS}>
            <Dialog.Title className="text-[18px] font-semibold tracking-tight text-foreground">
              {deleteTarget ? `Delete "${deleteTarget.name}"?` : "Delete channel?"}
            </Dialog.Title>
            <Dialog.Description className="mt-2 text-[13px] text-muted-foreground">
              Its messages are deleted for good. Memory, approvals and reminders stay.
            </Dialog.Description>
            {deleteError && (
              <p role="alert" className="mt-2 text-[12px] text-destructive">
                {deleteError}
              </p>
            )}
            <div className="mt-4 flex items-center justify-end gap-2">
              <Button
                type="button"
                variant="ghost"
                size="sm"
                disabled={deleting}
                onClick={closeDelete}
              >
                Cancel
              </Button>
              <Button
                type="button"
                variant="destructive"
                size="sm"
                disabled={deleting}
                onClick={() => void handleDelete()}
              >
                Delete
              </Button>
            </div>
          </Dialog.Popup>
        </Dialog.Portal>
      </Dialog.Root>
    </div>
  );
}
