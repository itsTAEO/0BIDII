"""High-level car session: connect, read values, trouble codes, logging, discovery."""

from __future__ import annotations

import csv
import json
import logging
import math
import threading
import time
from datetime import datetime
from pathlib import Path

from . import APP_NAME, env
from .elm327 import ELM327, AdapterError, RfcommTransport, SerialTransport, list_serial_ports
from .pids import BY_KEY, DEFAULT_KEYS, DERIVED, READINGS, Reading, decode_dtc, name_of, unit_of

log = logging.getLogger(__name__)

def _data_dir() -> Path:
    if env("HOME"):
        return Path(env("HOME"))
    new = Path.home() / APP_NAME
    for old in ("0BiDi", "CivicOBD"):  # folders from before the renames: move them over once
        prev = Path.home() / old
        if prev.is_dir() and not new.exists():
            try:
                prev.rename(new)
            except OSError:
                return prev
    return new


DATA_DIR = _data_dir()
LOG_DIR = DATA_DIR / "logs"
DISCOVERY_DIR = DATA_DIR / "discovery"

MAX_PIDS_PER_REQUEST = 6  # CAN allows up to 6 mode-01 PIDs per request


CONFIG_FILE = DATA_DIR / "config.json"


class NotConnected(RuntimeError):
    pass


def load_config() -> dict:
    try:
        return json.loads(CONFIG_FILE.read_text())
    except (OSError, ValueError):
        return {}


def save_config(**changes) -> dict:
    cfg = load_config() | changes
    try:
        CONFIG_FILE.parent.mkdir(parents=True, exist_ok=True)
        CONFIG_FILE.write_text(json.dumps(cfg, indent=2))
    except OSError as exc:
        log.warning("Couldn't save settings: %s", exc)
    return cfg


class Session:
    def __init__(self):
        self.elm: ELM327 | None = None
        self.port: str | None = None
        self.mock = False
        self.supported: set[int] = set()
        self.vin: str | None = None
        self._batching_ok = True
        self._unanswered: set[tuple] = set()
        self._misses: dict[tuple, int] = {}
        self._logger: _Logger | None = None

    # ------------------------------------------------------------------ connect

    @property
    def connected(self) -> bool:
        return self.elm is not None

    def connect(self, port: str | None = None, mock: bool = False) -> dict:
        self.disconnect()
        if mock:
            from .mock import MockTransport

            transport, self.port, self.mock = MockTransport(), "mock", True
        else:
            port = port or env("PORT") or self._guess_port()
            if port.lower().startswith("bt:"):
                from .bluetooth import normalize_mac

                transport = RfcommTransport(normalize_mac(port[3:]))
            else:
                transport = SerialTransport(port)
            self.port, self.mock = port, False
        return self.attach(transport)

    def attach(self, transport) -> dict:
        """Initialize on an already-open transport (used by connect() and tests)."""
        self.port = self.port or getattr(transport, "port", "custom")
        elm = ELM327(transport)
        try:
            info = elm.initialize()
        except Exception:
            elm.close()
            raise
        self.elm = elm
        self.supported = self._read_supported()
        self.vin = self._read_vin()
        self._batching_ok = True
        self._unanswered.clear()
        self._misses.clear()
        return self.info() | info

    @staticmethod
    def _guess_port() -> str:
        ports = list_serial_ports()
        likely = [p for p in ports if p["likely_obd_adapter"]]
        if len(likely) >= 1:
            return likely[0]["device"]
        names = ", ".join(p["device"] for p in ports) or "none found"
        raise AdapterError(
            "Couldn't figure out which port is the adapter. Pair the Veepeak in your "
            f"computer's Bluetooth settings, then pass the port explicitly. Ports seen: {names}"
        )

    @property
    def vehicle(self) -> dict | None:
        """Make / model year / country decoded from the VIN the car reported."""
        from .vin import decode

        return decode(self.vin)

    def set_demo_engine(self, off: bool) -> None:
        """Demo car only: switch the pretend engine off (ignition on) or back on."""
        if not (self.mock and self.elm):
            raise NotConnected("Only the demo car has a pretend engine switch.")
        self.elm.t.car.engine_off = bool(off)

    @property
    def demo_engine_off(self) -> bool | None:
        return bool(self.elm.t.car.engine_off) if self.mock and self.elm else None

    def disconnect(self) -> None:
        self.stop_logging()
        if self.elm:
            self.elm.close()
        self.elm = None

    def _need(self) -> ELM327:
        if not self.elm:
            raise NotConnected("Not connected to the car. Connect first.")
        return self.elm

    def info(self) -> dict:
        elm = self._need()
        return {
            "port": self.port,
            "mock": self.mock,
            "adapter": elm.version,
            "protocol": elm.protocol,
            "vin": self.vin,
            "vehicle": self.vehicle,
            "battery_v": elm.voltage(),
            "supported_standard_pids": [f"01{p:02X}" for p in sorted(self.supported)],
            "available_readings": self.available_keys(),
        }

    def _read_supported(self) -> set[int]:
        elm = self._need()
        found: set[int] = set()
        base = 0x00
        while base <= 0xA0:
            replies = [r for r in elm.query(0x01, bytes([base])) if r.positive]
            if not replies or len(replies[0].payload) < 6:
                break
            bits = int.from_bytes(replies[0].payload[2:6], "big")
            for i in range(32):
                if bits & (1 << (31 - i)):
                    found.add(base + i + 1)
            if not bits & 1:  # "next range supported" bit
                break
            base += 0x20
        return found

    def _read_vin(self) -> str | None:
        try:
            for r in self._need().query(0x09, b"\x02", timeout=3.0):
                if r.positive and len(r.payload) >= 20:
                    return r.payload[3:].decode("ascii", errors="ignore").strip("\x00 ")
        except AdapterError:
            pass
        return None

    # ------------------------------------------------------------------ reading

    def available_keys(self) -> list[str]:
        keys = []
        for r in READINGS:
            if r.service == 0x01 and r.pid[0] not in self.supported and r.source.startswith("SAE"):
                continue  # standard PID the car says it doesn't support
            if r.request in self._unanswered:
                continue
            keys.append(r.key)
        for k, d in DERIVED.items():
            if all(n in keys for n in d["needs"]):
                keys.append(k)
        return keys

    def read(self, keys: list[str] | None = None) -> dict[str, float | None]:
        """Read a set of values right now. Unknown keys are ignored."""
        elm = self._need()
        avail = set(self.available_keys())
        requested = [k for k in (keys or DEFAULT_KEYS + list(DERIVED)) if k in avail]
        needed = [k for k in requested if k in BY_KEY]
        for k in requested:
            if k in DERIVED:
                needed += [n for n in DERIVED[k]["needs"] if n not in needed]

        readings = [BY_KEY[k] for k in needed]
        raw = self._fetch(elm, readings)
        values: dict[str, float | None] = {}
        for r in readings:
            data = raw.get(r.request)
            try:
                values[r.key] = r.decode(data) if data is not None else None
            except (IndexError, ValueError, ZeroDivisionError):
                values[r.key] = None
        for k in requested:
            if k in DERIVED:
                d = DERIVED[k]
                ok = all(values.get(n) is not None for n in d["needs"])
                values[k] = d["calc"](values) if ok else None
        return {k: values.get(k) for k in requested}

    def _fetch(self, elm: ELM327, readings: list[Reading]) -> dict[tuple, bytes | None]:
        """Request each distinct PID once, batching mode-01 PIDs where possible."""
        unique: dict[tuple, Reading] = {}
        for r in readings:
            unique.setdefault(r.request, r)
        out: dict[tuple, bytes | None] = {}

        batchable = [r for r in unique.values() if r.service == 0x01 and r.length and r.target == "ecm"]
        singles = [r for r in unique.values() if r not in batchable]

        if self._batching_ok and batchable:
            for i in range(0, len(batchable), MAX_PIDS_PER_REQUEST):
                chunk = batchable[i : i + MAX_PIDS_PER_REQUEST]
                parsed = self._batch(elm, chunk)
                if parsed is None or (len(chunk) > 1 and len(parsed) <= 1):
                    # Car doesn't like several PIDs per request: go one at a time from now on.
                    self._batching_ok = False
                    singles += [r for r in batchable[i:] if not parsed or r.request not in parsed]
                    out.update(parsed or {})
                    break
                out.update(parsed)
                singles += [r for r in chunk if r.request not in parsed]
        else:
            singles += batchable

        for r in singles:
            out[r.request] = self._single(elm, r)
        return out

    def _batch(self, elm: ELM327, chunk: list[Reading]) -> dict[tuple, bytes] | None:
        replies = [r for r in elm.query(0x01, b"".join(x.pid for x in chunk)) if r.positive]
        if not replies:
            return None
        payload = replies[0].payload
        if payload[0] != 0x41:
            return None
        lengths = {x.pid[0]: (x.length, x.request) for x in chunk}
        out: dict[tuple, bytes] = {}
        i = 1
        while i < len(payload):
            pid = payload[i]
            if pid not in lengths:
                return None  # unexpected layout – fall back to one PID at a time
            n, req = lengths[pid]
            out[req] = payload[i + 1 : i + 1 + n]
            i += 1 + n
        return out

    def _single(self, elm: ELM327, r: Reading) -> bytes | None:
        try:
            replies = elm.query(r.service, r.pid, target=r.target, timeout=1.5)
        except AdapterError as exc:
            log.debug("Read %s failed: %s", r.key, exc)
            return None
        for rep in replies:
            p = rep.payload
            if rep.positive and p[0] == r.service + 0x40 and p[1 : 1 + len(r.pid)] == r.pid:
                self._misses.pop(r.request, None)
                return p[1 + len(r.pid) :]
        # Stop asking for things the car keeps ignoring (saves time when logging).
        self._misses[r.request] = self._misses.get(r.request, 0) + 1
        if self._misses[r.request] >= 3:
            self._unanswered.add(r.request)
        return None

    def snapshot(self) -> dict:
        values = self.read()
        return {
            "time": datetime.now().isoformat(timespec="seconds"),
            "readings": [
                {"key": k, "name": name_of(k), "value": v, "unit": unit_of(k)} for k, v in values.items()
            ],
        }

    # ------------------------------------------------------------------ codes

    def trouble_codes(self) -> dict:
        elm = self._need()
        result = {}
        for label, service in (("stored", 0x03), ("pending", 0x07), ("permanent", 0x0A)):
            codes: list[dict] = []
            for rep in elm.query(service, target="functional", timeout=3.0):
                if not rep.positive:
                    continue
                body = rep.payload[2:]  # skip response SID + count byte (CAN)
                for j in range(0, len(body) - 1, 2):
                    pair = body[j : j + 2]
                    if pair != b"\x00\x00":
                        codes.append({"code": decode_dtc(pair), "module": rep.module})
            result[label] = codes
        result["mil_note"] = (
            "To clear codes, use Service in the 0BIDII window or `0bidii clear-codes` in a terminal "
            "(engine off, ignition on). Claude can read codes but can't clear them."
        )
        return result

    # ------------------------------------------------------------------ logging

    def start_logging(self, interval_s: float = 0.5, keys: list[str] | None = None, label: str = "drive") -> dict:
        self._need()
        if self._logger and self._logger.is_alive():
            return {"already_logging": True, **self._logger.status()}
        self._logger = _Logger(self, max(0.1, interval_s), keys, label)
        self._logger.start()
        time.sleep(0.05)
        return self._logger.status()

    def stop_logging(self) -> dict | None:
        if not self._logger:
            return None
        self._logger.stop()
        status = self._logger.status()
        return status

    def logging_status(self) -> dict | None:
        return self._logger.status() if self._logger else None

    # ------------------------------------------------------------------ discovery

    def discover(self, did_start: int = 0x2600, did_end: int = 0x26FF) -> dict:
        """Probe the forum readings and scan a range of mode-22 IDs. Read-only."""
        elm = self._need()
        if did_end < did_start:
            did_start, did_end = did_end, did_start
        did_end = min(did_end, did_start + 511)  # keep each scan short

        forum = []
        for r in READINGS:
            if r.source.startswith("SAE"):
                continue
            self._unanswered.discard(r.request)
            data = self._single(elm, r)
            try:
                decoded = r.decode(data) if data is not None else None
            except (IndexError, ValueError):
                decoded = None
            forum.append(
                {
                    "key": r.key,
                    "request": r.request_hex,
                    "answered": data is not None,
                    "raw": data.hex(" ").upper() if data is not None else None,
                    "value": decoded,
                    "unit": r.unit,
                    "confirmed_on_11th_gen": r.confirmed,
                }
            )

        found = []
        for did in range(did_start, did_end + 1):
            req = did.to_bytes(2, "big")
            try:
                replies = elm.query(0x22, req, target="ecm", timeout=0.6)
            except AdapterError:
                continue
            for rep in replies:
                if rep.positive and rep.payload[:3] == b"\x62" + req:
                    found.append({"did": f"{did:04X}", "raw": rep.payload[3:].hex(" ").upper()})

        result = {
            "time": datetime.now().isoformat(timespec="seconds"),
            "vin": self.vin,
            "forum_readings": forum,
            "mode22_scan": {"range": f"{did_start:04X}-{did_end:04X}", "answered": found},
            "battery_v": elm.voltage(),
        }
        DISCOVERY_DIR.mkdir(parents=True, exist_ok=True)
        path = DISCOVERY_DIR / f"discovery_{datetime.now():%Y%m%d-%H%M%S}.json"
        path.write_text(json.dumps(result, indent=2))
        result["saved_to"] = str(path)
        return result


# ---------------------------------------------------------------------- logger


class _Logger(threading.Thread):
    def __init__(self, session: Session, interval: float, keys: list[str] | None, label: str):
        super().__init__(daemon=True)
        self.session = session
        self.interval = interval
        self.keys = keys
        safe = "".join(c if c.isalnum() or c in "-_" else "_" for c in label)[:40] or "drive"
        LOG_DIR.mkdir(parents=True, exist_ok=True)
        self.path = LOG_DIR / f"{datetime.now():%Y%m%d-%H%M%S}_{safe}.csv"
        self.rows = 0
        self.errors = 0
        self.last_error: str | None = None
        self.started = time.time()
        self._halt = threading.Event()

    def run(self) -> None:
        columns: list[str] | None = None
        with self.path.open("w", newline="") as fh:
            writer = None
            while not self._halt.is_set():
                t0 = time.monotonic()
                try:
                    values = self.session.read(self.keys)
                except Exception as exc:  # keep logging through hiccups
                    self.errors += 1
                    self.last_error = str(exc)
                    if self.errors > 20 and self.rows == 0:
                        break
                    self._halt.wait(1.0)
                    continue
                if columns is None:
                    columns = list(values)
                    writer = csv.writer(fh)
                    writer.writerow(["timestamp", "elapsed_s"] + [f"{k} ({unit_of(k)})" for k in columns])
                writer.writerow(
                    [datetime.now().isoformat(timespec="milliseconds"), round(time.time() - self.started, 2)]
                    + ["" if values.get(k) is None else values.get(k) for k in columns]
                )
                fh.flush()
                self.rows += 1
                self._halt.wait(max(0.0, self.interval - (time.monotonic() - t0)))

    def stop(self) -> None:
        self._halt.set()
        if self.is_alive():
            self.join(timeout=5)

    def status(self) -> dict:
        return {
            "logging": self.is_alive(),
            "file": str(self.path),
            "rows": self.rows,
            "seconds": round(time.time() - self.started, 1),
            "errors": self.errors,
            "last_error": self.last_error,
        }


# ---------------------------------------------------------------------- analysis


def latest_log() -> Path | None:
    if not LOG_DIR.exists():
        return None
    logs = sorted(LOG_DIR.glob("*.csv"), key=lambda p: p.stat().st_mtime)
    return logs[-1] if logs else None


def summarize_log(path: str | Path | None = None) -> dict:
    """Min/avg/max per column plus a few plain-English flags."""
    p = Path(path) if path else latest_log()
    if not p or not p.exists():
        raise FileNotFoundError("No log file found. Record a drive first.")
    with p.open() as fh:
        rows = list(csv.DictReader(fh))
    if not rows:
        return {"file": str(p), "rows": 0}
    stats: dict[str, dict] = {}
    for col in rows[0]:
        if col in ("timestamp",):
            continue
        nums = []
        for row in rows:
            try:
                v = float(row[col])
            except (TypeError, ValueError):
                continue
            if math.isfinite(v):
                nums.append(v)
        if nums:
            stats[col] = {
                "min": round(min(nums), 2),
                "avg": round(sum(nums) / len(nums), 2),
                "max": round(max(nums), 2),
                "last": round(nums[-1], 2),
                "samples": len(nums),
            }

    def col(prefix: str):
        return next((v for k, v in stats.items() if k.startswith(prefix + " ")), None)

    flags = []
    ltft = col("ltft_pct")
    if ltft and abs(ltft["avg"]) > 8:
        flags.append(f"Long-term fuel trim averages {ltft['avg']}% (beyond ±8% is worth a look: vacuum leak or fueling).")
    stft = col("stft_pct")
    if stft and (stft["max"] > 20 or stft["min"] < -20):
        flags.append("Short-term fuel trim swung past ±20% at some point.")
    ect = col("ect_f") or col("coolant_f")
    if ect and ect["max"] > 230:
        flags.append(f"Coolant peaked at {ect['max']}F (running hot).")
    if ect and ect["max"] < 160 and float(rows[-1].get("elapsed_s") or 0) > 900:
        flags.append("Coolant never got past 160F in 15+ minutes (thermostat?).")
    volt = col("module_v")
    if volt and volt["min"] < 12.0:
        flags.append(f"System voltage dipped to {volt['min']}V while running (charging/battery).")
    kc = col("knock_control")
    if kc and kc["max"] >= 2.9:
        flags.append("Knock control pinned near max – that PID is probably wrong for this car, ignore it.")
    boost = col("boost_psi")

    return {
        "file": str(p),
        "rows": len(rows),
        "duration_s": float(rows[-1].get("elapsed_s") or 0),
        "peak_boost_psi": boost["max"] if boost else None,
        "stats": stats,
        "flags": flags or ["Nothing obviously off in the basics."],
    }
