// 0BIDII service worker: keeps the app shell available in the car with no signal.
// API calls always go to the network; the page queues telemetry itself when offline.
const CACHE = "0bidii-shell-v10";
const SHELL = ["/", "/index.html", "/style.css", "/app.js", "/obd.js", "/manifest.webmanifest",
  "/icons/logo-mark.svg", "/icons/logo-bg.svg", "/icons/icon-180.png", "/icons/icon-192.png"];

self.addEventListener("install", (e) => {
  e.waitUntil(caches.open(CACHE).then((c) => c.addAll(SHELL)).then(() => self.skipWaiting()));
});

self.addEventListener("activate", (e) => {
  e.waitUntil(caches.keys()
    .then((keys) => Promise.all(keys.filter((k) => k !== CACHE).map((k) => caches.delete(k))))
    .then(() => self.clients.claim()));
});

self.addEventListener("fetch", (e) => {
  const url = new URL(e.request.url);
  if (e.request.method !== "GET" || url.origin !== location.origin || url.pathname.startsWith("/api/")) return;
  // network first (so updates land), cache as fallback
  e.respondWith(
    fetch(e.request).then((res) => {
      if (res.ok) {
        const copy = res.clone();
        caches.open(CACHE).then((c) => c.put(e.request, copy));
      }
      return res;
    }).catch(() => caches.match(e.request).then((m) => m || caches.match("/index.html")))
  );
});
