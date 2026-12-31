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

const ORIGIN = "https://pc.tail1234.ts.net";

function basicResponse(body: string, status = 200): Response {
  const resp = new Response(body, {
    status,
    headers: { "Content-Type": "text/html" },
  });
  Object.defineProperty(resp, "type", { value: "basic" });
  return resp;
}

function opaqueResponse(body = ""): Response {
  const resp = new Response(body, { status: 200 });
  Object.defineProperty(resp, "type", { value: "opaque" });
  return resp;
}

function normalizeCacheKey(key: string | Request): string {
  return new URL(typeof key === "string" ? key : key.url, ORIGIN).pathname;
}

function loadServiceWorker() {
  const listeners = new Map<string, Listener>();
  const store = new Map<string, Response>();
  const fetchSpy = vi.fn(async (_input: string | Request) => basicResponse("ok", 200));
  const cacheObj = {
    addAll: vi.fn(async () => undefined),
    add: vi.fn(async (key: string | Request) => {
      const resp = await fetchSpy(key);
      if (!resp.ok) {
        throw new Error(`HTTP ${resp.status}`);
      }
      store.set(normalizeCacheKey(key), resp);
    }),
    put: vi.fn(async (key: string | Request, value: Response) => {
      store.set(normalizeCacheKey(key), value);
    }),
    match: vi.fn(async (key: string | Request) => store.get(normalizeCacheKey(key))?.clone()),
    keys: vi.fn(async () =>
      Array.from(store.keys()).map((pathname) => ({ url: `${ORIGIN}${pathname}` })),
    ),
    delete: vi.fn(async (key: string | Request) => store.delete(normalizeCacheKey(key))),
  };
  const caches = {
    open: vi.fn(async () => cacheObj),
    keys: vi.fn(async () => ["astryn-phone-v0", "astryn-phone-v1", "astryn-phone-v2", "old-cache"]),
    delete: vi.fn(async () => true),
    match: vi.fn(async (key: string | Request) => store.get(normalizeCacheKey(key))?.clone()),
  };

  const showNotification = vi.fn(async () => undefined);
  const matchAll = vi.fn(
    async () =>
      [] as Array<{
        url: string;
        focus: () => Promise<void>;
        navigate?: (url: string) => Promise<unknown>;
        postMessage?: (message: unknown) => void;
      }>,
  );
  const openWindow = vi.fn(async () => null);

  const selfObj = {
    location: { origin: ORIGIN },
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

  return { listeners, caches, cacheObj, showNotification, matchAll, openWindow, fetchSpy, store };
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
    expect(caches.delete).toHaveBeenCalledWith("astryn-phone-v1");
    expect(caches.delete).toHaveBeenCalledWith("old-cache");
    expect(caches.delete).not.toHaveBeenCalledWith("astryn-phone-v2");
  });

  it("answers from cached / immediately, refreshes in background, prunes stale assets, and notifies clients", async () => {
    const oldHtml =
      '<html><script src="/phone-assets/old.js"></script><link href="/phone-assets/old.css"></html>';
    const newHtml =
      '<html><script src="/phone-assets/new.js"></script><link href="/phone-assets/new.css"></html>';
    const { listeners, store, fetchSpy, matchAll } = loadServiceWorker();
    store.set("/", basicResponse(oldHtml));
    store.set("/phone-assets/old.js", basicResponse("old js"));
    store.set("/phone-assets/old.css", basicResponse("old css"));
    store.set("/phone-assets/stale.js", basicResponse("stale js"));
    store.set("/phone-assets/stale.css", basicResponse("stale css"));
    store.set("/phone-assets/icon-256.png", basicResponse("icon"));

    fetchSpy.mockImplementation(async (input) => {
      const target = typeof input === "string" ? input : input.url;
      if (target === "/") return basicResponse(newHtml);
      if (target === "/phone-assets/new.js") return basicResponse("new js");
      if (target === "/phone-assets/new.css") return basicResponse("new css");
      return basicResponse("missing", 404);
    });

    const postMessage = vi.fn();
    matchAll.mockResolvedValueOnce([
      { url: `${ORIGIN}/`, focus: vi.fn(async () => undefined), postMessage },
    ]);

    const onFetch = listeners.get("fetch")!;
    const tasks: Array<Promise<unknown>> = [];
    let responsePromise: Promise<Response> | undefined;
    onFetch({
      request: { method: "GET", url: `${ORIGIN}/?tab=approvals`, mode: "navigate" },
      waitUntil: (p) => tasks.push(p),
      respondWith: (p) => {
        responsePromise = p;
      },
    });

    const served = await responsePromise!;
    expect(await served.text()).toBe(oldHtml);

    await Promise.all(tasks);

    expect(fetchSpy).toHaveBeenCalledWith("/");
    expect(await store.get("/")!.text()).toBe(newHtml);
    expect(store.has("/phone-assets/new.js")).toBe(true);
    expect(store.has("/phone-assets/new.css")).toBe(true);
    expect(store.has("/phone-assets/old.js")).toBe(true);
    expect(store.has("/phone-assets/old.css")).toBe(true);
    expect(store.has("/phone-assets/stale.js")).toBe(false);
    expect(store.has("/phone-assets/stale.css")).toBe(false);
    expect(store.has("/phone-assets/icon-256.png")).toBe(true);
    expect(postMessage).toHaveBeenCalledWith({ type: "updated" });
  });

  it("saves the code files of the first page while installing", async () => {
    const { listeners, store, fetchSpy } = loadServiceWorker();
    store.set("/", basicResponse('<script src="/phone-assets/app-1.js"></script>'));
    fetchSpy.mockResolvedValue(basicResponse("code"));
    const tasks: Array<Promise<unknown>> = [];
    listeners.get("install")!({ waitUntil: (p: Promise<unknown>) => tasks.push(p) } as never);
    await Promise.all(tasks);
    expect(await store.get("/phone-assets/app-1.js")!.text()).toBe("code");
  });

  it("keeps the old shell when refreshing fails, an asset fails, or the response is not basic", async () => {
    const oldHtml = '<html><script src="/phone-assets/old.js"></script></html>';
    const newHtml = '<html><script src="/phone-assets/broken.js"></script></html>';

    // Asset fetch fails after HTML fetch succeeds.
    {
      const { listeners, store, fetchSpy, matchAll } = loadServiceWorker();
      store.set("/", basicResponse(oldHtml));
      store.set("/phone-assets/old.js", basicResponse("old js"));
      store.set("/phone-assets/stale.js", basicResponse("stale js"));
      const postMessage = vi.fn();
      matchAll.mockResolvedValue([
        { url: `${ORIGIN}/`, focus: vi.fn(async () => undefined), postMessage },
      ]);
      fetchSpy.mockImplementation(async (input) => {
        const target = typeof input === "string" ? input : input.url;
        if (target === "/") return basicResponse(newHtml);
        return basicResponse("error", 500);
      });

      const tasks: Array<Promise<unknown>> = [];
      let responsePromise: Promise<Response> | undefined;
      listeners.get("fetch")!({
        request: { method: "GET", url: `${ORIGIN}/`, mode: "navigate" },
        waitUntil: (p) => tasks.push(p),
        respondWith: (p) => {
          responsePromise = p;
        },
      });
      expect(await (await responsePromise!).text()).toBe(oldHtml);
      await Promise.all(tasks);

      expect(await store.get("/")!.text()).toBe(oldHtml);
      expect(store.has("/phone-assets/stale.js")).toBe(true);
      expect(postMessage).not.toHaveBeenCalled();
    }

    // Network error or non-basic response.
    for (const mode of ["reject", "opaque"] as const) {
      const { listeners, store, fetchSpy, matchAll } = loadServiceWorker();
      store.set("/", basicResponse(oldHtml));
      const postMessage = vi.fn();
      matchAll.mockResolvedValue([
        { url: `${ORIGIN}/`, focus: vi.fn(async () => undefined), postMessage },
      ]);
      fetchSpy.mockImplementation(async () => {
        if (mode === "reject") {
          throw new Error("offline");
        }
        return opaqueResponse(newHtml);
      });

      const tasks: Array<Promise<unknown>> = [];
      let responsePromise: Promise<Response> | undefined;
      listeners.get("fetch")!({
        request: { method: "GET", url: `${ORIGIN}/`, mode: "navigate" },
        waitUntil: (p) => tasks.push(p),
        respondWith: (p) => {
          responsePromise = p;
        },
      });
      expect(await (await responsePromise!).text()).toBe(oldHtml);
      await Promise.all(tasks);

      expect(await store.get("/")!.text()).toBe(oldHtml);
      expect(postMessage).not.toHaveBeenCalled();
    }
  });

  it("caches HTML and referenced assets on a cold navigation without cached /", async () => {
    const html = '<html><script src="/phone-assets/app.js"></script></html>';
    const { listeners, store, fetchSpy } = loadServiceWorker();
    fetchSpy.mockImplementation(async (input) => {
      const target = typeof input === "string" ? input : input.url;
      if (target === "/phone-assets/app.js") return basicResponse("app js");
      return basicResponse(html);
    });

    const tasks: Array<Promise<unknown>> = [];
    let responsePromise: Promise<Response> | undefined;
    listeners.get("fetch")!({
      request: { method: "GET", url: `${ORIGIN}/`, mode: "navigate" },
      waitUntil: (p) => tasks.push(p),
      respondWith: (p) => {
        responsePromise = p;
      },
    });

    expect(await (await responsePromise!).text()).toBe(html);
    await Promise.all(tasks);

    expect(store.has("/")).toBe(true);
    expect(store.has("/phone-assets/app.js")).toBe(true);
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
