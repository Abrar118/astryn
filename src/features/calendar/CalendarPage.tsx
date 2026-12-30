import { useCallback, useEffect, useMemo, useRef, useState, type MouseEvent as ReactMouseEvent } from "react";
import { useSearchParams } from "react-router-dom";
import { ChevronLeft, ChevronRight } from "lucide-react";
import FullCalendar from "@fullcalendar/react";
import dayGridPlugin from "@fullcalendar/daygrid";
import timeGridPlugin from "@fullcalendar/timegrid";
import interactionPlugin from "@fullcalendar/interaction";
import type { DatesSetArg, EventClickArg, EventContentArg, EventDropArg, EventMountArg } from "@fullcalendar/core";
import type { DropArg } from "@fullcalendar/interaction";
import { useCalendarTasks, useTasks, useUnscheduledTasks, useUpdateTask } from "@/lib/taskQueries";
import { ME, isReadOnly, type Task, type TaskFilters } from "@/lib/tracker";
import { dhakaToday, rangeFromDates, toDateStr } from "@/lib/dates";
import { hiddenDaysFor, useWorkdays } from "@/lib/workweek";
import { useIssueMenu } from "@/features/issues/IssueContextMenu";
import { mountIssueMentionHoverCard } from "@/features/drawer/comments/IssueMentionPill";
import type { MentionTarget } from "@/features/drawer/markdownComponents";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { useGoogleCalendarSync, useGoogleEvents, useGoogleReady } from "@/lib/googleQueries";
import type { GoogleEvent } from "@/lib/commands";
import { eventAccent, useReadableOn } from "./eventStyle";
import { GoogleEventDetail, type EventAnchor } from "./GoogleEventDetail";
import { dhakaWallClock, eventStartLabel, toCalendarEvent } from "./googleEvents";
import { FilterBar } from "./FilterBar";
import { UnscheduledRail } from "./UnscheduledRail";

/** FullCalendar's clock: now as an Asia/Dhaka wall time, so "today" and the now-line follow the product zone. */
const dhakaNow = () => dhakaWallClock(new Date().toISOString());

// Native contextmenu handlers per FullCalendar event element (for cleanup).
const ctxHandlers = new WeakMap<HTMLElement, (e: MouseEvent) => void>();

/** Build the shared hover-card payload from a cached task. */
function toMentionTarget(i: Task): MentionTarget {
  return {
    identifier: i.identifier,
    title: i.title,
    stateType: i.stateType,
    stateColor: i.stateColor,
    stateName: i.stateName,
    projectName: i.projectName,
    priority: i.priority,
    assigneeName: i.assigneeName,
  };
}

/**
 * A calendar event chip filled with the task's state (or priority) color, its
 * text black or white for AA contrast against that fill, plus the same rich
 * issue hover-card used by editor mention pills. Overdue chips carry a
 * destructive ring (plus an sr-only label, so color is not the only cue).
 * The right-click menu is wired
 * separately on the FullCalendar element (see `eventDidMount`) because a React
 * `onContextMenu` inside FullCalendar's custom event content does not fire.
 */
function CalendarChip({
  title,
  color,
  overdue,
  target,
}: {
  title: string;
  color: string;
  overdue: boolean;
  target: MentionTarget | null;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const openTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const cleanup = useRef<(() => void) | null>(null);
  const text = useReadableOn(color);

  const close = () => {
    if (openTimer.current) {
      clearTimeout(openTimer.current);
      openTimer.current = null;
    }
    cleanup.current?.();
    cleanup.current = null;
  };

  const scheduleOpen = () => {
    if (!target || openTimer.current || cleanup.current) return;
    openTimer.current = setTimeout(() => {
      openTimer.current = null;
      if (ref.current) cleanup.current = mountIssueMentionHoverCard(target, ref.current.getBoundingClientRect());
    }, 150);
  };

  useEffect(() => close, []); // tear down the card/timer if the chip unmounts (e.g. month change)

  return (
    <div
      ref={ref}
      className={cn(
        "cal-chip flex items-start gap-1.5 overflow-hidden rounded-md px-1.5 py-1 text-[12px] font-medium leading-[1.35]",
        overdue && "cal-chip-overdue",
      )}
      style={{ backgroundColor: color, color: text }}
      onMouseEnter={scheduleOpen}
      onMouseLeave={close}
    >
      <span className="line-clamp-2">
        {overdue && <span className="sr-only">Overdue: </span>}
        {title}
      </span>
    </div>
  );
}

/**
 * A Google Calendar event: filled with the calendar's colour, time first so it
 * reads as an appointment rather than a task chip.
 */
function GoogleChip({ event }: { event: GoogleEvent }) {
  const start = eventStartLabel(event);
  const fill = event.calendarColor ?? "var(--muted-foreground)";
  const text = useReadableOn(fill);
  return (
    <div
      className="cal-chip flex h-full items-start gap-1.5 overflow-hidden rounded-md px-1.5 py-0.5 text-[12px] leading-[1.35]"
      style={{ backgroundColor: fill, color: text }}
    >
      {start && <span className="shrink-0 tabular-nums">{start}</span>}
      <span className="line-clamp-2 min-w-0">{event.title}</span>
    </div>
  );
}

type CalendarView = "dayGridMonth" | "timeGridWeek";

const VIEWS: { value: CalendarView; label: string }[] = [
  { value: "dayGridMonth", label: "Month" },
  { value: "timeGridWeek", label: "Week" },
];

function currentDhakaMonth(today: string) {
  const [y, m] = today.split("-").map(Number);
  const start = `${y}-${String(m).padStart(2, "0")}-01`;
  const ny = m === 12 ? y + 1 : y;
  const nm = m === 12 ? 1 : m + 1;
  const end = `${ny}-${String(nm).padStart(2, "0")}-01`;
  return { start, end };
}

export function CalendarPage() {
  const today = dhakaToday();
  const [range, setRange] = useState(() => currentDhakaMonth(today));
  // The header is ours (FullCalendar's toolbar is off); datesSet keeps it in step.
  const [view, setView] = useState<{ title: string; type: CalendarView; showsToday: boolean }>({
    title: "",
    type: "dayGridMonth",
    showsToday: true,
  });
  // Defaults to "my tasks" in every tracker; undefined assignee means "All assignees".
  const [filters, setFilters] = useState<TaskFilters>({ assigneeId: ME });
  const [colorBy, setColorBy] = useState<"state" | "priority">("state");
  const [, setParams] = useSearchParams();
  const update = useUpdateTask();
  const { openMenu } = useIssueMenu();
  const workdays = useWorkdays();
  const hiddenDays = useMemo(() => hiddenDaysFor(workdays), [workdays]);

  const { data: scheduled } = useCalendarTasks(range, filters);
  const { data: unscheduled } = useUnscheduledTasks(filters);
  const { data: allIssues } = useTasks({});
  useGoogleCalendarSync();
  const { accounts: calendarAccounts } = useGoogleReady("google-calendar");
  const { data: googleEvents } = useGoogleEvents(range);
  const [detail, setDetail] = useState<EventAnchor | null>(null);
  const closeDetail = useCallback(() => setDetail(null), []);

  // FullCalendar caches its size and only re-measures on window resize, so it
  // won't reclaim space when the unscheduled rail collapses. Nudge it directly.
  const calendarRef = useRef<FullCalendar>(null);
  const handleRailLayout = useCallback(() => {
    calendarRef.current?.getApi().updateSize();
  }, []);

  // Cached full issues power the hover-card (calendar/unscheduled shapes lack
  // assignee/project/state names).
  const issuesById = useMemo(() => new Map((allIssues ?? []).map((i) => [i.id, i])), [allIssues]);

  const googleInputs = useMemo(() => (googleEvents ?? []).map(toCalendarEvent), [googleEvents]);

  const events = useMemo(
    () => [
      ...googleInputs,
      ...(scheduled ?? [])
        .filter((i) => i.dueDate)
        .map((i) => {
          const { color, overdue } = eventAccent(i, colorBy, today);
          return {
            id: i.id,
            title: i.title,
            start: i.dueDate as string,
            allDay: true,
            // Read-only trackers (Jira) show on the calendar but never drag.
            editable: !isReadOnly(i.id),
            // Rendered entirely by renderEvent; keep FC's own chrome invisible.
            backgroundColor: "transparent",
            borderColor: "transparent",
            extendedProps: { identifier: i.identifier, color, overdue },
          };
        }),
    ],
    [googleInputs, scheduled, colorBy, today],
  );

  // Matte lamp chip with the shared issue hover-card. (Right-click is wired via
  // eventDidMount below.)
  const renderEvent = (arg: EventContentArg) => {
    const google = arg.event.extendedProps.google as GoogleEvent | undefined;
    if (google) return <GoogleChip event={google} />;
    const { color, overdue } = arg.event.extendedProps as { color: string; overdue: boolean };
    const issue = issuesById.get(arg.event.id);
    return (
      <CalendarChip
        title={arg.event.title}
        color={color}
        overdue={overdue}
        target={issue ? toMentionTarget(issue) : null}
      />
    );
  };

  // FullCalendar swallows React onContextMenu on custom event content, so attach
  // a native contextmenu listener directly on each rendered event element.
  const onEventDidMount = (arg: EventMountArg) => {
    if (arg.event.extendedProps.google) return; // read-only: no task menu
    const handler = (e: MouseEvent) => {
      e.preventDefault();
      openMenu(e as unknown as ReactMouseEvent, arg.event.id);
    };
    arg.el.addEventListener("contextmenu", handler);
    ctxHandlers.set(arg.el, handler);
  };
  const onEventWillUnmount = (arg: EventMountArg) => {
    const handler = ctxHandlers.get(arg.el);
    if (handler) {
      arg.el.removeEventListener("contextmenu", handler);
      ctxHandlers.delete(arg.el);
    }
  };

  const api = () => calendarRef.current?.getApi();
  const unit = view.type === "dayGridMonth" ? "month" : "week";

  return (
    <div className="calendar-surface flex h-full flex-col">
      <header className="border-b border-border px-4 pt-5 pb-3">
        <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
          <h1 className="min-w-0 text-[20px] font-semibold tracking-tight text-foreground tabular-nums">
            {view.title}
          </h1>
          <div className="flex items-center gap-0.5">
            <Button variant="ghost" size="icon-sm" aria-label={`Previous ${unit}`} title={`Previous ${unit}`} onClick={() => api()?.prev()}>
              <ChevronLeft />
            </Button>
            <Button variant="outline" size="sm" disabled={view.showsToday} onClick={() => api()?.today()}>
              Today
            </Button>
            <Button variant="ghost" size="icon-sm" aria-label={`Next ${unit}`} title={`Next ${unit}`} onClick={() => api()?.next()}>
              <ChevronRight />
            </Button>
          </div>
          <FilterBar filters={filters} colorBy={colorBy} onFilters={setFilters} onColorBy={setColorBy} />
          <div role="group" aria-label="Calendar view" className="face-segment">
            {VIEWS.map((v) => (
              <button
                key={v.value}
                type="button"
                aria-pressed={view.type === v.value}
                onClick={() => api()?.changeView(v.value)}
                className="face-segment-item"
              >
                {v.label}
              </button>
            ))}
          </div>
        </div>
      </header>
      <div className="flex min-h-0 flex-1">
        <div className="min-h-0 min-w-0 flex-1">
          <FullCalendar
            ref={calendarRef}
            plugins={[dayGridPlugin, timeGridPlugin, interactionPlugin]}
            initialView="dayGridMonth"
            firstDay={0}
            hiddenDays={hiddenDays}
            now={dhakaNow}
            nowIndicator
            editable={true}
            droppable={true}
            height="100%"
            dayMaxEvents={true}
            fixedWeekCount={false}
            headerToolbar={false}
            events={events}
            eventContent={renderEvent}
            eventDidMount={onEventDidMount}
            eventWillUnmount={onEventWillUnmount}
            datesSet={(arg: DatesSetArg) => {
              setRange(rangeFromDates(arg.start, arg.end));
              setView({
                title: arg.view.title,
                type: arg.view.type as CalendarView,
                showsToday: today >= toDateStr(arg.view.currentStart) && today < toDateStr(arg.view.currentEnd),
              });
            }}
            eventClick={(arg: EventClickArg) => {
              const google = arg.event.extendedProps.google as GoogleEvent | undefined;
              if (google) setDetail({ event: google, rect: arg.el.getBoundingClientRect() });
              else setParams({ issue: arg.event.id });
            }}
            eventDrop={(arg: EventDropArg) => {
              if (!arg.event.start) return;
              update.mutate({ id: arg.event.id, patch: { dueDate: toDateStr(arg.event.start) } });
            }}
            drop={(arg: DropArg) => {
              const id = arg.draggedEl.getAttribute("data-id");
              if (id && !isReadOnly(id)) update.mutate({ id, patch: { dueDate: toDateStr(arg.date) } });
            }}
          />
        </div>
        <UnscheduledRail
          issues={unscheduled ?? []}
          onOpen={(id) => setParams({ issue: id })}
          onContextMenu={(e, id) => openMenu(e, id)}
          onCollapseChange={handleRailLayout}
        />
      </div>
      {detail && <GoogleEventDetail anchor={detail} showAccount={calendarAccounts.length > 1} onClose={closeDetail} />}
    </div>
  );
}
