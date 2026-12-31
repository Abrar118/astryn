/* Astryn phone service worker.
 * Caches only the app shell under a versioned name, never touches /api,
 * and shows only one fixed notification text on push.
 */
const CACHE_NAME = "astryn-phone-v1";
const SHELL_PATHS = [
  "/",
  "/manifest.webmanifest",
  "/phone-assets/icon-256.png",
  "/phone-assets/icon-512.png",
];
const APPROVALS_URL = "/?tab=approvals";
const PUSH_TITLE = "Astryn needs you";

function isApiPath(pathname) {
  return pathname === "/api" || pathname.startsWith("/api/");
}

function isShellAsset(pathname) {
  return pathname.startsWith("/phone-assets/");
}

self.addEventListener("install", (event) => {
  event.waitUntil(
    caches
      .open(CACHE_NAME)
      .then((cache) => cache.addAll(SHELL_PATHS))
      .then(() => self.skipWaiting()),
  );
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) =>
        Promise.all(
          keys.filter((key) => key !== CACHE_NAME).map((key) => caches.delete(key)),
        ),
      )
      .then(() => self.clients.claim()),
  );
});

self.addEventListener("fetch", (event) => {
  const req = event.request;
  if (req.method !== "GET") {
    return;
  }
  const url = new URL(req.url);
  if (url.origin !== self.location.origin) {
    return;
  }
  // Never cache or answer /api requests.
  if (isApiPath(url.pathname) || url.pathname === "/sw.js") {
    return;
  }

  if (req.mode === "navigate" || url.pathname === "/" || url.pathname === "/manifest.webmanifest") {
    const cacheKey = req.mode === "navigate" ? "/" : url.pathname;
    event.respondWith(
      fetch(req)
        .then((resp) => {
          if (resp && resp.ok && resp.type === "basic") {
            const copy = resp.clone();
            caches.open(CACHE_NAME).then((cache) => cache.put(cacheKey, copy));
          }
          return resp;
        })
        .catch(() => caches.match(cacheKey)),
    );
    return;
  }

  if (isShellAsset(url.pathname)) {
    event.respondWith(
      caches.match(req).then((cached) => {
        if (cached) {
          return cached;
        }
        return fetch(req).then((resp) => {
          if (resp && resp.ok && resp.type === "basic") {
            const copy = resp.clone();
            caches.open(CACHE_NAME).then((cache) => cache.put(req, copy));
          }
          return resp;
        });
      }),
    );
  }
});

self.addEventListener("push", (event) => {
  // Always ignore push payloads and show one fixed notification.
  event.waitUntil(
    self.registration.showNotification(PUSH_TITLE, {
      icon: "/phone-assets/icon-256.png",
      tag: "astryn-wakeup",
    }),
  );
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  event.waitUntil(
    self.clients.matchAll({ type: "window", includeUncontrolled: true }).then((clients) => {
      for (const client of clients) {
        const clientUrl = new URL(client.url);
        if (clientUrl.origin !== self.location.origin) {
          continue;
        }
        const focusTarget =
          clientUrl.searchParams.get("tab") === "approvals" || typeof client.navigate !== "function"
            ? Promise.resolve(client)
            : client.navigate(APPROVALS_URL).then((next) => next || client);
        return focusTarget.then((target) => target.focus());
      }
      return self.clients.openWindow(APPROVALS_URL);
    }),
  );
});
