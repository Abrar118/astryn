import type { MouseEvent } from "react";
import type { Task } from "@/lib/tracker";

/** What every non-list layout (table, calendar, timeline) is given: the tasks to show and how to act on one. */
export type ViewProps = {
  tasks: Task[];
  today: string;
  onOpen: (id: string) => void;
  onMenu: (e: MouseEvent, id: string) => void;
};
