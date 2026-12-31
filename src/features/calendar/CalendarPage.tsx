import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type MouseEvent as ReactMouseEvent,
} from "react";
import { useSearchParams } from "react-router-dom";
import { ChevronLeft, ChevronRight } from "lucide-react";
import FullCalendar from "@fullcalendar/react";
import dayGridPlugin from "@fullcalendar/daygrid";
import timeGridPlugin from "@fullcalendar/timegrid";
import interactionPlugin from "@fullcalendar/interaction";
import type {
  DatesSetArg,
  DayHeaderContentArg,
  EventClickArg,
  EventContentArg,
  EventDropArg,
  EventMountArg,
} from "@fullcalendar/core";
import type { DropArg } from "@fullcalendar/interaction";
import { useCalendarTasks, useTasks, useUnscheduledTasks, useUpdateTask } from "@/lib/taskQueries";
import { ME, isReadOnly, type Task, type TaskFilters } from "@/lib/tracker";
import { dhakaToday, rangeFromDates, toDateStr } from "@/lib/dates";
import { DAY_LABELS, hiddenDaysFor, useWorkdays } from "@/lib/workweek";
import { useIssueMenu } from "@/features/issues/IssueContextMenu";
import { mountIssueMentionHoverCard } from "@/features/drawer/comments/IssueMentionPill";
import type { MentionTarget } from "@/features/drawer/markdownComponents";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { useGoogleCalendarSync, useGoogleEvents, useGoogleReady } from "@/lib/googleQueries";
import type { GoogleEvent } from "@/lib/commands";
import { eventAccent } from "./eventStyle";
import { GoogleEventDetail, type EventAnchor } from "./GoogleEventDetail";
import { MONTHS, dhakaWallClock, eventStartLabel, eventTimeLabel, isShortEvent, toCalendarEvent } from "./googleEvents";
import { CalendarFilters } from "./CalendarFilters";
import { isTaskShown, useHiddenTaskFilters } from "./taskFilters";
import { UnscheduledRail } from "./UnscheduledRail";

/** Always query "my tasks" in every tracker; the Filters menu hides subsets locally. */
const CALENDAR_FILTERS: TaskFilters = { assigneeId: ME };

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
 * A calendar task chip: a single-line soft bar tinted with the task's state
 * (or priority) color and prefixed with a hollow ring so tasks read distinctly
 * from events, plus the same rich issue hover-card used by editor mention
 * pills. Overdue chips carry a destructive outline (plus an sr-only label, so
 * color is not the only cue). The right-click menu is wired separately on the
 * FullCalendar element (see `eventDidMount`) because a React `onContextMenu`
 * inside FullCalendar's custom event content does not fire.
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
      className={cn("cal-bar font-medium", overdue && "cal-chip-overdue")}
      style={{ "--chip": color } as CSSProperties}
      onMouseEnter={scheduleOpen}
      onMouseLeave={close}
    >
      <span aria-hidden className="cal-task-ring" />
      <span className="min-w-0 flex-1 truncate">
        {overdue && <span className="sr-only">Overdue: </span>}
        {title}
      </span>
    </div>
  );
}

/**
 * A Google Calendar event rendered as a soft bar (all-day or multi-day in
 * month view), a dotted line (timed in month view and the overflow list), or
 * a soft block (timed in week view). Past events dim slightly.
 */
function GoogleChip({
  event,
  layout,
  past,
}: {
  event: GoogleEvent;
  layout: "bar" | "line" | "block";
  past: boolean;
}) {
  const start = eventStartLabel(event);
  const color = event.calendarColor ?? "var(--muted-foreground)";
  const style = { "--chip": color } as CSSProperties;

  if (layout === "bar") {
    return (
      <div className={cn("cal-bar", past && "cal-past")} style={style} title={event.title}>
        {start && <span className="shrink-0 tabular-nums">{start}</span>}
        <span className="min-w-0 flex-1 truncate">{event.title}</span>
      </div>
    );
  }

  if (layout === "line") {
    return (
      <div className={cn("cal-line", past && "cal-past")} style={style} title={event.title}>
        <span aria-hidden className="cal-dot" />
        {start && <span className="shrink-0 text-muted-foreground tabular-nums">{start}</span>}
        <span className="min-w-0 flex-1 truncate">{event.title}</span>
      </div>
    );
  }

  const short = isShortEvent(event);
  return (
    <div className={cn("cal-block", past && "cal-past")} style={style} title={event.title}>
      {short ? (
        <div className="truncate">
          <span className="font-medium">{event.title}</span>
          {start && <span className="tabular-nums">, {start}</span>}
        </div>
      ) : (
        <>
          <div className="truncate font-medium">{event.title}</div>
          <div className="truncate text-[11px] tabular-nums">{eventTimeLabel(event)}</div>
        </>
      )}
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
  const [colorBy, setColorBy] = useState<"state" | "priority">("state");
  const hiddenTasks = useHiddenTaskFilters();
  const [, setParams] = useSearchParams();
  const update = useUpdateTask();
  const { openMenu } = useIssueMenu();
  const workdays = useWorkdays();
  const hiddenDays = useMemo(() => hiddenDaysFor(workdays), [workdays]);

  const { data: scheduled } = useCalendarTasks(range, CALENDAR_FILTERS);
  const { data: unscheduled } = useUnscheduledTasks(CALENDAR_FILTERS);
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
  const visibleScheduled = useMemo(
    () => (scheduled ?? []).filter((t) => isTaskShown(t, hiddenTasks)),
    [scheduled, hiddenTasks],
  );
  const visibleUnscheduled = useMemo(
    () => (unscheduled ?? []).filter((t) => isTaskShown(t, hiddenTasks)),
    [unscheduled, hiddenTasks],
  );

  const events = useMemo(
    () => [
      ...googleInputs,
      ...visibleScheduled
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
    [googleInputs, visibleScheduled, colorBy, today],
  );

  const renderDayHeader = (arg: DayHeaderContentArg) => {
    const day = DAY_LABELS[arg.date.getDay()];
    if (arg.view.type !== "timeGridWeek") return day;
    return (
      <div className="cal-head">
        <span className="cal-head-day">{day}</span>
        <span className="cal-head-num" data-today={arg.isToday ? "true" : undefined}>
          {`${MONTHS[arg.date.getMonth()]} ${arg.date.getDate()}`}
        </span>
      </div>
    );
  };

  // Soft bar, dotted line, or week block; task bars carry the shared hover-card.
  // (Right-click is wired via eventDidMount below.)
  const renderEvent = (arg: EventContentArg) => {
    const google = arg.event.extendedProps.google as GoogleEvent | undefined;
    if (google) {
      const layout = google.allDay
        ? "bar"
        : arg.view.type === "timeGridWeek"
          ? "block"
          : google.startDay !== google.endDay
            ? "bar"
            : "line";
      return <GoogleChip event={google} layout={layout} past={arg.isPast} />;
    }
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
      <header className="px-4 pt-5 pb-3">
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
          <CalendarFilters colorBy={colorBy} onColorBy={setColorBy} />
          <div role="group" aria-label="Calendar view" className="face-segment ml-auto">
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
            slotLabelFormat={{ hour: "2-digit", minute: "2-digit", hour12: false }}
            scrollTime="08:00:00"
            dayHeaderContent={renderDayHeader}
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
          issues={visibleUnscheduled}
          onOpen={(id) => setParams({ issue: id })}
          onContextMenu={(e, id) => openMenu(e, id)}
          onCollapseChange={handleRailLayout}
        />
      </div>
      {detail && <GoogleEventDetail anchor={detail} showAccount={calendarAccounts.length > 1} onClose={closeDetail} />}
    </div>
  );
}
