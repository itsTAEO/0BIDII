"""Graphical dashboard: a tiny local web server that streams live readings to a page.

* Starts offline: the page opens right away and you connect (or pair) from it.
* Binds to 127.0.0.1 only and rejects requests whose Host header isn't local
  (blocks DNS-rebinding tricks from other websites). State-changing requests must
  be JSON, which browsers won't send cross-site without a CORS preflight we never allow.
* Standard library only. Still read-only toward the car: the page can connect,
  disconnect, pair the adapter with this computer, and start/stop a CSV log.
"""

from __future__ import annotations

import json
import logging
import os
import sys
import threading
import time
from collections import deque
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from importlib import resources

from . import APP_NAME, __version__, service
from .bluetooth import BluetoothCtl, BluetoothError, likely_obd, normalize_mac, pairing_steps, sockets_supported
from .elm327 import AdapterError, SafetyBlock, list_serial_ports
from .pids import DEFAULT_KEYS, DERIVED, name_of, unit_of
from .session import NotConnected, Session, load_config, save_config

log = logging.getLogger(__name__)

STREAM_KEYS = DEFAULT_KEYS + ["runtime_s"] + list(DERIVED)
LOCAL_HOSTS = {"127.0.0.1", "localhost", "[::1]"}


# ---------------------------------------------------------------------- connection


class Link:
    """Owns the Session and its connection state; connects in the background."""

    def __init__(self, session: Session):
        self.session = session
        self.lock = threading.Lock()
        self.state = "offline"  # offline | connecting | live | error
        self.error: str | None = None
        self.target: str | None = None
        self._busy = threading.Lock()

    def snapshot(self) -> dict:
        s = self.session
        return {
            "state": self.state,
            "error": self.error,
            "target": self.target,
            "port": s.port if s.connected else None,
            "mock": s.mock if s.connected else False,
            "vin": s.vin if s.connected else None,
            "vehicle": s.vehicle if s.connected else None,
        }

    def connect_async(self, port: str | None = None, mock: bool = False, remember: bool = True) -> dict:
        if not self._busy.acquire(blocking=False):
            return self.snapshot() | {"note": "Already connecting."}
        with self.lock:
            self.state, self.error = "connecting", None
            self.target = "Demo car" if mock else port

        def work():
            try:
                self.session.connect(port=port, mock=mock)
                with self.lock:
                    self.state, self.error = "live", None
                if remember and not mock and port:
                    save_config(last_port=port, auto_connect=True)
            except Exception as exc:  # noqa: BLE001
                with self.lock:
                    self.state, self.error = "error", str(exc)
            finally:
                self._busy.release()

        threading.Thread(target=work, daemon=True).start()
        return self.snapshot()

    def disconnect(self, forget_auto: bool = False) -> dict:
        self.session.disconnect()
        with self.lock:
            self.state, self.error = "offline", None
        if forget_auto:
            save_config(auto_connect=False)
        return self.snapshot()

    def lost(self, why: str) -> None:
        try:
            self.session.disconnect()
        finally:
            with self.lock:
                self.state, self.error = "error", f"Lost the adapter: {why}"


# ---------------------------------------------------------------------- pairing


class Pairing:
    """Background scan/pair jobs for the page to poll."""

    def __init__(self):
        self.ctl = BluetoothCtl()
        self.lock = threading.Lock()
        self.job: str | None = None  # "scan" | "pair" | None
        self.devices: list[dict] = []
        self.messages: list[str] = []
        self.result: dict | None = None

    def status(self) -> dict:
        with self.lock:
            return {"job": self.job, "devices": list(self.devices), "messages": self.messages[-8:], "result": self.result}

    def _note(self, msg: str) -> None:
        with self.lock:
            self.messages.append(msg)

    def start_scan(self, seconds: int = 12) -> dict:
        with self.lock:
            if self.job:
                return {"error": "Busy. Wait for the current step to finish."}
            self.job, self.devices, self.messages, self.result = "scan", [], [], None

        def found(mac, name):
            with self.lock:
                if not any(d["mac"] == mac for d in self.devices):
                    self.devices.append({"mac": mac, "name": name, "paired": False, "likely_obd": likely_obd(name)})
                else:
                    for d in self.devices:
                        if d["mac"] == mac and name:
                            d["name"], d["likely_obd"] = name, likely_obd(name)

        def work():
            self._note("Scanning for Bluetooth devices…")
            try:
                devices = self.ctl.scan(seconds, on_found=found)
                with self.lock:
                    self.devices = devices
                n = sum(d["likely_obd"] for d in devices)
                self._note(f"Found {len(devices)} devices" + (f", {n} look like OBD adapters." if n else "."))
            except (BluetoothError, OSError) as exc:
                self._note(f"Scan failed: {exc}")
            finally:
                with self.lock:
                    self.job = None

        threading.Thread(target=work, daemon=True).start()
        return self.status()

    def start_pair(self, mac: str, pin: str) -> dict:
        from .bluetooth import PIN_RE

        mac = normalize_mac(mac)
        pin = (pin or "1234").strip()
        if not PIN_RE.match(pin):  # check up front so the page gets a clear error
            raise BluetoothError("The PIN should be 4 to 16 digits (Veepeak's is usually 1234).")
        with self.lock:
            if self.job:
                return {"error": "Busy. Wait for the current step to finish."}
            self.job, self.result = "pair", None

        def work():
            try:
                res = self.ctl.pair(mac, pin, log=self._note)
                self._note(res["message"])
                with self.lock:
                    self.result = res
                    for d in self.devices:
                        if d["mac"] == mac:
                            d["paired"] = res["paired"]
            except (BluetoothError, OSError) as exc:
                self._note(str(exc))
                with self.lock:
                    self.result = {"mac": mac, "paired": False, "message": str(exc)}
            finally:
                with self.lock:
                    self.job = None

        threading.Thread(target=work, daemon=True).start()
        return self.status()


def list_adapters(pairing: Pairing) -> dict:
    """Everything the page can offer to connect to."""
    cfg = load_config()
    items: list[dict] = []
    if pairing.ctl.available:
        try:
            for mac, name in pairing.ctl.paired().items():
                items.append({
                    "kind": "bluetooth", "port": f"bt:{mac}", "name": name or "Bluetooth device",
                    "detail": mac, "likely_obd": likely_obd(name),
                    "usable": sockets_supported(),
                })
        except (BluetoothError, OSError) as exc:
            log.debug("listing paired devices failed: %s", exc)
    for p in list_serial_ports():
        if p["device"].startswith("/dev/ttyS") and not p["likely_obd_adapter"]:
            continue  # built-in UARTs that are never the adapter
        if (p["description"] or "").strip().lower() == "n/a" and not p["likely_obd_adapter"]:
            continue
        items.append({
            "kind": "serial", "port": p["device"], "name": p["description"] or p["device"],
            "detail": p["device"], "likely_obd": p["likely_obd_adapter"], "usable": True,
        })
    last = cfg.get("last_port")
    for it in items:
        it["last_used"] = it["port"] == last
    if last and not any(it["last_used"] for it in items):
        items.append({"kind": "remembered", "port": last, "name": "Last used adapter", "detail": last,
                      "likely_obd": True, "usable": True, "last_used": True})
    items.sort(key=lambda d: (not d["last_used"], not d["likely_obd"], d["kind"] != "bluetooth", d["name"].lower()))
    return {"adapters": items, "auto_connect": bool(cfg.get("auto_connect")), "last_port": last}


def platform_info(pairing: Pairing) -> dict:
    plat = "win32" if sys.platform.startswith("win") else ("darwin" if sys.platform == "darwin" else "linux")
    return {
        "platform": plat,
        "flatpak": bool(os.environ.get("FLATPAK_ID")),
        "can_pair": pairing.ctl.available,
        "bt_sockets": sockets_supported(),
        "pairing_steps": pairing_steps(),
    }


# ---------------------------------------------------------------------- live data


class Poller(threading.Thread):
    """Reads the car while connected and keeps the newest snapshot for the page."""

    def __init__(self, link: Link, interval: float, link_monitor=None):
        super().__init__(daemon=True)
        self.link = link
        self.link_monitor = link_monitor  # 0BIDII Link: live readings weight the oil-life estimate
        self.interval = interval
        self.latest: dict = {"seq": 0, "values": {}}
        self.cond = threading.Condition()
        self.halt = threading.Event()
        self._times: deque[float] = deque(maxlen=20)
        self.clients = 0
        self.last_client_seen = time.monotonic()

    def run(self) -> None:
        seq, failures = 0, 0
        while not self.halt.is_set():
            t0 = time.monotonic()
            session = self.link.session
            values, error = {}, None
            if session.connected and self.link.state == "live":
                try:
                    values = session.read(STREAM_KEYS)
                    failures = 0
                    if self.link_monitor is not None:
                        self.link_monitor.feed(values)
                    self._times.append(time.monotonic())
                except Exception as exc:  # noqa: BLE001
                    failures += 1
                    values, error = self.latest.get("values", {}), str(exc)
                    if failures >= 5:
                        self.link.lost(str(exc))
                        failures = 0
            else:
                self._times.clear()
            rate = 0.0
            if len(self._times) > 1:
                rate = (len(self._times) - 1) / max(1e-6, self._times[-1] - self._times[0])
            status = session.logging_status() or {}
            seq += 1
            with self.cond:
                self.latest = {
                    "seq": seq,
                    "t": time.time(),
                    "values": values,
                    "error": error,
                    "rate": round(rate, 1),
                    "logging": bool(status.get("logging")),
                    "log_rows": status.get("rows", 0),
                    "link": self.link.snapshot(),
                }
                self.cond.notify_all()
            live = session.connected and self.link.state == "live"
            self.halt.wait(max(0.0, (self.interval if live else 0.5) - (time.monotonic() - t0)))

    def wait_newer(self, seq: int, timeout: float = 2.0) -> dict:
        with self.cond:
            if self.latest["seq"] <= seq:
                self.cond.wait(timeout)
            return self.latest


# ---------------------------------------------------------------------- HTTP


def _page() -> bytes:
    return resources.files("zerobidii").joinpath("web/dash.html").read_bytes()


def make_handler(link: Link, poller: Poller, pairing: Pairing, stop_server, phone=None):
    page = _page()
    session = link.session

    class Handler(BaseHTTPRequestHandler):
        server_version = "0bidii"

        def log_message(self, fmt, *args):  # quiet
            log.debug(fmt, *args)

        def _local(self) -> bool:
            host = (self.headers.get("Host") or "").rsplit(":", 1)[0]
            if host not in LOCAL_HOSTS:
                self.send_error(403, "This dashboard only answers on localhost.")
                return False
            return True

        def _send(self, code: int, body: bytes, ctype: str) -> None:
            self.send_response(code)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.send_header("X-Content-Type-Options", "nosniff")
            self.end_headers()
            self.wfile.write(body)

        def _json(self, obj, code: int = 200) -> None:
            self._send(code, json.dumps(obj).encode(), "application/json")

        # -- GET ----------------------------------------------------------------
        def do_GET(self):
            if not self._local():
                return
            if self.path in ("/", "/index.html"):
                self._send(200, page, "text/html; charset=utf-8")
            elif self.path == "/api/status":
                self._json({"app": "0bidii", "name": APP_NAME, "version": __version__, "link": link.snapshot(),
                            "car_image": bool(car_image_path()), "logos": available_logos(),
                            "window_note": WINDOW_NOTE,
                            "theme": load_config().get("theme", "system")}
                           | platform_info(pairing))
            elif self.path == "/api/codes":
                if not session.connected:
                    self._json({"error": "Not connected to the car."}, 400)
                else:
                    self._json(session.trouble_codes())
            elif self.path == "/api/service":
                self._json(service.info() | {"history": service.history(), "demo_engine_off": session.demo_engine_off,
                                             "connected": session.connected})
            elif self.path == "/api/service/check":
                if not session.connected:
                    self._json({"error": "Not connected to the car."}, 400)
                else:
                    checks = service.preflight(session)
                    self._json({"checks": [vars(c) for c in checks], "ok": all(c.ok for c in checks)})
            elif self.path == "/api/meta":
                self._json({
                    "mock": session.mock, "vin": session.vin, "port": session.port,
                    "available": session.available_keys() if session.connected else [],
                    "labels": {k: {"name": name_of(k), "unit": unit_of(k)} for k in STREAM_KEYS},
                })
            elif self.path == "/api/adapters":
                self._json(list_adapters(pairing))
            elif self.path.split("?")[0] == "/api/car-image":
                self._car_image()
            elif self.path.split("?")[0] == "/api/brand-logo":
                self._brand_logo()
            elif self.path == "/api/pair/status":
                self._json(pairing.status())
            elif self.path == "/api/link" and phone is not None:
                self._json(phone.info())
            elif self.path.split("?")[0] == "/api/link/qr.svg" and phone is not None:
                from .link.cli import qr_svg

                urls = phone.urls()
                svg = qr_svg(urls[0]) if urls else None
                if svg:
                    self._send(200, svg, "image/svg+xml")
                else:
                    self.send_error(404)
            elif self.path == "/events":
                self._events()
            else:
                self.send_error(404)

        # -- POST ---------------------------------------------------------------
        def do_POST(self):
            if not self._local():
                return
            if self.headers.get("Content-Type", "").split(";")[0] != "application/json":
                self.send_error(415)
                return
            length = min(int(self.headers.get("Content-Length") or 0), 4096)
            try:
                body = json.loads(self.rfile.read(length) or b"{}")
            except json.JSONDecodeError:
                self.send_error(400)
                return
            try:
                self._route(body)
            except service.ServiceRefused as exc:
                self._json({"error": str(exc), "checks": [vars(c) for c in exc.checks]}, 409)
            except SafetyBlock as exc:
                self._json({"error": str(exc)}, 409)
            except (BluetoothError, ValueError, NotConnected, AdapterError, OSError) as exc:
                self._json({"error": str(exc)}, 400)

        def _route(self, body: dict) -> None:
            path = self.path
            if path == "/api/connect":
                if body.get("mock"):
                    self._json(link.connect_async(mock=True))
                else:
                    port = str(body.get("port") or "").strip()
                    if not port:
                        raise ValueError("Pick an adapter or type a port first.")
                    if port.lower().startswith("bt:"):
                        port = "bt:" + normalize_mac(port[3:])
                    self._json(link.connect_async(port=port, remember=bool(body.get("remember", True))))
            elif path == "/api/disconnect":
                self._json(link.disconnect(forget_auto=bool(body.get("forget_auto"))))
            elif path == "/api/settings":
                changes = {}
                if "auto_connect" in body:
                    changes["auto_connect"] = bool(body["auto_connect"])
                if "theme" in body:
                    if body["theme"] not in ("dark", "light", "system"):
                        raise ValueError("theme must be dark, light or system")
                    changes["theme"] = body["theme"]
                if not changes:
                    raise ValueError("Nothing to change.")
                self._json(save_config(**changes))
            # -- service: clear codes, resets, expert writes (safety checks live in service.py)
            elif path == "/api/service/clear":
                self._json(service.clear_codes(session, body.get("confirm")))
            elif path == "/api/service/reset":
                self._json(service.reset_module(session, str(body.get("module", "ecm")), str(body.get("kind", "soft")),
                                                body.get("confirm")))
            elif path == "/api/service/raw":
                self._json(service.raw_request(session, str(body.get("header", "")), str(body.get("data", "")),
                                               body.get("confirm")))
            elif path == "/api/service/explain":
                self._json(service.explain(str(body.get("data", ""))))
            elif path == "/api/service/demo-engine":
                session.set_demo_engine(bool(body.get("off")))
                self._json({"demo_engine_off": session.demo_engine_off})
            elif path == "/api/pair/scan":
                if not pairing.ctl.available:
                    raise BluetoothError("Pairing from the app isn't available here. Use your system's Bluetooth settings.")
                self._json(pairing.start_scan(int(body.get("seconds", 12))))
            elif path == "/api/pair/pair":
                if not pairing.ctl.available:
                    raise BluetoothError("Pairing from the app isn't available here. Use your system's Bluetooth settings.")
                self._json(pairing.start_pair(str(body.get("mac", "")), str(body.get("pin", "1234"))))
            elif path == "/api/log":
                if not session.connected:
                    raise ValueError("Connect to the car before starting a log.")
                if body.get("action") == "start":
                    self._json(session.start_logging(interval_s=0.5, keys=STREAM_KEYS, label="dash"))
                elif body.get("action") == "stop":
                    self._json(session.stop_logging() or {"logging": False})
                else:
                    raise ValueError("action must be start or stop")
            elif path == "/api/link/share" and phone is not None:
                self._json(phone.set(bool(body.get("on"))))
            elif path == "/api/link/refresh" and phone is not None:
                phone.monitor.kick.set()
                self._json({"ok": True})
            elif path == "/api/quit":
                self._json({"quitting": True})
                threading.Timer(0.3, stop_server).start()
            else:
                self.send_error(404)

        def _car_image(self):
            """Your own car picture from the data folder, if you've put one there."""
            found = car_image_path()
            if not found:
                self.send_error(404, "No car picture. Put car.png (or .jpg/.webp/.svg) in your 0BIDII folder.")
                return
            self._send_file(*found)

        def _brand_logo(self):
            """The logo file you've saved for a make, e.g. ~/0BIDII/logos/honda.svg."""
            from urllib.parse import parse_qs, urlparse

            slug = (parse_qs(urlparse(self.path).query).get("make") or [""])[0]
            found = brand_logo_path(slug)
            if not found:
                self.send_error(404, f"No logo file for {slug!r} in your 0BIDII/logos folder.")
                return
            self._send_file(*found)

        def _send_file(self, path, ctype):
            body = path.read_bytes()
            self.send_response(200)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.send_header("X-Content-Type-Options", "nosniff")
            self.send_header("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; sandbox")
            self.end_headers()
            self.wfile.write(body)

        def _events(self):
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Cache-Control", "no-store")
            self.send_header("Connection", "keep-alive")
            self.end_headers()
            seq = 0
            poller.clients += 1
            try:
                while not poller.halt.is_set():
                    snap = poller.wait_newer(seq)
                    if snap["seq"] == seq:
                        self.wfile.write(b": keepalive\n\n")
                    else:
                        seq = snap["seq"]
                        self.wfile.write(b"data: " + json.dumps(snap).encode() + b"\n\n")
                    self.wfile.flush()
            except (BrokenPipeError, ConnectionResetError, OSError):
                pass
            finally:
                poller.clients -= 1
                poller.last_client_seen = time.monotonic()

    return Handler


CAR_TYPES = {".png": "image/png", ".jpg": "image/jpeg", ".jpeg": "image/jpeg", ".webp": "image/webp",
             ".svg": "image/svg+xml"}
CAR_MAX_BYTES = 5 * 1024 * 1024


def car_image_path():
    """(path, content type) of the user's car picture in the data folder, or None."""
    from . import session as session_mod

    for ext, ctype in CAR_TYPES.items():
        p = session_mod.DATA_DIR / f"car{ext}"
        try:
            if p.is_file() and p.stat().st_size <= CAR_MAX_BYTES:
                return p, ctype
        except OSError:
            continue
    return None


# Set by the app when its own window couldn't open, so the dash can say why it's in a browser
WINDOW_NOTE: str | None = None


LOGO_TYPES = {".svg": "image/svg+xml", ".png": "image/png", ".webp": "image/webp"}  # need transparency


def logos_dir():
    from . import session as session_mod

    return session_mod.DATA_DIR / "logos"


def brand_logo_path(slug: str):
    """(path, content type) of the user's logo file for a make, or None. Only known makes."""
    from .vin import MAKES

    if slug not in MAKES:
        return None
    for ext, ctype in LOGO_TYPES.items():
        p = logos_dir() / f"{slug}{ext}"
        try:
            if p.is_file() and p.stat().st_size <= CAR_MAX_BYTES:
                return p, ctype
        except OSError:
            continue
    return None


def available_logos() -> list[str]:
    from .vin import MAKES

    return [slug for slug in MAKES if brand_logo_path(slug)]


def find_running(http_port: int) -> str | None:
    """URL of a 0BIDII dashboard already running on this port, if any."""
    import urllib.request

    url = f"http://127.0.0.1:{http_port}/"
    try:
        with urllib.request.urlopen(url + "api/status", timeout=1.5) as r:
            if json.load(r).get("app") == "0bidii":
                return url
    except Exception:  # noqa: BLE001
        return None
    return None


def serve(
    session: Session,
    http_port: int = 8088,
    interval: float = 0.15,
    open_browser: bool = True,
    connect_port: str | None = None,
    connect_mock: bool = False,
    auto_connect: bool = True,
    exit_when_idle: bool = False,
):
    from .link.monitor import LinkMonitor
    from .link.server import PhoneShare

    link = Link(session)
    pairing = Pairing()
    link_monitor = LinkMonitor(session, source="laptop")
    link_monitor.start()
    phone = PhoneShare(link_monitor)
    poller = Poller(link, interval, link_monitor)
    poller.start()

    server = None
    for port in range(http_port, http_port + 20):  # step past a busy port
        try:
            server = ThreadingHTTPServer(("127.0.0.1", port), make_handler(link, poller, pairing, lambda: stop(), phone))
            break
        except OSError:
            continue
    if server is None:
        poller.halt.set()
        raise OSError(f"No free port between {http_port} and {http_port + 19}.")
    server.daemon_threads = True

    def stop():
        poller.halt.set()
        link_monitor.halt.set()
        if phone.srv:
            threading.Thread(target=phone.close, daemon=True).start()
        threading.Thread(target=server.shutdown, daemon=True).start()

    if load_config().get("link_share"):  # you left Phone sharing on last time
        try:
            phone.set(True)
        except OSError as exc:
            log.warning("Couldn't share Link to the phone: %s", exc)

    # Connect in the background so the page shows up immediately.
    if connect_mock:
        link.connect_async(mock=True)
    elif connect_port:
        link.connect_async(port=connect_port)
    elif auto_connect:
        cfg = load_config()
        if cfg.get("auto_connect") and cfg.get("last_port"):
            link.connect_async(port=cfg["last_port"])

    if exit_when_idle:  # launched from the app menu: quit a while after the last tab closes
        def watchdog():
            started = time.monotonic()
            while not poller.halt.wait(5):
                idle_for = time.monotonic() - poller.last_client_seen
                never = poller.last_client_seen <= started + 0.01
                if poller.clients == 0 and ((never and idle_for > 180) or (not never and idle_for > 45)):
                    log.info("No dashboard open for a while; quitting.")
                    stop()
        threading.Thread(target=watchdog, daemon=True).start()

    url = f"http://127.0.0.1:{server.server_address[1]}/"
    if open_browser:
        import webbrowser

        threading.Timer(0.6, lambda: webbrowser.open(url)).start()
    return server, poller, url, link
