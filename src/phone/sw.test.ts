import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { describe, expect, it, vi } from "vitest";

interface SwEvent {
  waitUntil: (promise: Promise<unknown>) => void;
  respondWith?: (promise: Promise<Response>) => void;
  request?: { method: string; url: string; mode?: string };
  data?: { text: () => string; json: () => unknown };
  notification?: { close: () => void };
}

type Listener = (event: SwEvent) => void;

function loadServiceWorker() {
  const listeners = new Map<string, Listener>();
  const store = new Map<string, Response>();
  const caches = {
    open: vi.fn(async () => ({
      addAll: vi.fn(async () => undefined),
      put: vi.fn(async (key: string | Request, value: Response) => {
        store.set(typeof key === "string" ? key : key.url, value);
      }),
    })),
    keys: vi.fn(async () => ["astryn-phone-v0", "astryn-phone-v1", "old-cache"]),
    delete: vi.fn(async () => true),
    match: vi.fn(async (key: string | Request) => store.get(typeof key === "string" ? key : key.url)),
  };

  const showNotification = vi.fn(async () => undefined);
  const matchAll = vi.fn(async () => [] as Array<{ url: string; focus: () => Promise<void>; navigate?: (url: string) => Promise<unknown> }>);
  const openWindow = vi.fn(async () => null);
  const fetchSpy = vi.fn(async () => new Response("ok", { status: 200 }));

  const selfObj = {
    location: { origin: "https://pc.tail1234.ts.net" },
    skipWaiting: vi.fn(async () => undefined),
    clients: {
      claim: vi.fn(async () => undefined),
      matchAll,
      openWindow,
    },
    registration: { showNotification },
    addEventListener: (type: string, fn: Listener) => {
      listeners.set(type, fn);
    },
  };

  const swPath = path.resolve(process.cwd(), "public/sw.js");
  const code = fs.readFileSync(swPath, "utf8");
  vm.runInNewContext(code, {
    self: selfObj,
    caches,
    URL,
    fetch: fetchSpy,
    Promise,
  });

  return { listeners, caches, showNotification, matchAll, openWindow, fetchSpy, store };
}

describe("public/sw.js", () => {
  it("never caches or answers /api requests", () => {
    const { listeners, caches, fetchSpy } = loadServiceWorker();
    const onFetch = listeners.get("fetch");
    expect(onFetch).toBeDefined();

    for (const url of [
      "https://pc.tail1234.ts.net/api",
      "https://pc.tail1234.ts.net/api/state",
      "https://pc.tail1234.ts.net/api/events",
      "https://pc.tail1234.ts.net/api/approvals",
    ]) {
      const respondWith = vi.fn();
      onFetch!({
        request: { method: "GET", url, mode: "cors" },
        waitUntil: vi.fn(),
        respondWith,
      });
      expect(respondWith).not.toHaveBeenCalled();
    }

    expect(caches.match).not.toHaveBeenCalled();
    expect(caches.open).not.toHaveBeenCalled();
    expect(fetchSpy).not.toHaveBeenCalled();
  });

  it("deletes old caches on activate", async () => {
    const { listeners, caches } = loadServiceWorker();
    const onActivate = listeners.get("activate");
    expect(onActivate).toBeDefined();

    const tasks: Array<Promise<unknown>> = [];
    onActivate!({ waitUntil: (p) => tasks.push(p) });
    await Promise.all(tasks);

    expect(caches.delete).toHaveBeenCalledWith("astryn-phone-v0");
    expect(caches.delete).toHaveBeenCalledWith("old-cache");
    expect(caches.delete).not.toHaveBeenCalledWith("astryn-phone-v1");
  });

  it("shows only the fixed text on push regardless of payload", async () => {
    const { listeners, showNotification } = loadServiceWorker();
    const onPush = listeners.get("push");
    expect(onPush).toBeDefined();

    const tasks: Array<Promise<unknown>> = [];
    onPush!({
      data: {
        text: () => "Secret approval body",
        json: () => ({ title: "Evil title", body: "Leak" }),
      },
      waitUntil: (p) => tasks.push(p),
    });
    await Promise.all(tasks);

    expect(showNotification).toHaveBeenCalledTimes(1);
    const [title, options] = showNotification.mock.calls[0] as unknown as [
      string,
      { body?: string },
    ];
    expect(title).toBe("Astryn needs you");
    expect(options.body).toBeUndefined();
  });

  it("opens /?tab=approvals or focuses an existing client on notification click", async () => {
    const { listeners, matchAll, openWindow } = loadServiceWorker();
    const onClick = listeners.get("notificationclick");
    expect(onClick).toBeDefined();

    const close1 = vi.fn();
    const tasks1: Array<Promise<unknown>> = [];
    onClick!({
      notification: { close: close1 },
      waitUntil: (p) => tasks1.push(p),
    });
    await Promise.all(tasks1);
    expect(close1).toHaveBeenCalledTimes(1);
    expect(openWindow).toHaveBeenCalledWith("/?tab=approvals");

    const focus = vi.fn(async () => undefined);
    const navigate = vi.fn(async () => ({ focus }));
    matchAll.mockResolvedValueOnce([
      { url: "https://pc.tail1234.ts.net/", focus, navigate },
    ]);
    const tasks2: Array<Promise<unknown>> = [];
    onClick!({
      notification: { close: vi.fn() },
      waitUntil: (p) => tasks2.push(p),
    });
    await Promise.all(tasks2);
    expect(navigate).toHaveBeenCalledWith("/?tab=approvals");
    expect(focus).toHaveBeenCalledTimes(1);
  });
});
