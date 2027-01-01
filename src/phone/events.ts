import type { ChatEvent } from "../lib/chatActivity";

export const DHAKA_TZ = "Asia/Dhaka";

export const RECONNECT_MS = 5_000;

export interface EventSourceLike {
  readonly readyState?: number;
  onopen: ((event: Event) => void) | null;
  onerror: ((event: Event) => void) | null;
  addEventListener(type: string, listener: EventListener): void;
  removeEventListener(type: string, listener: EventListener): void;
  close(): void;
}

export type EventSourceConstructor = new (url: string) => EventSourceLike;

export interface PhoneEventHandlers {
  onChatText?: (channelId: number, delta: string) => void;
  onChatActivity?: (channelId: number, event: ChatEvent) => void;
  onChatDone?: (channelId: number) => void;
  onChatError?: (channelId: number, error: string) => void;
  onApprovals?: () => void;
  onBrief?: () => void;
  onNews?: () => void;
  onResync?: () => void;
  onReopen?: () => void;
  /** The browser stopped retrying: the PC refused the stream or restarts. */
  onGaveUp?: () => void;
  onConnectionChange?: (connected: boolean) => void;
}

export interface ConnectPhoneEventsOptions {
  url?: string;
  EventSourceCtor?: EventSourceConstructor;
  doc?: Document;
}

function parseJson(raw: unknown): Record<string, unknown> | null {
  if (typeof raw !== "string") {
    return null;
  }
  try {
    const parsed: unknown = JSON.parse(raw);
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
      return parsed as Record<string, unknown>;
    }
  } catch {
    // Ignore malformed SSE payloads.
  }
  return null;
}

export function connectPhoneEvents(
  handlers: PhoneEventHandlers,
  options: ConnectPhoneEventsOptions = {},
): () => void {
  const url = options.url ?? "/api/events";
  const doc = options.doc ?? document;
  const Ctor =
    options.EventSourceCtor ??
    (typeof EventSource !== "undefined" ? (EventSource as unknown as EventSourceConstructor) : undefined);

  if (!Ctor) {
    return () => {};
  }

  let source: EventSourceLike | null = null;
  let disposed = false;
  let needsReload = false;
  let hadError = false;
  let retryTimer: ReturnType<typeof setTimeout> | null = null;

  const closeSource = () => {
    if (retryTimer !== null) {
      clearTimeout(retryTimer);
      retryTimer = null;
    }
    if (source) {
      source.onopen = null;
      source.onerror = null;
      source.close();
      source = null;
    }
    handlers.onConnectionChange?.(false);
  };

  const openSource = () => {
    if (disposed || source) {
      return;
    }
    const es = new Ctor(url);
    source = es;

    es.onopen = () => {
      if (disposed || source !== es) {
        return;
      }
      handlers.onConnectionChange?.(true);
      if (hadError) {
        hadError = false;
        handlers.onReopen?.();
      }
    };

    es.onerror = () => {
      if (disposed || source !== es) {
        return;
      }
      hadError = true;
      handlers.onConnectionChange?.(false);
      // The browser only retries dropped streams. After an HTTP error (PC restarting) it gives up.
      if (es.readyState === 2) {
        closeSource();
        handlers.onGaveUp?.();
        retryTimer = setTimeout(() => {
          retryTimer = null;
          openSource();
        }, RECONNECT_MS);
      }
    };

    es.addEventListener("chat-text", (event) => {
      if (disposed || source !== es) {
        return;
      }
      const data = parseJson((event as MessageEvent<unknown>).data);
      if (data && typeof data.channelId === "number" && typeof data.delta === "string") {
        handlers.onChatText?.(data.channelId, data.delta);
      }
    });

    es.addEventListener("chat-activity", (event) => {
      if (disposed || source !== es) {
        return;
      }
      const data = parseJson((event as MessageEvent<unknown>).data);
      if (data && typeof data.channelId === "number" && data.event && typeof data.event === "object") {
        handlers.onChatActivity?.(data.channelId, data.event as ChatEvent);
      }
    });

    es.addEventListener("chat-done", (event) => {
      if (disposed || source !== es) {
        return;
      }
      const data = parseJson((event as MessageEvent<unknown>).data);
      if (data && typeof data.channelId === "number") {
        handlers.onChatDone?.(data.channelId);
      }
    });

    es.addEventListener("chat-error", (event) => {
      if (disposed || source !== es) {
        return;
      }
      const data = parseJson((event as MessageEvent<unknown>).data);
      if (data && typeof data.channelId === "number" && typeof data.error === "string") {
        handlers.onChatError?.(data.channelId, data.error);
      }
    });

    es.addEventListener("approvals", () => {
      if (disposed || source !== es) {
        return;
      }
      handlers.onApprovals?.();
    });

    es.addEventListener("brief", () => {
      if (disposed || source !== es) {
        return;
      }
      handlers.onBrief?.();
    });

    es.addEventListener("news", () => {
      if (disposed || source !== es) {
        return;
      }
      handlers.onNews?.();
    });

    es.addEventListener("resync", () => {
      if (disposed || source !== es) {
        return;
      }
      handlers.onResync?.();
    });
  };

  const handleVisibility = () => {
    if (disposed) {
      return;
    }
    if (doc.visibilityState === "hidden") {
      needsReload = true;
      closeSource();
    } else {
      const shouldReload = needsReload;
      needsReload = false;
      // Reload again once connected: an event sent while connecting would be missed.
      hadError = shouldReload;
      openSource();
      if (shouldReload) {
        handlers.onReopen?.();
      }
    }
  };

  doc.addEventListener("visibilitychange", handleVisibility);

  if (doc.visibilityState === "hidden") {
    needsReload = true;
  } else {
    openSource();
  }

  return () => {
    disposed = true;
    doc.removeEventListener("visibilitychange", handleVisibility);
    closeSource();
  };
}

function getParts(
  date: Date,
  options: Intl.DateTimeFormatOptions,
): Partial<Record<Intl.DateTimeFormatPartTypes, string>> {
  const formatter = new Intl.DateTimeFormat("en-GB", {
    timeZone: DHAKA_TZ,
    ...options,
  });
  const out: Partial<Record<Intl.DateTimeFormatPartTypes, string>> = {};
  for (const part of formatter.formatToParts(date)) {
    out[part.type] = part.value;
  }
  return out;
}

function parseDate(iso: string | null | undefined): Date | null {
  if (!iso) {
    return null;
  }
  const ms = Date.parse(iso);
  if (Number.isNaN(ms)) {
    return null;
  }
  return new Date(ms);
}

/** Returns "YYYY-MM-DD" in Asia/Dhaka. */
export function dhakaDayKey(iso: string | Date | null | undefined): string {
  const date = iso instanceof Date ? iso : parseDate(iso);
  if (!date) {
    return "";
  }
  const parts = getParts(date, { year: "numeric", month: "2-digit", day: "2-digit" });
  return `${parts.year ?? "0000"}-${parts.month ?? "00"}-${parts.day ?? "00"}`;
}

/** Returns dates formatted as "30 Dec" in Asia/Dhaka. */
export function formatDhakaDate(iso: string | null | undefined): string {
  const date = parseDate(iso);
  if (!date) {
    return "";
  }
  const parts = getParts(date, { day: "numeric", month: "short" });
  const day = parts.day ?? "";
  const month = (parts.month ?? "").replace(/\.$/, "");
  return `${day} ${month}`.trim();
}

/** Returns 24-hour time formatted as "09:12" in Asia/Dhaka. */
export function formatDhakaTime(iso: string | null | undefined): string {
  const date = parseDate(iso);
  if (!date) {
    return "";
  }
  const parts = getParts(date, { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
  const rawHour = parts.hour ?? "00";
  const hour = rawHour === "24" ? "00" : rawHour;
  return `${hour}:${parts.minute ?? "00"}`;
}

/** Returns "30 Dec 09:12" in Asia/Dhaka. */
export function formatDhakaDateTime(iso: string | null | undefined): string {
  const date = formatDhakaDate(iso);
  const time = formatDhakaTime(iso);
  if (!date || !time) {
    return date || time;
  }
  return `${date} ${time}`;
}

/** Returns "Wednesday, 30 Dec" in Asia/Dhaka for the Today header. */
export function formatDhakaHeaderDate(now: Date = new Date()): string {
  const parts = getParts(now, { weekday: "long", day: "numeric", month: "short" });
  const weekday = parts.weekday ?? "";
  const day = parts.day ?? "";
  const month = (parts.month ?? "").replace(/\.$/, "");
  return `${weekday}, ${day} ${month}`.trim();
}

/** Returns "Today", "Yesterday", or "30 Dec" in Asia/Dhaka. */
export function formatDhakaDayLabel(iso: string | null | undefined, now: Date = new Date()): string {
  const key = dhakaDayKey(iso);
  if (!key) {
    return "";
  }
  if (key === dhakaDayKey(now)) {
    return "Today";
  }
  const yesterday = new Date(now.getTime() - 24 * 60 * 60 * 1000);
  if (key === dhakaDayKey(yesterday)) {
    return "Yesterday";
  }
  return formatDhakaDate(iso);
}

/** Returns time for today, "Yesterday", or "30 Dec" in Asia/Dhaka. */
export function formatDhakaListTime(iso: string | null | undefined, now: Date = new Date()): string {
  const key = dhakaDayKey(iso);
  if (!key) {
    return "";
  }
  if (key === dhakaDayKey(now)) {
    return formatDhakaTime(iso);
  }
  const yesterday = new Date(now.getTime() - 24 * 60 * 60 * 1000);
  if (key === dhakaDayKey(yesterday)) {
    return "Yesterday";
  }
  return formatDhakaDate(iso);
}
