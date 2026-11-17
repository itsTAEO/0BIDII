"""The phone side of 0BIDII Link: a small web server your iPhone opens.

Three ways to run it, same phone app every time:

- **laptop**  0BIDII on the laptop shares Link on your Wi-Fi/hotspot (the dashboard's
              Phone button, or `0bidii link serve`).
- **car box** a Pi in the car runs `0bidii link serve --push https://<relay>` and sends
              status to the relay every minute. That's the HondaLink part: you check from
              anywhere, the box does the talking.
- **relay**   `0bidii link relay` on XNAS2 (or any always-on box). Holds the latest
              status from the car box and serves the phone app, so the phone never needs
              to be near the car. Settings you change on the phone (oil change, dash %,
              odometer) wait here until the car box checks in.

Safety: this server has no route into service.py and no way to send anything to the
car. Every API call needs the Link key (shown when you start it, saved in
~/0BIDII/config.json). Car data only ever flows out; settings only change Link's own
notes file.
"""

from __future__ import annotations

import hmac
import json
import logging
import secrets
import socket
import threading
import time
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from importlib import resources

from .. import __version__
from .monitor import LinkMonitor, apply_calibration
from .store import LinkStore

log = logging.getLogger(__name__)

DEFAULT_PORT = 8099
MAX_BODY = 32 * 1024
PUSH_EVERY_S = 60
MAX_QUEUE = 50


def link_key(create: bool = True) -> str | None:
    from ..session import load_config, save_config

    key = load_config().get("link_key")
    if not key and create:
        key = secrets.token_urlsafe(18)
        save_config(link_key=key)
    return key


def lan_addresses() -> list[str]:
    """This computer's addresses on the local network, best guess first."""
    found = []
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.connect(("10.255.255.255", 1))  # no packet is sent; just picks the outgoing interface
            found.append(s.getsockname()[0])
    except OSError:
        pass
    try:
        for info in socket.getaddrinfo(socket.gethostname(), None, socket.AF_INET):
            ip = info[4][0]
            if ip not in found and not ip.startswith("127."):
                found.append(ip)
    except OSError:
        pass
    return found or ["127.0.0.1"]


def _asset(name: str) -> bytes:
    return resources.files("zerobidii").joinpath(f"web/{name}").read_bytes()


SW_JS = b"""// 0BIDII Link: keeps the app shell available offline; status always comes from the network.
const SHELL = 'link-shell-v1';
self.addEventListener('install', e => e.waitUntil(caches.open(SHELL).then(c => c.addAll(['./', './icon-180.png']))));
self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
self.addEventListener('fetch', e => {
  const u = new URL(e.request.url);
  if (e.request.method !== 'GET' || u.pathname.includes('/api/')) return;
  e.respondWith(fetch(e.request).then(r => { const c = r.clone(); caches.open(SHELL).then(s => s.put(e.request, c)); return r; })
    .catch(() => caches.match(e.request)));
});
"""


def manifest() -> bytes:
    return json.dumps({
        "name": "0BIDII Link",
        "short_name": "Link",
        "start_url": "./",
        "scope": "./",
        "display": "standalone",
        "background_color": "#010208",
        "theme_color": "#010208",
        "icons": [{"src": "icon-180.png", "sizes": "180x180", "type": "image/png"},
                  {"src": "icon-512.png", "sizes": "512x512", "type": "image/png"}],
    }).encode()


class Relay:
    """Holds what the car box last sent, and settings waiting for it."""

    def __init__(self):
        self.lock = threading.Lock()
        self.status: dict | None = None
        self.box_seen: float | None = None
        self.queue: list[dict] = []
        self.path = None
        try:
            from ..session import DATA_DIR

            self.path = DATA_DIR / "link" / "relay.json"
            d = json.loads(self.path.read_text())
            self.status, self.box_seen, self.queue = d.get("status"), d.get("box_seen"), d.get("queue", [])
        except (OSError, ValueError, TypeError):
            pass

    def _save(self) -> None:
        if not self.path:
            return
        try:
            self.path.parent.mkdir(parents=True, exist_ok=True)
            self.path.write_text(json.dumps({"status": self.status, "box_seen": self.box_seen, "queue": self.queue}))
        except OSError:
            pass

    def push(self, status: dict) -> list[dict]:
        with self.lock:
            self.status, self.box_seen = status, time.time()
            events, self.queue = self.queue, []
            self._save()
        return events

    def enqueue(self, ev: dict) -> int:
        with self.lock:
            self.queue = (self.queue + [ev])[-MAX_QUEUE:]
            self._save()
            return len(self.queue)

    def snapshot(self) -> dict:
        now = time.time()
        with self.lock:
            st = dict(self.status or {})
            if st.get("time"):
                st["age_s"] = round(now - st["time"])
            st["box_seen_s"] = round(now - self.box_seen) if self.box_seen else None
            st["pending"] = len(self.queue)
        st.setdefault("source", "car box")
        return st


def make_handler(key: str, monitor: LinkMonitor | None = None, relay: Relay | None = None):
    page = _asset("link.html")
    icons = {n: _asset(n) for n in ("icon-180.png", "icon-512.png")}

    class Handler(BaseHTTPRequestHandler):
        server_version = "0bidii-link"

        def log_message(self, fmt, *args):
            log.debug(fmt, *args)

        def _send(self, code: int, body: bytes, ctype: str, cache: str = "no-store") -> None:
            self.send_response(code)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", cache)
            self.send_header("X-Content-Type-Options", "nosniff")
            self.send_header("Referrer-Policy", "no-referrer")
            self.end_headers()
            self.wfile.write(body)

        def _json(self, obj, code: int = 200) -> None:
            self._send(code, json.dumps(obj).encode(), "application/json")

        def _authed(self) -> bool:
            given = self.headers.get("X-Link-Key") or ""
            if not hmac.compare_digest(given.encode(), key.encode()):
                self._json({"error": "Wrong or missing Link key. Open the link from 0BIDII again."}, 401)
                return False
            return True

        def _status(self) -> dict:
            if relay is not None:
                st = relay.snapshot()
                st["mode"] = "relay"
            else:
                st = monitor.status()
                st["mode"] = "local"
                st["connected"] = bool(monitor.session.connected)
                st["error"] = monitor.error
            st["server_version"] = __version__
            return st

        def do_GET(self):
            path = self.path.split("?")[0].rstrip("/") or "/"
            if path in ("/", "/index.html"):
                self._send(200, page, "text/html; charset=utf-8")
            elif path == "/manifest.webmanifest":
                self._send(200, manifest(), "application/manifest+json", "max-age=3600")
            elif path == "/sw.js":
                self._send(200, SW_JS, "text/javascript")
            elif path in ("/favicon.ico", "/apple-touch-icon.png", "/apple-touch-icon-precomposed.png"):
                self._send(200, icons["icon-180.png"], "image/png", "max-age=86400")
            elif path.lstrip("/") in icons:
                self._send(200, icons[path.lstrip("/")], "image/png", "max-age=86400")
            elif path == "/api/status":
                if self._authed():
                    self._json(self._status())
            elif path == "/api/ping":
                self._json({"app": "0bidii-link", "version": __version__, "mode": "relay" if relay else "local"})
            else:
                self.send_error(404)

        def do_POST(self):
            if not self._authed():
                return
            if self.headers.get("Content-Type", "").split(";")[0] != "application/json":
                self.send_error(415)
                return
            length = int(self.headers.get("Content-Length") or 0)
            if length > MAX_BODY:
                self.send_error(413)
                return
            try:
                body = json.loads(self.rfile.read(length) or b"{}")
                if not isinstance(body, dict):
                    raise ValueError
            except ValueError:
                self._json({"error": "Bad request."}, 400)
                return
            path = self.path.split("?")[0].rstrip("/")
            try:
                if path == "/api/calibrate":
                    ev = _clean_event(body)
                    if relay is not None:
                        n = relay.enqueue(ev)
                        self._json({"ok": True, "queued": n,
                                    "note": "Saved. It reaches the car box next time it checks in."})
                    else:
                        res = apply_calibration(monitor.store, ev)
                        monitor.kick.set()
                        self._json(res | {"status": self._status()})
                elif path == "/api/refresh":
                    if monitor is not None:
                        monitor.kick.set()
                    self._json({"ok": True})
                elif path == "/api/push" and relay is not None:
                    st = body.get("status")
                    if not isinstance(st, dict):
                        raise ValueError("Push needs a status object.")
                    self._json({"ok": True, "events": relay.push(st)})
                else:
                    self.send_error(404)
            except (ValueError, KeyError, TypeError) as exc:
                self._json({"error": str(exc) or "Bad value."}, 400)

    return Handler


def _clean_event(body: dict) -> dict:
    """Only the three settings the phone can change, with numbers checked."""
    kind = body.get("type")
    ev: dict = {"type": kind, "when": time.time()}
    if kind == "oil_change":
        v = body.get("odometer_mi")
        if v not in (None, ""):
            ev["odometer_mi"] = _num(v, 0, 1_000_000, "odometer")
    elif kind == "dash_oil":
        ev["pct"] = _num(body.get("pct"), 0, 100, "oil life %")
    elif kind == "set_odometer":
        ev["mi"] = _num(body.get("mi"), 0, 1_000_000, "odometer")
    else:
        raise ValueError("Unknown setting.")
    return ev


def _num(v, lo: float, hi: float, what: str) -> float:
    try:
        x = float(v)
    except (TypeError, ValueError):
        raise ValueError(f"The {what} has to be a number.") from None
    if not lo <= x <= hi:
        raise ValueError(f"The {what} should be between {lo:g} and {hi:g}.")
    return x


def start(handler, bind: str = "0.0.0.0", port: int = DEFAULT_PORT) -> ThreadingHTTPServer:
    last = None
    for p in range(port, port + 10):
        try:
            srv = ThreadingHTTPServer((bind, p), handler)
            srv.daemon_threads = True
            threading.Thread(target=srv.serve_forever, kwargs={"poll_interval": 0.5}, daemon=True).start()
            return srv
        except OSError as exc:
            last = exc
    raise OSError(f"No free port for Link between {port} and {port + 9}: {last}")


def phone_urls(srv: ThreadingHTTPServer, key: str) -> list[str]:
    port = srv.server_address[1]
    return [f"http://{ip}:{port}/?k={key}" for ip in lan_addresses()]


class Pusher(threading.Thread):
    """Car box -> relay. Sends status every minute, picks up settings you changed."""

    def __init__(self, monitor: LinkMonitor, url: str, key: str, every: float = PUSH_EVERY_S):
        super().__init__(daemon=True)
        self.monitor, self.key, self.every = monitor, key, every
        self.url = url.rstrip("/") + "/api/push"
        self.halt = threading.Event()
        self.last_ok: float | None = None
        self.last_error: str | None = None

    def push_once(self) -> list[dict]:
        body = json.dumps({"status": self.monitor.status() | {"source": "car box"}}).encode()
        req = urllib.request.Request(self.url, data=body, method="POST",
                                     headers={"Content-Type": "application/json", "X-Link-Key": self.key})
        with urllib.request.urlopen(req, timeout=15) as r:
            events = json.load(r).get("events", [])
        for ev in events:
            try:
                apply_calibration(self.monitor.store, ev)
            except (ValueError, KeyError) as exc:
                log.warning("Skipped a setting from the relay: %s", exc)
        if events:
            self.monitor.kick.set()
        self.last_ok, self.last_error = time.time(), None
        return events

    def run(self) -> None:
        while not self.halt.is_set():
            try:
                self.push_once()
            except (urllib.error.URLError, OSError, ValueError) as exc:
                self.last_error = str(exc)
                log.info("Couldn't reach the relay: %s", exc)
            self.halt.wait(self.every)


class PhoneShare:
    """The laptop app's Phone button: shares Link on this Wi-Fi while it's switched on."""

    def __init__(self, monitor: LinkMonitor, port: int = DEFAULT_PORT):
        self.monitor, self.port = monitor, port
        self.srv: ThreadingHTTPServer | None = None
        self.lock = threading.Lock()
        self.error: str | None = None

    def set(self, on: bool) -> dict:
        from ..session import save_config

        with self.lock:
            if on and not self.srv:
                try:
                    self.srv = start(make_handler(link_key(), monitor=self.monitor), "0.0.0.0", self.port)
                    self.error = None
                except OSError as exc:
                    self.error = str(exc)
                    raise
            elif not on and self.srv:
                srv, self.srv = self.srv, None
                srv.shutdown()
                srv.server_close()
            save_config(link_share=bool(on))
        return self.info()

    def close(self) -> None:
        """App is quitting: stop serving, but remember the setting for next time."""
        with self.lock:
            srv, self.srv = self.srv, None
        if srv:
            srv.shutdown()
            srv.server_close()

    def urls(self) -> list[str]:
        return phone_urls(self.srv, link_key()) if self.srv else []

    def info(self) -> dict:
        return {"sharing": self.srv is not None, "urls": self.urls(), "error": self.error,
                "local_url": f"http://127.0.0.1:{self.srv.server_address[1]}/?k={link_key()}" if self.srv else None,
                "status": self.monitor.status()}
