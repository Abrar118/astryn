// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  RECONNECT_MS,
  connectPhoneEvents,
  formatDhakaDate,
  formatDhakaDateTime,
  formatDhakaTime,
  type EventSourceLike,
} from "./events";

class FakeEventSource implements EventSourceLike {
  static instances: FakeEventSource[] = [];

  readonly url: string;
  closed = false;
  readyState = 1;
  onopen: ((event: Event) => void) | null = null;
  onerror: ((event: Event) => void) | null = null;
  private listeners = new Map<string, Set<EventListener>>();

  constructor(url: string) {
    this.url = url;
    FakeEventSource.instances.push(this);
  }

  addEventListener(type: string, listener: EventListener): void {
    let set = this.listeners.get(type);
    if (!set) {
      set = new Set();
      this.listeners.set(type, set);
    }
    set.add(listener);
  }

  removeEventListener(type: string, listener: EventListener): void {
    this.listeners.get(type)?.delete(listener);
  }

  emit(type: string, data?: string): void {
    const event =
      data !== undefined ? new MessageEvent(type, { data }) : new Event(type);
    for (const listener of this.listeners.get(type) ?? []) {
      listener(event);
    }
  }

  triggerOpen(): void {
    this.onopen?.(new Event("open"));
  }

  triggerError(): void {
    this.onerror?.(new Event("error"));
  }

  close(): void {
    this.closed = true;
  }
}

function setVisibility(state: DocumentVisibilityState): void {
  Object.defineProperty(document, "visibilityState", {
    configurable: true,
    value: state,
  });
  document.dispatchEvent(new Event("visibilitychange"));
}

describe("phone events", () => {
  afterEach(() => {
    FakeEventSource.instances = [];
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      value: "visible",
    });
  });

  it("opens one EventSource on /api/events, closes on hidden, reopens on visible and reloads", () => {
    const onReopen = vi.fn();
    const onResync = vi.fn();
    const onChatText = vi.fn();
    const onChatActivity = vi.fn();
    const onChatDone = vi.fn();
    const onChatError = vi.fn();
    const onApprovals = vi.fn();
    const onNews = vi.fn();
    const onConnectionChange = vi.fn();

    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      value: "visible",
    });

    const dispose = connectPhoneEvents(
      {
        onReopen,
        onResync,
        onChatText,
        onChatActivity,
        onChatDone,
        onChatError,
        onApprovals,
        onNews,
        onConnectionChange,
      },
      { EventSourceCtor: FakeEventSource },
    );

    expect(FakeEventSource.instances).toHaveLength(1);
    const first = FakeEventSource.instances[0];
    expect(first.url).toBe("/api/events");

    first.triggerOpen();
    expect(onConnectionChange).toHaveBeenLastCalledWith(true);
    expect(onReopen).not.toHaveBeenCalled();

    first.emit("chat-text", JSON.stringify({ channelId: 3, delta: "hi " }));
    first.emit("chat-activity", JSON.stringify({ channelId: 3, event: { type: "thinking", delta: "hm" } }));
    first.emit("chat-activity", JSON.stringify({ channelId: 3 }));
    first.emit("chat-done", JSON.stringify({ channelId: 3 }));
    first.emit("chat-error", JSON.stringify({ channelId: 4, error: "Stopped." }));
    first.emit("approvals", "{}");
    first.emit("news", "{}");
    first.emit("resync", "{}");

    expect(onChatText).toHaveBeenCalledWith(3, "hi ");
    expect(onChatActivity).toHaveBeenCalledTimes(1);
    expect(onChatActivity).toHaveBeenCalledWith(3, { type: "thinking", delta: "hm" });
    expect(onChatDone).toHaveBeenCalledWith(3);
    expect(onChatError).toHaveBeenCalledWith(4, "Stopped.");
    expect(onApprovals).toHaveBeenCalledTimes(1);
    expect(onNews).toHaveBeenCalledTimes(1);
    expect(onResync).toHaveBeenCalledTimes(1);

    setVisibility("hidden");
    expect(first.closed).toBe(true);
    expect(onConnectionChange).toHaveBeenLastCalledWith(false);

    setVisibility("visible");
    expect(FakeEventSource.instances).toHaveLength(2);
    const second = FakeEventSource.instances[1];
    expect(second.url).toBe("/api/events");
    expect(onReopen).toHaveBeenCalledTimes(1);

    second.triggerError();
    second.triggerOpen();
    expect(onReopen).toHaveBeenCalledTimes(2);

    dispose();
    expect(second.closed).toBe(true);
  });

  it("opens a new stream when the browser gave up, but not while hidden", () => {
    vi.useFakeTimers();
    const onReopen = vi.fn();
    const stop = connectPhoneEvents({ onReopen }, { EventSourceCtor: FakeEventSource });
    FakeEventSource.instances[0].readyState = 2;
    FakeEventSource.instances[0].triggerError();
    vi.advanceTimersByTime(RECONNECT_MS);
    expect(FakeEventSource.instances).toHaveLength(2);
    FakeEventSource.instances[1].triggerOpen();
    expect(onReopen).toHaveBeenCalledTimes(1);

    FakeEventSource.instances[1].readyState = 2;
    FakeEventSource.instances[1].triggerError();
    setVisibility("hidden");
    vi.advanceTimersByTime(RECONNECT_MS * 2);
    expect(FakeEventSource.instances).toHaveLength(2);
    stop();
    vi.useRealTimers();
  });

  it("formats dates as '30 Dec' and times in Asia/Dhaka", () => {
    // 2026-12-30T03:12:00Z is 2026-12-30 09:12 in Asia/Dhaka (UTC+6).
    const iso = "2026-12-30T03:12:00Z";
    expect(formatDhakaDate(iso)).toBe("30 Dec");
    expect(formatDhakaTime(iso)).toBe("09:12");
    expect(formatDhakaDateTime(iso)).toBe("30 Dec 09:12");

    // 2026-12-29T20:05:00Z rolls over to 30 Dec 02:05 in Asia/Dhaka.
    const lateUtc = "2026-12-29T20:05:00Z";
    expect(formatDhakaDate(lateUtc)).toBe("30 Dec");
    expect(formatDhakaTime(lateUtc)).toBe("02:05");
  });
});
