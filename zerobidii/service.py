"""Clearing codes, resetting modules and expert writes, behind safety checks.

Every action goes through the same steps:

1. Preflight, read live from the car right before sending:
   - vehicle speed is 0 (the car is stopped)
   - engine speed is 0 (ignition on, engine off)
   - battery is at least 12.0 V (a sagging battery mid-write can corrupt a module)
   If a check can't be read, it counts as failed.
2. A typed confirmation word: CLEAR, RESET or WRITE.
3. A backup of codes, freeze frame and readiness before clearing.
4. One single-use WritePermit for exactly one request (see elm327.WritePermit).
5. An audit line in ~/0BIDII/service/log.jsonl, refused attempts included.

Claude's connector never gets these: only a person at the app or terminal can run them.
"""

from __future__ import annotations

import json
import time
from dataclasses import asdict, dataclass
from datetime import datetime

from .elm327 import (NEGATIVE_RESPONSES, NEVER_SERVICES, READ_ONLY_SERVICES, WRITE_SERVICES, SafetyBlock,
                     WritePermit, describe_service, parse_header)

MIN_VOLTS = 12.0

CONFIRM = {"clear": "CLEAR", "reset": "RESET", "write": "WRITE"}

RESET_TYPES = {"hard": (0x01, "Hard reset (like a power cycle)"),
               "key": (0x02, "Key off/on reset"),
               "soft": (0x03, "Soft reset (restart the software)")}

MODULES = {"ecm": "Engine computer (PCM)", "all": "Every module that listens to OBD requests"}

CLEAR_WARNING = (
    "Clearing turns off the check-engine light and erases the stored codes and freeze-frame data. "
    "It also resets the readiness monitors: until you've driven enough for them to finish (often "
    "50 to 100 miles of mixed driving), the car will fail an emissions inspection. If the fault is "
    "still there, the code and the light come back. Permanent codes can't be cleared by any scan "
    "tool; the car removes them once it confirms the repair."
)


class ServiceRefused(SafetyBlock):
    """A clear/reset/write was refused; .checks says which safety check failed."""

    def __init__(self, message: str, checks: list | None = None):
        super().__init__(message)
        self.checks = checks or []


@dataclass
class Check:
    name: str
    ok: bool
    detail: str


def _log_dir():
    from . import session as session_mod

    d = session_mod.DATA_DIR / "service"
    d.mkdir(parents=True, exist_ok=True)
    return d


def audit(event: dict) -> None:
    line = {"time": datetime.now().isoformat(timespec="seconds")} | event
    with open(_log_dir() / "log.jsonl", "a", encoding="utf-8") as f:
        f.write(json.dumps(line) + "\n")


def history(limit: int = 30) -> list[dict]:
    path = _log_dir() / "log.jsonl"
    if not path.exists():
        return []
    out = []
    for line in path.read_text(encoding="utf-8").splitlines()[-limit:]:
        try:
            out.append(json.loads(line))
        except ValueError:
            continue
    return out[::-1]


def preflight(session) -> list[Check]:
    """Read the car right now and report whether it's safe to change anything."""
    vals = session.read(["speed_mph", "rpm"])
    speed, rpm = vals.get("speed_mph"), vals.get("rpm")
    volts = session.elm.voltage() if session.elm else None
    return [
        Check("Car stopped", speed is not None and speed < 0.5,
              "couldn't read vehicle speed" if speed is None else f"{speed:.0f} mph"),
        Check("Engine off, ignition on", rpm is not None and rpm < 50,
              "couldn't read engine speed" if rpm is None else
              ("engine off" if rpm < 50 else f"engine running at {rpm:.0f} rpm: turn it off, leave the ignition on")),
        Check(f"Battery {MIN_VOLTS:.1f} V or more", volts is not None and volts >= MIN_VOLTS,
              "couldn't read battery voltage" if volts is None else f"{volts:.1f} V"),
    ]


def _approve(session, action: str, confirm: str | None, service: int, what: str) -> WritePermit:
    if not session.connected:
        raise ServiceRefused("Not connected to the car.")
    word = CONFIRM[action]
    checks = preflight(session)
    failed = [c for c in checks if not c.ok]
    entry = {"action": action, "what": what, "checks": [asdict(c) for c in checks], "mock": session.mock}
    if failed:
        audit(entry | {"result": "refused", "why": "safety check failed"})
        raise ServiceRefused("Not safe yet: " + "; ".join(f"{c.name} ({c.detail})" for c in failed), checks)
    if (confirm or "").strip().upper() != word:
        audit(entry | {"result": "refused", "why": "not confirmed"})
        raise ServiceRefused(f"Type {word} to confirm.", checks)
    return WritePermit(service, what)


def _replies(replies) -> list[dict]:
    out = []
    for r in replies:
        item = {"module": r.module, "header": r.header, "hex": r.payload.hex(" ").upper(), "ok": r.positive}
        if not r.positive and r.negative_code is not None:
            item["error"] = NEGATIVE_RESPONSES.get(r.negative_code, f"negative response 0x{r.negative_code:02X}")
        out.append(item)
    return out


def _backup(session) -> str:
    """Codes, freeze frame and readiness before a clear, so nothing is lost for good."""
    snap: dict = {"time": datetime.now().isoformat(timespec="seconds"), "vin": session.vin}
    try:
        snap["codes"] = session.trouble_codes()
    except Exception as exc:  # noqa: BLE001
        snap["codes_error"] = str(exc)
    for label, svc, data in (("readiness_0101", 0x01, b"\x01"), ("freeze_frame_dtc_0202", 0x02, b"\x02\x00")):
        try:
            snap[label] = [r.payload.hex(" ").upper() for r in session.elm.query(svc, data, target="functional")]
        except Exception as exc:  # noqa: BLE001
            snap[label] = f"error: {exc}"
    path = _log_dir() / f"{datetime.now():%Y%m%d-%H%M%S}-before-clear.json"
    path.write_text(json.dumps(snap, indent=2), encoding="utf-8")
    return str(path)


# ---------------------------------------------------------------------- actions


def clear_codes(session, confirm: str | None) -> dict:
    permit = _approve(session, "clear", confirm, 0x04, "clear trouble codes (all OBD modules)")
    backup = _backup(session)
    replies = session.elm.write(0x04, b"", target="functional", permit=permit, timeout=8.0)
    ok = any(r.positive for r in replies)
    time.sleep(0.5)
    try:
        after = session.trouble_codes()
    except Exception:  # noqa: BLE001
        after = None
    result = {"ok": ok, "replies": _replies(replies), "backup": backup, "codes_after": after,
              "note": CLEAR_WARNING}
    audit({"action": "clear", "what": "0x04 functional", "result": "sent", "ok": ok, "replies": result["replies"],
           "backup": backup, "mock": session.mock})
    return result


def reset_module(session, module: str, kind: str, confirm: str | None) -> dict:
    if kind not in RESET_TYPES:
        raise ServiceRefused(f"Reset type must be one of {', '.join(RESET_TYPES)}.")
    target = {"ecm": "ecm", "all": "functional"}.get(module)
    if target is None:
        target = parse_header(module, session.elm.id_bits if session.elm else None)
    sub, label = RESET_TYPES[kind]
    what = f"{label} of {MODULES.get(module, 'module ' + module)}"
    permit = _approve(session, "reset", confirm, 0x11, what)
    replies = session.elm.write(0x11, bytes([sub]), target=target, permit=permit, timeout=6.0)
    ok = any(r.positive for r in replies)
    result = {"ok": ok, "replies": _replies(replies),
              "note": "The module restarts now. Give it a few seconds; the dash may show gaps while it comes back."}
    audit({"action": "reset", "what": what, "target": target, "result": "sent", "ok": ok,
           "replies": result["replies"], "mock": session.mock})
    return result


def parse_raw(text: str) -> bytes:
    h = text.strip().replace(" ", "").replace(":", "")
    try:
        data = bytes.fromhex(h)
    except ValueError as exc:
        raise ServiceRefused(f"{text!r} isn't hex. Example: 2E 12 34 01") from exc
    if not data:
        raise ServiceRefused("Enter at least a service byte, e.g. 3E 00.")
    return data


def explain(text: str) -> dict:
    """What a raw request would do, before anything is sent."""
    data = parse_raw(text)
    sid = data[0]
    kind = ("read" if sid in READ_ONLY_SERVICES else "write" if sid in WRITE_SERVICES
            else "blocked" if sid in NEVER_SERVICES else "unknown")
    return {"service": f"0x{sid:02X}", "name": describe_service(sid), "kind": kind,
            "allowed": kind in ("read", "write"), "bytes": data.hex(" ").upper()}


def raw_request(session, header: str, text: str, confirm: str | None) -> dict:
    """Expert console: one raw request to one module header. Reads skip the confirm."""
    if not session.connected:
        raise ServiceRefused("Not connected to the car.")
    data = parse_raw(text)
    sid, args = data[0], data[1:]
    target = header.strip() or "ecm"
    if target not in ("ecm", "functional"):
        target = parse_header(target, session.elm.id_bits)
    if sid in READ_ONLY_SERVICES:
        replies = session.elm.query(sid, args, target=target, timeout=3.0)
    elif sid in NEVER_SERVICES:
        audit({"action": "write", "what": data.hex(" ").upper(), "target": target, "result": "refused",
               "why": NEVER_SERVICES[sid], "mock": session.mock})
        raise ServiceRefused(f"0x{sid:02X} ({NEVER_SERVICES[sid]}) is never sent by this app.")
    elif sid in WRITE_SERVICES:
        what = f"{data.hex(' ').upper()} to {target} ({WRITE_SERVICES[sid]})"
        permit = _approve(session, "write", confirm, sid, what)
        replies = session.elm.write(sid, args, target=target, permit=permit)
        audit({"action": "write", "what": what, "target": target, "result": "sent",
               "ok": any(r.positive for r in replies), "replies": _replies(replies), "mock": session.mock})
    else:
        raise ServiceRefused(f"Service 0x{sid:02X} isn't one this app knows, so it won't send it.")
    return {"ok": any(r.positive for r in replies), "replies": _replies(replies),
            "explain": explain(text), "no_reply": not replies}


def info() -> dict:
    return {
        "confirm_words": CONFIRM, "reset_types": {k: v[1] for k, v in RESET_TYPES.items()}, "modules": MODULES,
        "clear_warning": CLEAR_WARNING, "min_volts": MIN_VOLTS,
        "write_services": {f"0x{k:02X}": v for k, v in WRITE_SERVICES.items()},
        "never_services": {f"0x{k:02X}": v for k, v in NEVER_SERVICES.items()},
    }
