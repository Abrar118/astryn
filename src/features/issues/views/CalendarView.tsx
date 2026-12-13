import { useMemo } from "react";
import { isReadOnly } from "@/lib/tracker";
import FullCalendar from "@fullcalendar/react";
import dayGridPlugin from "@fullcalendar/daygrid";
import interactionPlugin from "@fullcalendar/interaction";
import type { EventContentArg, EventDropArg, EventMountArg } from "@fullcalendar/core";
import { useUpdateTask } from "@/lib/taskQueries";
import { toDateStr } from "@/lib/dates";
import { hiddenDaysFor, useWorkdays } from "@/lib/workweek";
import { eventAccent, useReadableOn } from "@/features/calendar/eventStyle";
import type { ViewProps } from "./ViewProps";

/** A chip filled with the task's state color, text black or white for AA contrast against it. */
function ListChip({ title, color, overdue }: { title: string; color: string; overdue: boolean }) {
  const text = useReadableOn(color);
  return (
    <div
      className={`lt-chip cal-chip flex items-start gap-1.5 overflow-hidden rounded-md px-1.5 py-1 text-[12px] font-medium leading-snug${overdue ? " cal-chip-overdue" : ""}`}
      style={{ backgroundColor: color, color: text }}
    >
      <span className="line-clamp-2">
        {overdue && <span className="sr-only">Overdue: </span>}
        {title}
      </span>
    </div>
  );
}

/** The list's dated tasks on a month grid; drag a chip to reschedule. Dateless tasks stay in the other views. */
export function CalendarView(props: ViewProps) {
  const update = useUpdateTask();
  const workdays = useWorkdays();
  const hiddenDays = useMemo(() => hiddenDaysFor(workdays), [workdays]);
  const events = useMemo(
    () =>
      props.tasks
        .filter((t) => t.dueDate)
        .map((t) => {
          const { color, overdue } = eventAccent(t, "state", props.today);
          return {
            id: t.id,
            title: t.title,
            start: t.dueDate as string,
            allDay: true,
            editable: !isReadOnly(t.id),
            backgroundColor: "transparent",
            borderColor: "transparent",
            extendedProps: { color, overdue },
          };
        }),
    [props.tasks, props.today],
  );

  const renderEvent = (arg: EventContentArg) => {
    const { color, overdue } = arg.event.extendedProps as { color: string; overdue: boolean };
    return <ListChip title={arg.event.title} color={color} overdue={overdue} />;
  };

  // FullCalendar swallows React onContextMenu inside event content; listen natively.
  const onMount = (arg: EventMountArg) => {
    arg.el.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      props.onMenu(e as unknown as React.MouseEvent, arg.event.id);
    });
  };

  return (
    <div className="lt-calendar h-full p-4 pb-24">
      <FullCalendar
        plugins={[dayGridPlugin, interactionPlugin]}
        initialView="dayGridMonth"
        firstDay={0}
        hiddenDays={hiddenDays}
        now={props.today}
        editable
        height="100%"
        dayMaxEvents
        fixedWeekCount={false}
        headerToolbar={{ left: "title", center: "", right: "prev,today,next" }}
        buttonText={{ today: "Today" }}
        events={events}
        eventContent={renderEvent}
        eventDidMount={onMount}
        eventClick={(arg) => props.onOpen(arg.event.id)}
        eventDrop={(arg: EventDropArg) => {
          if (arg.event.start) update.mutate({ id: arg.event.id, patch: { dueDate: toDateStr(arg.event.start) } });
        }}
      />
    </div>
  );
}
