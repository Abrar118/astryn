import type { Lamp } from "@/components/IndicatorLamp";
import type { AssistantStatus } from "@/lib/commands";

/** What to show when the desktop's model answers for this computer. */
export function desktopReadout(status: AssistantStatus): { lamp: Lamp; text: string; detail?: string } {
  switch (status.router) {
    case "ready":
      return { lamp: "success", text: "Using the desktop", detail: status.ourModel ?? undefined };
    case "desktopBusy":
      return { lamp: "warning", text: "Desktop busy", detail: "Your message waits its turn" };
    case "desktopOffline":
      return { lamp: "danger", text: "Desktop offline", detail: "Open Astryn on the desktop" };
    case "pairAgain":
      return { lamp: "danger", text: "Pair again", detail: "In Settings, under Assistant" };
    case "desktopOff":
      return { lamp: "warning", text: "The assistant is off on the desktop" };
    default:
      return { lamp: "off", text: "The assistant is off" };
  }
}

/** True when a message sent now would not reach the model. */
export function desktopUnreachable(status: AssistantStatus | undefined): boolean {
  return Boolean(
    status?.remote &&
      (status.router === "desktopOffline" ||
        status.router === "pairAgain" ||
        status.router === "desktopOff" ||
        status.router === "desktopBusy"),
  );
}
