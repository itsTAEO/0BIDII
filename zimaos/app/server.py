#!/usr/bin/env python3
"""0BIDII server: self-hosted OBD dashboard, Link status and maintenance log.

Runs on ZimaOS (or anything with Python 3.10+). Standard library only, so it
runs straight from the stock python image with no build step.

Env:
  OBIDII_PORT       HTTP port (default 8780)
  OBIDII_TLS_PORT   HTTPS port, used when /data/tls/cert.pem + key.pem exist (default 8781)
  OBIDII_DATA       data folder (default /data)
  OBIDII_WEB        web assets folder (default: ./web next to this file)
  OBIDII_PASSWORD   optional password; when set, the API needs a login
"""
from __future__ import annotations

import hashlib
import hmac
import io
import json
import logging
import mimetypes
import os
import re
import secrets
import sqlite3
import ssl
import threading
import time
import uuid
import zipfile
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, quote, unquote, urlparse

VERSION = "1.2.0"
APP_ID = "0bidii"

log = logging.getLogger("0bidii")

MAX_JSON = 8 * 1024 * 1024
MAX_UPLOAD = 30 * 1024 * 1024
ALLOWED_UPLOAD = {
    "image/jpeg": ".jpg", "image/png": ".png", "image/webp": ".webp", "image/heic": ".heic",
    "image/heif": ".heif", "image/gif": ".gif", "application/pdf": ".pdf", "text/plain": ".txt",
}

CATEGORIES = [
    "Oil change", "Tire rotation", "Tires", "Brakes", "Fluids", "Filters", "Battery",
    "Spark plugs", "Wipers", "Inspection", "Repair", "Upgrade / Mod", "Detailing", "Other",
]

# Reminder defaults. These are starting points the owner edits in Settings;
# Honda's Maintenance Minder in the car stays the authority.
DEFAULT_REMINDERS = [
    {"category": "Oil change", "miles": 5000, "months": 12},
    {"category": "Tire rotation", "miles": 7500, "months": 0},
    {"category": "Filters", "miles": 15000, "months": 24},
    {"category": "Brakes", "miles": 0, "months": 36},
    {"category": "Inspection", "miles": 0, "months": 24},
]

DEFAULT_SETTINGS = {
    "vehicle": {"year": 2023, "make": "Honda", "model": "Civic", "trim": "Si", "vin": "", "nickname": ""},
    "odometer_manual": None,
    "oil_interval_miles": 5000,
    "oil_interval_months": 12,
    "reminders": DEFAULT_REMINDERS,
    "units": "imperial",
}

SCHEMA = """
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS records (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  date TEXT NOT NULL,
  odometer INTEGER,
  category TEXT NOT NULL,
  title TEXT NOT NULL,
  parts TEXT DEFAULT '',
  shop TEXT DEFAULT '',
  cost_parts REAL DEFAULT 0,
  cost_labor REAL DEFAULT 0,
  cost_total REAL DEFAULT 0,
  diy INTEGER DEFAULT 0,
  notes TEXT DEFAULT '',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS receipts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  record_id INTEGER NOT NULL REFERENCES records(id) ON DELETE CASCADE,
  filename TEXT NOT NULL,
  stored TEXT NOT NULL,
  mime TEXT NOT NULL,
  size INTEGER NOT NULL,
  uploaded_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS trips (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  key TEXT UNIQUE NOT NULL,
  started TEXT NOT NULL,
  ended TEXT,
  samples INTEGER DEFAULT 0,
  distance_mi REAL DEFAULT 0,
  max_speed REAL DEFAULT 0,
  max_rpm REAL DEFAULT 0,
  max_boost REAL DEFAULT 0,
  max_coolant REAL,
  source TEXT DEFAULT '',
  last_ts REAL,
  last_speed REAL
);
CREATE TABLE IF NOT EXISTS samples (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  trip_id INTEGER NOT NULL REFERENCES trips(id) ON DELETE CASCADE,
  ts REAL NOT NULL,
  data TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS samples_trip ON samples(trip_id, ts);
CREATE TABLE IF NOT EXISTS dtc_events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  ts TEXT NOT NULL,
  action TEXT NOT NULL,
  mil INTEGER,
  codes TEXT NOT NULL,
  pending TEXT DEFAULT '[]',
  odometer INTEGER
);
"""

SAMPLE_KEYS = {
    "rpm", "speed", "coolant", "iat", "load", "throttle", "map", "boost", "maf", "fuel",
    "voltage", "oil_temp", "ambient", "odometer", "stft", "ltft", "timing", "baro",
    "lambda", "afr", "lambda_cmd", "gap", "ect", "ect2", "iat1", "iat2", "cat",
}

# CSV columns: stored key -> header with its unit. Fixed order so related readings sit together.
CSV_COLUMNS = [
    ("rpm", "rpm"), ("speed", "speed_mph"), ("throttle", "throttle_pct"), ("load", "load_pct"),
    ("map", "map_kpa"), ("baro", "baro_kpa"), ("boost", "boost_psi"), ("maf", "maf_gs"),
    ("timing", "timing_deg"), ("stft", "stft_pct"), ("ltft", "ltft_pct"), ("lambda", "lambda"),
    ("lambda_cmd", "lambda_target"), ("afr", "afr"), ("coolant", "coolant_f"), ("ect", "ect_f"),
    ("ect2", "ect2_f"), ("iat", "iat_f"), ("iat1", "iat1_f"), ("iat2", "iat2_f"), ("cat", "catalyst_f"),
    ("oil_temp", "oil_temp_f"), ("ambient", "ambient_f"), ("fuel", "fuel_pct"), ("voltage", "voltage_v"),
    ("odometer", "odometer_mi"), ("gap", "gap_s"),
]


def now_iso() -> str:
    return datetime.now(timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z")


class ApiError(Exception):
    def __init__(self, status: int, message: str):
        super().__init__(message)
        self.status = status
        self.message = message


# ---------------------------------------------------------------- storage


class Store:
    def __init__(self, data_dir: Path):
        self.dir = data_dir
        self.receipts = data_dir / "receipts"
        self.receipts.mkdir(parents=True, exist_ok=True)
        self.db_path = data_dir / "0bidii.db"
        self.lock = threading.RLock()
        self.local = threading.local()
        with self.conn() as c:
            c.executescript(SCHEMA)
        secret_file = data_dir / "secret"
        if not secret_file.exists():
            secret_file.write_text(secrets.token_hex(32))
            try:
                secret_file.chmod(0o600)
            except OSError:
                pass
        self.secret = secret_file.read_text().strip().encode()

    def conn(self) -> sqlite3.Connection:
        c = getattr(self.local, "c", None)
        if c is None:
            c = sqlite3.connect(self.db_path, timeout=15)
            c.row_factory = sqlite3.Row
            c.execute("PRAGMA foreign_keys=ON")
            c.execute("PRAGMA journal_mode=WAL")
            self.local.c = c
        return c

    # settings
    def settings(self) -> dict:
        out = json.loads(json.dumps(DEFAULT_SETTINGS))
        for row in self.conn().execute("SELECT key, value FROM settings"):
            if row["key"] in out:
                out[row["key"]] = json.loads(row["value"])
        return out

    def put_settings(self, patch: dict) -> dict:
        cur = self.settings()
        with self.lock, self.conn() as c:
            for k, v in patch.items():
                if k not in DEFAULT_SETTINGS:
                    continue
                v = clean_setting(k, v, cur[k])
                c.execute("INSERT OR REPLACE INTO settings(key, value) VALUES(?, ?)", (k, json.dumps(v)))
        return self.settings()

    def kv(self, key: str, default=None):
        row = self.conn().execute("SELECT value FROM settings WHERE key=?", (key,)).fetchone()
        return json.loads(row["value"]) if row else default

    def set_kv(self, key: str, value) -> None:
        with self.lock, self.conn() as c:
            c.execute("INSERT OR REPLACE INTO settings(key, value) VALUES(?, ?)", (key, json.dumps(value)))

    # Honda hunt: scan progress, what answered, pinned readings (kv) + samples (append-only file)
    HUNT_MAX_SAMPLES_BYTES = 40 * 1024 * 1024

    def hunt(self) -> dict:
        st = self.kv("hunt", {}) or {}
        f = self.dir / "hunt-samples.jsonl"
        st["sample_bytes"] = f.stat().st_size if f.exists() else 0
        return st

    def put_hunt(self, body: dict) -> dict:
        if not isinstance(body, dict):
            raise ApiError(400, "Expected an object")
        keep = {k: body[k] for k in ("found", "done", "cursor", "pins", "notes") if k in body}
        if len(json.dumps(keep)) > 4 * 1024 * 1024:
            raise ApiError(413, "Hunt state too large")
        self.set_kv("hunt", keep)
        return self.hunt()

    def add_hunt_samples(self, body: dict) -> dict:
        rows = body.get("samples") if isinstance(body, dict) else None
        if not isinstance(rows, list):
            raise ApiError(400, "Expected {samples: [...]}")
        f = self.dir / "hunt-samples.jsonl"
        if f.exists() and f.stat().st_size > self.HUNT_MAX_SAMPLES_BYTES:
            raise ApiError(413, "Hunt samples are full. Clear them in Setup to start over.")
        with self.lock, f.open("a") as fh:
            for r in rows[:5000]:
                if isinstance(r, dict):
                    fh.write(json.dumps(r, separators=(",", ":")) + "\n")
        return {"ok": True, "added": min(len(rows), 5000)}

    def hunt_samples(self) -> list:
        f = self.dir / "hunt-samples.jsonl"
        if not f.exists():
            return []
        out = []
        for line in f.read_text().splitlines():
            try:
                out.append(json.loads(line))
            except ValueError:
                continue
        return out

    def clear_hunt_samples(self) -> None:
        f = self.dir / "hunt-samples.jsonl"
        if f.exists():
            f.unlink()

    # records
    def record_dict(self, row: sqlite3.Row) -> dict:
        d = dict(row)
        d["diy"] = bool(d["diy"])
        d["receipts"] = [
            dict(r) for r in self.conn().execute(
                "SELECT id, filename, mime, size, uploaded_at FROM receipts WHERE record_id=? ORDER BY id",
                (d["id"],))
        ]
        return d

    def list_records(self, q: str = "", category: str = "") -> list[dict]:
        sql = "SELECT * FROM records WHERE 1=1"
        args: list = []
        if category:
            sql += " AND category=?"
            args.append(category)
        if q:
            sql += " AND (title LIKE ? OR notes LIKE ? OR parts LIKE ? OR shop LIKE ? OR category LIKE ?)"
            args += [f"%{q}%"] * 5
        sql += " ORDER BY date DESC, COALESCE(odometer, 0) DESC, id DESC"
        return [self.record_dict(r) for r in self.conn().execute(sql, args)]

    def get_record(self, rid: int) -> dict:
        row = self.conn().execute("SELECT * FROM records WHERE id=?", (rid,)).fetchone()
        if not row:
            raise ApiError(404, "Record not found")
        return self.record_dict(row)

    def save_record(self, body: dict, rid: int | None = None) -> dict:
        r = clean_record(body)
        ts = now_iso()
        with self.lock, self.conn() as c:
            if rid is None:
                cur = c.execute(
                    """INSERT INTO records(date, odometer, category, title, parts, shop, cost_parts,
                       cost_labor, cost_total, diy, notes, created_at, updated_at)
                       VALUES(:date,:odometer,:category,:title,:parts,:shop,:cost_parts,:cost_labor,
                       :cost_total,:diy,:notes,:ts,:ts)""", {**r, "ts": ts})
                rid = cur.lastrowid
            else:
                self.get_record(rid)
                c.execute(
                    """UPDATE records SET date=:date, odometer=:odometer, category=:category, title=:title,
                       parts=:parts, shop=:shop, cost_parts=:cost_parts, cost_labor=:cost_labor,
                       cost_total=:cost_total, diy=:diy, notes=:notes, updated_at=:ts WHERE id=:id""",
                    {**r, "ts": ts, "id": rid})
        return self.get_record(rid)

    def delete_record(self, rid: int) -> None:
        rec = self.get_record(rid)
        with self.lock, self.conn() as c:
            for rc in c.execute("SELECT stored FROM receipts WHERE record_id=?", (rid,)).fetchall():
                (self.receipts / rc["stored"]).unlink(missing_ok=True)
            c.execute("DELETE FROM records WHERE id=?", (rec["id"],))

    # receipts
    def add_receipt(self, rid: int, filename: str, mime: str, data: bytes) -> dict:
        self.get_record(rid)
        mime = (mime or "").split(";")[0].strip().lower()
        if mime not in ALLOWED_UPLOAD:
            guess = mimetypes.guess_type(filename)[0] or ""
            if guess in ALLOWED_UPLOAD:
                mime = guess
            else:
                raise ApiError(415, "Receipts can be photos (JPG/PNG/HEIC/WebP), PDFs or text files.")
        if not data:
            raise ApiError(400, "Empty file")
        stored = f"{rid}-{uuid.uuid4().hex[:12]}{ALLOWED_UPLOAD[mime]}"
        (self.receipts / stored).write_bytes(data)
        name = safe_filename(filename) or f"receipt{ALLOWED_UPLOAD[mime]}"
        with self.lock, self.conn() as c:
            cur = c.execute(
                "INSERT INTO receipts(record_id, filename, stored, mime, size, uploaded_at) VALUES(?,?,?,?,?,?)",
                (rid, name, stored, mime, len(data), now_iso()))
        return {"id": cur.lastrowid, "filename": name, "mime": mime, "size": len(data)}

    def receipt(self, rcid: int) -> tuple[dict, Path]:
        row = self.conn().execute("SELECT * FROM receipts WHERE id=?", (rcid,)).fetchone()
        if not row:
            raise ApiError(404, "Receipt not found")
        path = self.receipts / row["stored"]
        if not path.is_file():
            raise ApiError(404, "Receipt file is missing on disk")
        return dict(row), path

    def delete_receipt(self, rcid: int) -> None:
        row, path = self.receipt(rcid)
        path.unlink(missing_ok=True)
        with self.lock, self.conn() as c:
            c.execute("DELETE FROM receipts WHERE id=?", (rcid,))

    # telemetry
    def trip_for(self, key: str, started: str | None, source: str) -> sqlite3.Row:
        c = self.conn()
        row = c.execute("SELECT * FROM trips WHERE key=?", (key,)).fetchone()
        if row:
            return row
        with self.lock, c:
            c.execute("INSERT OR IGNORE INTO trips(key, started, source) VALUES(?,?,?)",
                      (key, started or now_iso(), source[:40]))
        return c.execute("SELECT * FROM trips WHERE key=?", (key,)).fetchone()

    def ingest(self, body: dict) -> dict:
        key = str(body.get("trip") or "").strip()
        if not re.fullmatch(r"[A-Za-z0-9_-]{6,64}", key):
            raise ApiError(400, "Bad trip id")
        samples = body.get("samples") or []
        if not isinstance(samples, list) or len(samples) > 20000:
            raise ApiError(400, "samples must be a list (max 20000)")
        trip = self.trip_for(key, body.get("started"), str(body.get("source") or ""))
        tid = trip["id"]
        dist, mx_speed, mx_rpm = trip["distance_mi"], trip["max_speed"], trip["max_rpm"]
        mx_boost, mx_cool = trip["max_boost"], trip["max_coolant"]
        last_ts, last_speed = trip["last_ts"], trip["last_speed"]
        rows = []
        for s in sorted((s for s in samples if isinstance(s, dict)), key=lambda s: num(s.get("ts")) or 0):
            ts = num(s.get("ts"))
            if ts is None:
                continue
            ts = ts / 1000 if ts > 1e11 else ts  # accept ms or s
            clean = {k: num(v) for k, v in s.items() if k in SAMPLE_KEYS and num(v) is not None}
            if not clean:
                continue
            sp = clean.get("speed")
            if sp is not None:
                if last_ts is not None and last_speed is not None and 0 < ts - last_ts < 30:
                    dist += (sp + last_speed) / 2 * (ts - last_ts) / 3600
                last_ts, last_speed = ts, sp
                mx_speed = max(mx_speed or 0, sp)
            if "rpm" in clean:
                mx_rpm = max(mx_rpm or 0, clean["rpm"])
            if "boost" in clean:
                mx_boost = max(mx_boost or 0, clean["boost"])
            if "coolant" in clean:
                mx_cool = clean["coolant"] if mx_cool is None else max(mx_cool, clean["coolant"])
            rows.append((tid, ts, json.dumps(clean, separators=(",", ":"))))
        ended = body.get("ended")
        with self.lock, self.conn() as c:
            c.executemany("INSERT INTO samples(trip_id, ts, data) VALUES(?,?,?)", rows)
            c.execute(
                """UPDATE trips SET samples=samples+?, distance_mi=?, max_speed=?, max_rpm=?, max_boost=?,
                   max_coolant=?, last_ts=?, last_speed=?, ended=COALESCE(?, ended) WHERE id=?""",
                (len(rows), dist, mx_speed, mx_rpm, mx_boost, mx_cool, last_ts, last_speed,
                 ended if isinstance(ended, str) else None, tid))
        snap = body.get("snapshot")
        if isinstance(snap, dict):
            self.update_snapshot(snap)
        return {"trip": key, "stored": len(rows)}

    def update_snapshot(self, snap: dict) -> dict:
        cur = self.kv("link_snapshot", {}) or {}
        for k in ("fuel", "odometer", "voltage", "coolant", "oil_temp", "ambient"):
            v = num(snap.get(k))
            if v is not None:
                cur[k] = v
                cur[f"{k}_at"] = now_iso()
        if "mil" in snap:
            cur["mil"] = bool(snap["mil"])
            cur["mil_at"] = now_iso()
        if isinstance(snap.get("dtc_count"), (int, float)):
            cur["dtc_count"] = int(snap["dtc_count"])
        for k in ("codes", "pending"):
            if isinstance(snap.get(k), list):
                cur[k] = [str(x)[:8] for x in snap[k]][:50]
        cur["updated_at"] = now_iso()
        cur["source"] = str(snap.get("source") or cur.get("source") or "")[:40]
        self.set_kv("link_snapshot", cur)
        return cur

    def trips(self, limit: int = 100) -> list[dict]:
        return [dict(r) for r in self.conn().execute(
            "SELECT id, key, started, ended, samples, distance_mi, max_speed, max_rpm, max_boost, max_coolant, source "
            "FROM trips ORDER BY started DESC LIMIT ?", (limit,))]

    def trip_samples(self, tid: int) -> list[dict]:
        out = []
        for r in self.conn().execute("SELECT ts, data FROM samples WHERE trip_id=? ORDER BY ts", (tid,)):
            d = json.loads(r["data"])
            d["ts"] = r["ts"]
            out.append(d)
        return out

    def delete_trip(self, tid: int) -> None:
        with self.lock, self.conn() as c:
            if not c.execute("DELETE FROM trips WHERE id=?", (tid,)).rowcount:
                raise ApiError(404, "Trip not found")

    # DTCs
    def add_dtc_event(self, body: dict) -> dict:
        action = body.get("action")
        if action not in ("read", "cleared"):
            raise ApiError(400, "action must be 'read' or 'cleared'")
        codes = [str(x)[:8] for x in (body.get("codes") or []) if isinstance(x, str)][:50]
        pending = [str(x)[:8] for x in (body.get("pending") or []) if isinstance(x, str)][:50]
        odo = num(body.get("odometer"))
        with self.lock, self.conn() as c:
            cur = c.execute(
                "INSERT INTO dtc_events(ts, action, mil, codes, pending, odometer) VALUES(?,?,?,?,?,?)",
                (now_iso(), action, None if body.get("mil") is None else int(bool(body.get("mil"))),
                 json.dumps(codes), json.dumps(pending), int(odo) if odo is not None else None))
        snap = {"codes": codes if action == "read" else [], "pending": pending if action == "read" else [],
                "dtc_count": len(codes) if action == "read" else 0, "source": body.get("source")}
        if action == "cleared":
            snap["mil"] = False
        elif body.get("mil") is not None:
            snap["mil"] = bool(body.get("mil"))
        self.update_snapshot(snap)
        return {"id": cur.lastrowid}

    def dtc_events(self, limit: int = 50) -> list[dict]:
        out = []
        for r in self.conn().execute("SELECT * FROM dtc_events ORDER BY id DESC LIMIT ?", (limit,)):
            d = dict(r)
            d["codes"] = json.loads(d["codes"])
            d["pending"] = json.loads(d["pending"] or "[]")
            out.append(d)
        return out

    # derived "Link" view
    def current_odometer(self) -> tuple[int | None, str]:
        best, src = None, ""
        snap = self.kv("link_snapshot", {}) or {}
        if num(snap.get("odometer")):
            best, src = int(snap["odometer"]), "car"
        row = self.conn().execute("SELECT MAX(odometer) m FROM records").fetchone()
        if row["m"] and (best is None or row["m"] > best):
            best, src = int(row["m"]), "log"
        manual = self.settings().get("odometer_manual")
        if num(manual) and (best is None or int(manual) > best):
            best, src = int(manual), "manual"
        return best, src

    def link(self) -> dict:
        st = self.settings()
        snap = self.kv("link_snapshot", {}) or {}
        odo, odo_src = self.current_odometer()
        today = datetime.now(timezone.utc).date()
        reminders = []
        for rem in st.get("reminders") or []:
            last = self.conn().execute(
                "SELECT date, odometer FROM records WHERE category=? ORDER BY date DESC, COALESCE(odometer,0) DESC LIMIT 1",
                (rem["category"],)).fetchone()
            item = {"category": rem["category"], "miles": rem.get("miles") or 0, "months": rem.get("months") or 0,
                    "last_date": last["date"] if last else None, "last_odometer": last["odometer"] if last else None,
                    "due_odometer": None, "due_date": None, "miles_left": None, "days_left": None, "status": "unknown"}
            if last:
                if item["miles"] and last["odometer"] is not None:
                    item["due_odometer"] = last["odometer"] + item["miles"]
                    if odo is not None:
                        item["miles_left"] = item["due_odometer"] - odo
                if item["months"]:
                    d = parse_date(last["date"])
                    if d:
                        due = add_months(d, item["months"])
                        item["due_date"] = due.isoformat()
                        item["days_left"] = (due - today).days
                status = "ok"
                ml, dl = item["miles_left"], item["days_left"]
                if (ml is not None and ml <= 0) or (dl is not None and dl <= 0):
                    status = "overdue"
                elif (ml is not None and ml <= max(500, item["miles"] * 0.1)) or (dl is not None and dl <= 30):
                    status = "soon"
                item["status"] = status
            reminders.append(item)
        # oil life estimate from the last oil change in the log
        oil = {"percent": None, "basis": "No oil change logged yet"}
        last_oil = next((r for r in reminders if r["category"] == "Oil change"), None)
        if last_oil is None or not last_oil["last_date"]:
            row = self.conn().execute(
                "SELECT date, odometer FROM records WHERE category='Oil change' ORDER BY date DESC LIMIT 1").fetchone()
            last_oil = {"last_date": row["date"], "last_odometer": row["odometer"]} if row else None
        if last_oil and last_oil.get("last_date"):
            pcts, basis = [], []
            mi_int = num(st.get("oil_interval_miles")) or 0
            mo_int = num(st.get("oil_interval_months")) or 0
            if mi_int and odo is not None and last_oil.get("last_odometer") is not None:
                used = max(0, odo - last_oil["last_odometer"])
                pcts.append(1 - used / mi_int)
                basis.append(f"{used:,} of {int(mi_int):,} mi")
            d = parse_date(last_oil["last_date"])
            if mo_int and d:
                days = (today - d).days
                total = (add_months(d, int(mo_int)) - d).days or 1
                pcts.append(1 - days / total)
                basis.append(f"{days} of {total} days")
            if pcts:
                oil = {"percent": max(0, min(100, round(min(pcts) * 100))), "basis": " · ".join(basis),
                       "since": last_oil["last_date"]}
        spend = self.conn().execute(
            "SELECT COUNT(*) n, COALESCE(SUM(cost_total),0) total FROM records").fetchone()
        return {
            "vehicle": st["vehicle"],
            "snapshot": snap,
            "odometer": odo,
            "odometer_source": odo_src,
            "oil_life": oil,
            "reminders": reminders,
            "records": spend["n"],
            "spent_total": round(spend["total"], 2),
            "last_dtc": (self.dtc_events(1) or [None])[0],
        }

    # export
    def export_markdown(self, base_url: str = "", relative: bool = False, tz_offset_min: int = 0) -> str:
        st = self.settings()
        v = st["vehicle"]
        recs = self.list_records()
        link = self.link()
        local_now = datetime.now(timezone.utc) - timedelta(minutes=tz_offset_min)
        name = " ".join(str(x) for x in (v.get("year"), v.get("make"), v.get("model"), v.get("trim")) if x)
        L: list[str] = []
        L.append(f"# 0BIDII Maintenance Log — {name}")
        L.append("")
        if v.get("nickname"):
            L.append(f"**Nickname:** {v['nickname']}  ")
        if v.get("vin"):
            L.append(f"**VIN:** `{v['vin']}`  ")
        L.append(f"**Exported:** {local_now.strftime('%Y-%m-%d %H:%M')}  ")
        if link["odometer"] is not None:
            L.append(f"**Current odometer:** {link['odometer']:,} mi ({link['odometer_source']})  ")
        L.append(f"**Records:** {len(recs)}  ")
        L.append(f"**Total spent:** {money(sum(r['cost_total'] or 0 for r in recs))}")
        L.append("")
        if recs:
            by_cat: dict[str, list] = {}
            for r in recs:
                by_cat.setdefault(r["category"], []).append(r)
            L += ["## Spending by category", "", "| Category | Records | Spent |", "|---|---:|---:|"]
            for cat, rs in sorted(by_cat.items(), key=lambda kv: -sum(x["cost_total"] or 0 for x in kv[1])):
                L.append(f"| {md_cell(cat)} | {len(rs)} | {money(sum(x['cost_total'] or 0 for x in rs))} |")
            L.append("")
        if link["reminders"]:
            L += ["## Service reminders", "", "| Item | Last done | Next due | Status |", "|---|---|---|---|"]
            for r in link["reminders"]:
                last = r["last_date"] or "never logged"
                if r["last_odometer"] is not None:
                    last += f" @ {r['last_odometer']:,} mi"
                due = []
                if r["due_odometer"] is not None:
                    due.append(f"{r['due_odometer']:,} mi")
                if r["due_date"]:
                    due.append(r["due_date"])
                L.append(f"| {md_cell(r['category'])} | {last} | {' or '.join(due) or '—'} | {r['status']} |")
            if link["oil_life"]["percent"] is not None:
                L += ["", f"Estimated oil life: **{link['oil_life']['percent']}%** ({link['oil_life']['basis']})"]
            L.append("")
        L += ["## Records", ""]
        if not recs:
            L.append("_No records yet._")
        for r in recs:
            head = f"### {r['date']} · {r['category']}"
            if r["odometer"] is not None:
                head += f" · {r['odometer']:,} mi"
            L += [head, "", f"**{md_inline(r['title'])}**", ""]
            if r["shop"] or r["diy"]:
                L.append(f"- **Done by:** {'DIY' if r['diy'] else ''}{' — ' if r['diy'] and r['shop'] else ''}{md_inline(r['shop'])}")
            if r["parts"]:
                L.append(f"- **Parts:** {md_inline(r['parts'])}")
            costs = []
            if r["cost_parts"]:
                costs.append(f"parts {money(r['cost_parts'])}")
            if r["cost_labor"]:
                costs.append(f"labor {money(r['cost_labor'])}")
            if r["cost_total"] or costs:
                L.append(f"- **Cost:** {money(r['cost_total'])}" + (f" ({', '.join(costs)})" if costs else ""))
            if r["receipts"]:
                links = []
                for rc in r["receipts"]:
                    if relative:
                        target = f"receipts/{zip_receipt_name(r, rc)}"
                    else:
                        target = f"{base_url}/api/receipts/{rc['id']}/{quote(rc['filename'])}"
                    links.append(f"[{md_inline(rc['filename'])}]({target})")
                L.append(f"- **Receipts:** {', '.join(links)}")
            if r["notes"]:
                L += ["", *[f"> {line}" if line.strip() else ">" for line in r["notes"].splitlines()]]
            L.append("")
        dtcs = self.dtc_events(100)
        if dtcs:
            L += ["## Trouble code history", "", "| When | Action | Codes | Pending | Odometer |", "|---|---|---|---|---:|"]
            for e in dtcs:
                odo_txt = "" if e["odometer"] is None else f"{e['odometer']:,}"
                when = e["ts"][:16].replace("T", " ")
                L.append(f"| {when} UTC | {e['action']} | {', '.join(e['codes']) or '—'} | "
                         f"{', '.join(e['pending']) or '—'} | {odo_txt} |")
            L.append("")
        L.append("---")
        L.append(f"_Generated by 0BIDII v{VERSION}_")
        return "\n".join(L) + "\n"

    def export_zip(self, tz_offset_min: int = 0) -> bytes:
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
            z.writestr("0BIDII-maintenance-log.md", self.export_markdown(relative=True, tz_offset_min=tz_offset_min))
            for r in self.list_records():
                for rc in r["receipts"]:
                    row, path = self.receipt(rc["id"])
                    z.write(path, f"receipts/{zip_receipt_name(r, rc)}")
            z.writestr("records.json", json.dumps(self.list_records(), indent=2))
        return buf.getvalue()


# ---------------------------------------------------------------- helpers


def num(v):
    if isinstance(v, bool):
        return None
    if isinstance(v, (int, float)):
        return v if v == v and abs(v) != float("inf") else None
    if isinstance(v, str) and v.strip():
        try:
            f = float(v.replace(",", ""))
            return f if f == f else None
        except ValueError:
            return None
    return None


def money(v) -> str:
    return f"${(v or 0):,.2f}"


def md_inline(s: str) -> str:
    return (s or "").replace("\n", " ").replace("|", "\\|").strip()


def md_cell(s: str) -> str:
    return md_inline(s)


def safe_filename(name: str) -> str:
    name = unquote(name or "").replace("\\", "/").split("/")[-1]
    name = re.sub(r"[^\w.\- ()]+", "_", name).strip(" ._")
    return name[:120]


def zip_receipt_name(rec: dict, rc: dict) -> str:
    return f"{rec['date']}_{rec['id']}_{rc['id']}_{safe_filename(rc['filename']).replace(' ', '_')}"


def parse_date(s):
    try:
        return datetime.strptime(str(s)[:10], "%Y-%m-%d").date()
    except (TypeError, ValueError):
        return None


def add_months(d, months: int):
    m = d.month - 1 + int(months)
    y, m = d.year + m // 12, m % 12 + 1
    import calendar

    return d.replace(year=y, month=m, day=min(d.day, calendar.monthrange(y, m)[1]))


def clean_record(b: dict) -> dict:
    if not isinstance(b, dict):
        raise ApiError(400, "Expected a JSON object")
    date = str(b.get("date") or "").strip()[:10]
    if not parse_date(date):
        raise ApiError(400, "Date must be YYYY-MM-DD")
    title = str(b.get("title") or "").strip()
    category = str(b.get("category") or "").strip() or "Other"
    if not title:
        title = category
    odo = num(b.get("odometer"))
    if odo is not None and not (0 <= odo < 2_000_000):
        raise ApiError(400, "Odometer looks off")
    cp, cl = num(b.get("cost_parts")) or 0, num(b.get("cost_labor")) or 0
    total = num(b.get("cost_total"))
    if total is None or (total == 0 and (cp or cl)):
        total = cp + cl
    return {
        "date": date, "odometer": int(odo) if odo is not None else None, "category": category[:60],
        "title": title[:200], "parts": str(b.get("parts") or "")[:2000], "shop": str(b.get("shop") or "")[:200],
        "cost_parts": round(cp, 2), "cost_labor": round(cl, 2), "cost_total": round(total, 2),
        "diy": 1 if b.get("diy") else 0, "notes": str(b.get("notes") or "")[:10000],
    }


def clean_setting(k, v, cur):
    if k == "vehicle":
        if not isinstance(v, dict):
            raise ApiError(400, "vehicle must be an object")
        out = dict(cur)
        for f in ("make", "model", "trim", "vin", "nickname"):
            if f in v:
                out[f] = str(v[f] or "")[:60]
        if "year" in v:
            out["year"] = int(num(v["year"]) or 0) or None
        return out
    if k in ("odometer_manual", "oil_interval_miles", "oil_interval_months"):
        n = num(v)
        return int(n) if n is not None and n >= 0 else None
    if k == "reminders":
        if not isinstance(v, list):
            raise ApiError(400, "reminders must be a list")
        out = []
        for r in v[:30]:
            if isinstance(r, dict) and str(r.get("category") or "").strip():
                out.append({"category": str(r["category"]).strip()[:60],
                            "miles": int(num(r.get("miles")) or 0), "months": int(num(r.get("months")) or 0)})
        return out
    if k == "units":
        return "metric" if v == "metric" else "imperial"
    return v


# ---------------------------------------------------------------- HTTP


def make_handler(store: Store, web_dir: Path, password: str):
    token = hmac.new(store.secret, ("login:" + password).encode(), hashlib.sha256).hexdigest() if password else ""
    fail_times: list[float] = []

    class Handler(BaseHTTPRequestHandler):
        server_version = f"0BIDII/{VERSION}"
        protocol_version = "HTTP/1.1"

        def log_message(self, fmt, *args):  # quieter access log
            if os.environ.get("OBIDII_ACCESS_LOG"):
                log.info("%s %s", self.address_string(), fmt % args)

        # plumbing
        def send_bytes(self, status: int, data: bytes, ctype: str, headers: dict | None = None):
            self.send_response(status)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(data)))
            self.send_header("X-Content-Type-Options", "nosniff")
            self.send_header("Referrer-Policy", "same-origin")
            for k, v in (headers or {}).items():
                self.send_header(k, v)
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(data)

        def json(self, obj, status: int = 200, headers: dict | None = None):
            self.send_bytes(status, json.dumps(obj).encode(), "application/json",
                            {"Cache-Control": "no-store", **(headers or {})})

        def body_bytes(self, limit: int) -> bytes:
            n = int(self.headers.get("Content-Length") or 0)
            if n > limit:
                raise ApiError(413, f"Too big (max {limit // (1024 * 1024)} MB)")
            return self.rfile.read(n) if n else b""

        def body_json(self) -> dict:
            raw = self.body_bytes(MAX_JSON)
            try:
                return json.loads(raw or b"{}")
            except json.JSONDecodeError:
                raise ApiError(400, "Invalid JSON")

        def authed(self) -> bool:
            if not password:
                return True
            cookie = self.headers.get("Cookie") or ""
            m = re.search(r"(?:^|;\s*)obidii=([0-9a-f]{64})", cookie)
            return bool(m and hmac.compare_digest(m.group(1), token))

        def base_url(self) -> str:
            host = self.headers.get("Host") or "localhost"
            scheme = "https" if isinstance(self.connection, ssl.SSLSocket) or \
                self.headers.get("X-Forwarded-Proto") == "https" else "http"
            return f"{scheme}://{host}"

        # dispatch
        def do_HEAD(self):
            self.do_GET()

        def do_GET(self):
            self.route("GET")

        def do_POST(self):
            self.route("POST")

        def do_PUT(self):
            self.route("PUT")

        def do_DELETE(self):
            self.route("DELETE")

        def route(self, method: str):
            url = urlparse(self.path)
            path = url.path
            qs = {k: v[-1] for k, v in parse_qs(url.query).items()}
            try:
                if path.startswith("/api/"):
                    if method in ("POST", "PUT", "DELETE"):
                        origin = self.headers.get("Origin")
                        if origin and urlparse(origin).netloc != (self.headers.get("Host") or ""):
                            raise ApiError(403, "Cross-site request blocked")
                    return self.api(method, path[5:], qs)
                if method not in ("GET", "HEAD"):
                    raise ApiError(405, "Method not allowed")
                return self.static(path)
            except ApiError as e:
                if path.startswith("/api/"):
                    self.json({"error": e.message}, e.status)
                else:
                    self.send_bytes(e.status, e.message.encode(), "text/plain; charset=utf-8")
            except (BrokenPipeError, ConnectionResetError):
                pass
            except Exception:  # noqa: BLE001
                log.exception("Unhandled error on %s %s", method, path)
                try:
                    self.json({"error": "Server error (check the container log)"}, 500)
                except Exception:  # noqa: BLE001
                    pass

        def static(self, path: str):
            if path in ("", "/"):
                path = "/index.html"
            rel = unquote(path).lstrip("/")
            target = (web_dir / rel).resolve()
            if web_dir.resolve() not in target.parents or not target.is_file():
                if "." not in rel.rsplit("/", 1)[-1]:  # client-side route: serve the app
                    target = web_dir / "index.html"
                else:
                    raise ApiError(404, "Not found")
            ctype = mimetypes.guess_type(target.name)[0] or "application/octet-stream"
            if target.suffix == ".webmanifest":
                ctype = "application/manifest+json"
            if ctype.startswith("text/") or ctype in ("application/javascript", "application/json"):
                ctype += "; charset=utf-8"
            cache = "no-cache" if target.suffix in (".html", ".js", ".css", ".webmanifest") else "max-age=86400"
            headers = {"Cache-Control": cache}
            if target.name == "sw.js":
                headers["Service-Worker-Allowed"] = "/"
            self.send_bytes(200, target.read_bytes(), ctype, headers)

        def api(self, method: str, p: str, qs: dict):
            if p == "status" and method in ("GET", "HEAD"):
                return self.json({"app": APP_ID, "version": VERSION, "auth": bool(password),
                                  "authed": self.authed(), "categories": CATEGORIES,
                                  "https": isinstance(self.connection, ssl.SSLSocket)
                                  or self.headers.get("X-Forwarded-Proto") == "https"})
            if p == "login" and method == "POST":
                if not password:
                    return self.json({"ok": True})
                now = time.monotonic()
                fail_times[:] = [t for t in fail_times if now - t < 60]
                if len(fail_times) >= 10:
                    raise ApiError(429, "Too many tries. Wait a minute.")
                b = self.body_json()
                if not hmac.compare_digest(str(b.get("password") or "").encode(), password.encode()):
                    fail_times.append(now)
                    raise ApiError(401, "Wrong password")
                secure = "; Secure" if isinstance(self.connection, ssl.SSLSocket) else ""
                return self.json({"ok": True}, headers={
                    "Set-Cookie": f"obidii={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age=31536000{secure}"})
            if p == "logout" and method == "POST":
                return self.json({"ok": True}, headers={"Set-Cookie": "obidii=; Path=/; Max-Age=0"})
            if not self.authed():
                raise ApiError(401, "Login required")

            parts = p.strip("/").split("/")
            # settings
            if parts == ["settings"]:
                if method == "GET":
                    return self.json(store.settings())
                if method == "PUT":
                    return self.json(store.put_settings(self.body_json()))
            # records
            if parts[0] == "records":
                if len(parts) == 1:
                    if method == "GET":
                        return self.json(store.list_records(qs.get("q", ""), qs.get("category", "")))
                    if method == "POST":
                        return self.json(store.save_record(self.body_json()), 201)
                rid = int_or_404(parts[1]) if len(parts) > 1 else None
                if len(parts) == 2:
                    if method == "GET":
                        return self.json(store.get_record(rid))
                    if method == "PUT":
                        return self.json(store.save_record(self.body_json(), rid))
                    if method == "DELETE":
                        store.delete_record(rid)
                        return self.json({"ok": True})
                if len(parts) == 3 and parts[2] == "receipts" and method == "POST":
                    data = self.body_bytes(MAX_UPLOAD)
                    name = qs.get("filename") or self.headers.get("X-Filename") or "receipt"
                    return self.json(store.add_receipt(rid, name, self.headers.get("Content-Type", ""), data), 201)
            # receipts
            if parts[0] == "receipts" and len(parts) >= 2:
                rcid = int_or_404(parts[1])
                if method in ("GET", "HEAD"):
                    row, path = store.receipt(rcid)
                    disp = "attachment" if qs.get("download") else "inline"
                    fn = row["filename"]
                    return self.send_bytes(200, path.read_bytes(), row["mime"], {
                        "Cache-Control": "private, max-age=86400",
                        "Content-Disposition": f"{disp}; filename=\"{ascii_name(fn)}\"; filename*=UTF-8''{quote(fn)}",
                        "Content-Security-Policy": "default-src 'none'; img-src 'self'; style-src 'unsafe-inline'; sandbox",
                    })
                if method == "DELETE":
                    store.delete_receipt(rcid)
                    return self.json({"ok": True})
            # exports
            if parts == ["export.md"] and method in ("GET", "HEAD"):
                tzo = int(num(qs.get("tzo")) or 0)
                md = store.export_markdown(self.base_url(), tz_offset_min=tzo).encode()
                stamp = (datetime.now(timezone.utc) - timedelta(minutes=tzo)).strftime("%Y-%m-%d")
                return self.send_bytes(200, md, "text/markdown; charset=utf-8", {
                    "Content-Disposition": f'attachment; filename="0BIDII-maintenance-log-{stamp}.md"',
                    "Cache-Control": "no-store"})
            if parts == ["export.zip"] and method in ("GET", "HEAD"):
                tzo = int(num(qs.get("tzo")) or 0)
                stamp = (datetime.now(timezone.utc) - timedelta(minutes=tzo)).strftime("%Y-%m-%d")
                return self.send_bytes(200, store.export_zip(tzo), "application/zip", {
                    "Content-Disposition": f'attachment; filename="0BIDII-maintenance-log-{stamp}.zip"',
                    "Cache-Control": "no-store"})
            # link / telemetry
            if parts == ["link"] and method == "GET":
                return self.json(store.link())
            if parts == ["snapshot"] and method == "POST":
                return self.json(store.update_snapshot(self.body_json()))
            if parts == ["telemetry"] and method == "POST":
                return self.json(store.ingest(self.body_json()))
            if parts[0] == "trips":
                if len(parts) == 1 and method == "GET":
                    return self.json(store.trips(int(num(qs.get("limit")) or 100)))
                tid = int_or_404(parts[1]) if len(parts) > 1 else None
                if len(parts) == 2 and method == "DELETE":
                    store.delete_trip(tid)
                    return self.json({"ok": True})
                if len(parts) == 2 and method == "GET":
                    return self.json(store.trip_samples(tid))
                if len(parts) == 3 and parts[2] == "csv" and method in ("GET", "HEAD"):
                    return self.send_bytes(200, trip_csv(store.trip_samples(tid)), "text/csv; charset=utf-8", {
                        "Content-Disposition": f'attachment; filename="0BIDII-trip-{tid}.csv"'})
            if parts == ["dtc"]:
                if method == "GET":
                    return self.json(store.dtc_events(int(num(qs.get("limit")) or 50)))
                if method == "POST":
                    return self.json(store.add_dtc_event(self.body_json()), 201)
            if parts[0] == "hunt":
                if len(parts) == 1:
                    if method == "GET":
                        return self.json(store.hunt())
                    if method == "PUT":
                        return self.json(store.put_hunt(self.body_json()))
                if parts == ["hunt", "samples"]:
                    if method == "GET":
                        return self.json(store.hunt_samples())
                    if method == "POST":
                        return self.json(store.add_hunt_samples(self.body_json()))
                    if method == "DELETE":
                        store.clear_hunt_samples()
                        return self.json({"ok": True})
            raise ApiError(404, "Unknown API route")

    return Handler


def int_or_404(s: str) -> int:
    if not s.isdigit():
        raise ApiError(404, "Not found")
    return int(s)


def ascii_name(s: str) -> str:
    return re.sub(r"[^A-Za-z0-9._ ()-]", "_", s)


def trip_csv(samples: list[dict]) -> bytes:
    """Trip samples as CSV. Headers carry units (speed_mph, boost_psi...). Only columns with data
    are included. A blank cell means that reading wasn't taken in that sample; gap_s marks a hole
    in the recording (seconds since the previous sample)."""
    present = {k for s in samples for k in s if k != "ts"}
    known = dict(CSV_COLUMNS)
    keys = [k for k, _ in CSV_COLUMNS if k in present] + sorted(present - known.keys())
    out = [",".join(["time"] + [known.get(k, k) for k in keys])]
    for s in samples:
        t = datetime.fromtimestamp(s["ts"], timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")
        out.append(",".join([t] + ["" if s.get(k) is None else f"{s[k]:g}" for k in keys]))
    return ("\n".join(out) + "\n").encode()


def run():
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s %(message)s")
    data_dir = Path(os.environ.get("OBIDII_DATA", "/data"))
    web_dir = Path(os.environ.get("OBIDII_WEB") or Path(__file__).resolve().parent / "web")
    port = int(os.environ.get("OBIDII_PORT", "8780"))
    tls_port = int(os.environ.get("OBIDII_TLS_PORT", "8781"))
    password = os.environ.get("OBIDII_PASSWORD", "")
    data_dir.mkdir(parents=True, exist_ok=True)
    store = Store(data_dir)
    handler = make_handler(store, web_dir, password)

    servers = [ThreadingHTTPServer(("0.0.0.0", port), handler)]
    log.info("0BIDII %s on http://0.0.0.0:%d  (data: %s)%s", VERSION, port, data_dir,
             "  [password on]" if password else "")
    cert, key = data_dir / "tls" / "cert.pem", data_dir / "tls" / "key.pem"
    if cert.is_file() and key.is_file():
        try:
            ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            ctx.load_cert_chain(cert, key)
            https = ThreadingHTTPServer(("0.0.0.0", tls_port), handler)
            https.socket = ctx.wrap_socket(https.socket, server_side=True)
            servers.append(https)
            log.info("HTTPS on https://0.0.0.0:%d (cert: %s)", tls_port, cert)
        except (OSError, ssl.SSLError) as e:
            log.error("TLS cert found but could not start HTTPS: %s", e)
    for s in servers:
        s.daemon_threads = True
    for s in servers[1:]:
        threading.Thread(target=s.serve_forever, daemon=True).start()
    try:
        servers[0].serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    run()
