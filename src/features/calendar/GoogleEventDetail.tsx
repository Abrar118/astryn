import { useEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { openUrl } from "@tauri-apps/plugin-opener";
import { MapPin, Users, Video, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { GoogleEvent } from "@/lib/commands";
import { eventTimeLabel } from "./googleEvents";

export type EventAnchor = { event: GoogleEvent; rect: { top: number; bottom: number; left: number; right: number } };

const WIDTH = 320;

/**
 * A small read-only detail panel for a Google Calendar event, anchored to the
 * chip that opened it. Closes on Escape or an outside click.
 */
export function GoogleEventDetail({
  anchor,
  showAccount = false,
  onClose,
}: {
  anchor: EventAnchor;
  showAccount?: boolean;
  onClose: () => void;
}) {
  const { event: e, rect } = anchor;
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    ref.current?.focus();
    const onDoc = (ev: MouseEvent) => {
      if (!ref.current?.contains(ev.target as Node)) onClose();
    };
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key === "Escape") {
        ev.stopPropagation();
        onClose();
      }
    };
    document.addEventListener("mousedown", onDoc);
    document.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("mousedown", onDoc);
      document.removeEventListener("keydown", onKey, true);
    };
  }, [onClose]);

  const left = Math.max(8, Math.min(rect.left, window.innerWidth - WIDTH - 8));
  const flipUp = rect.bottom > window.innerHeight - 360;
  const style: React.CSSProperties = {
    position: "fixed",
    left,
    width: WIDTH,
    zIndex: 60,
    ...(flipUp ? { bottom: window.innerHeight - rect.top + 4 } : { top: rect.bottom + 4 }),
  };

  return createPortal(
    <div
      ref={ref}
      role="dialog"
      aria-label={`Event: ${e.title}`}
      tabIndex={-1}
      style={style}
      className="flex max-h-[24rem] flex-col gap-2.5 overflow-y-auto rounded-lg border border-border bg-popover p-3 text-[13px] text-foreground shadow-[0_4px_16px_var(--overlay-shadow)] outline-none"
    >
      <div className="flex items-start gap-2">
        <span
          aria-hidden
          className="mt-1.5 size-2.5 shrink-0 rounded-full"
          style={{ backgroundColor: e.calendarColor ?? "var(--muted-foreground)" }}
        />
        <div className="min-w-0 flex-1">
          <h2 className="text-[14px] leading-snug font-semibold break-words">{e.title}</h2>
          <p className="text-muted-foreground tabular-nums">
            {eventTimeLabel(e)}
            {!e.allDay && " · Dhaka time"}
          </p>
          <p className="truncate text-[12px] text-muted-foreground">
            {e.calendarName}
            {showAccount && e.accountEmail && e.accountEmail !== e.calendarName ? ` · ${e.accountEmail}` : ""}
          </p>
        </div>
        <Button type="button" variant="ghost" size="icon-sm" aria-label="Close" onClick={onClose}>
          <X />
        </Button>
      </div>
      {e.location && (
        <p className="flex items-start gap-2 text-muted-foreground">
          <MapPin aria-hidden className="mt-0.5 size-3.5 shrink-0" />
          <span className="break-words">{e.location}</span>
        </p>
      )}
      {e.attendeeCount > 0 && (
        <p className="flex items-center gap-2 text-muted-foreground">
          <Users aria-hidden className="size-3.5 shrink-0" />
          {e.attendeeCount} {e.attendeeCount === 1 ? "attendee" : "attendees"}
        </p>
      )}
      {e.description && <p className="max-h-32 overflow-y-auto whitespace-pre-wrap break-words text-muted-foreground">{e.description}</p>}
      <div className="flex flex-wrap gap-2">
        {e.meetLink && (
          <Button type="button" size="sm" onClick={() => void openUrl(e.meetLink!)}>
            <Video /> Join meeting
          </Button>
        )}
        {e.htmlLink && (
          <Button type="button" variant="outline" size="sm" onClick={() => void openUrl(e.htmlLink!)}>
            Open in Google Calendar
          </Button>
        )}
      </div>
    </div>,
    document.body,
  );
}
