/* Astryn phone service worker.
 * Caches only the app shell under a versioned name, never touches /api,
 * and shows only one fixed notification text on push.
 */
const CACHE_NAME = "astryn-phone-v2";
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

function isPrunableAsset(pathname) {
  return isShellAsset(pathname) && (pathname.endsWith(".js") || pathname.endsWith(".css"));
}

function extractPhoneAssets(html) {
  const seen = new Set();
  const re = /\/phone-assets\/[^\s"'<>(),;?#]+/g;
  let match;
  while ((match = re.exec(html)) !== null) {
    seen.add(match[0]);
  }
  return Array.from(seen);
}

async function cacheMissingAssets(cache, assets) {
  await Promise.all(
    assets.map(async (assetPath) => {
      const existing = await cache.match(assetPath);
      if (!existing) {
        await cache.add(assetPath);
      }
    }),
  );
}

async function pruneOldAssets(cache, oldHtml, newAssets) {
  const keep = new Set(extractPhoneAssets(oldHtml));
  for (const assetPath of newAssets) {
    keep.add(assetPath);
  }
  const keys = await cache.keys();
  await Promise.all(
    keys.map(async (entry) => {
      const entryUrl = new URL(typeof entry === "string" ? entry : entry.url, self.location.origin);
      if (
        entryUrl.origin === self.location.origin &&
        isPrunableAsset(entryUrl.pathname) &&
        !keep.has(entryUrl.pathname)
      ) {
        await cache.delete(entry);
      }
    }),
  );
}

async function cacheShellResponse(cache, copy, htmlCopy) {
  try {
    const html = await htmlCopy.text();
    const assets = extractPhoneAssets(html);
    await cacheMissingAssets(cache, assets);
    await cache.put("/", copy);
  } catch {
    // Keep any previously cached shell if asset caching fails.
  }
}

async function refreshShell(cache, oldHtml) {
  try {
    const resp = await fetch("/");
    if (!resp || !resp.ok || resp.type !== "basic") {
      return;
    }
    const copy = resp.clone();
    const newHtml = await resp.text();
    const newAssets = extractPhoneAssets(newHtml);
    await cacheMissingAssets(cache, newAssets);
    await cache.put("/", copy);
    if (oldHtml !== null) {
      await pruneOldAssets(cache, oldHtml, newAssets);
      if (newHtml !== oldHtml) {
        const clients = await self.clients.matchAll({
          type: "window",
          includeUncontrolled: true,
        });
        for (const client of clients) {
          if (typeof client.postMessage === "function") {
            client.postMessage({ type: "updated" });
          }
        }
      }
    }
  } catch {
    // Keep the old cached shell if anything fails.
  }
}

self.addEventListener("install", (event) => {
  event.waitUntil(
    caches
      .open(CACHE_NAME)
      .then(async (cache) => {
        await cache.addAll(SHELL_PATHS);
        // The page is useless without its code: a later visit may find these files gone from the PC.
        const page = await cache.match("/");
        if (page) {
          await cacheMissingAssets(cache, extractPhoneAssets(await page.clone().text()));
        }
      })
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

  if (req.mode === "navigate" || url.pathname === "/") {
    let done;
    const bg = new Promise((resolve) => {
      done = resolve;
    });
    event.waitUntil(bg);
    event.respondWith(
      caches
        .open(CACHE_NAME)
        .then((cache) =>
          cache.match("/").then((cached) => {
            if (cached) {
              cached
                .clone()
                .text()
                .catch(() => null)
                .then((oldHtml) => refreshShell(cache, oldHtml))
                .finally(done);
              return cached;
            }
            return fetch(req)
              .then((resp) => {
                if (resp && resp.ok && resp.type === "basic") {
                  const copy = resp.clone();
                  const htmlCopy = resp.clone();
                  cacheShellResponse(cache, copy, htmlCopy).finally(done);
                } else {
                  done();
                }
                return resp;
              })
              .catch((err) => {
                done();
                throw err;
              });
          }),
        )
        .catch((err) => {
          done();
          throw err;
        }),
    );
    return;
  }

  if (url.pathname === "/manifest.webmanifest") {
    event.respondWith(
      fetch(req)
        .then((resp) => {
          if (resp && resp.ok && resp.type === "basic") {
            const copy = resp.clone();
            caches.open(CACHE_NAME).then((cache) => cache.put(url.pathname, copy));
          }
          return resp;
        })
        .catch(() => caches.match(url.pathname)),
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
