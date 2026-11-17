"""Hunt for Honda's real oil-life number. Read-only.

Honda's Maintenance Minder % lives somewhere in the engine computer or the gauge
cluster as a manufacturer data identifier (DID). Nobody has published where it is for
the 11th-gen Civic, so this finds it in three steps:

1. sweep()     read every DID from a module. Only ever sends "22 <hi> <lo>": no session
               changes, no security access, nothing that writes. Resumable, and it stops
               if the battery sags (a long sweep is done with ignition ON, engine OFF).
2. snapshot()  re-read just the DIDs that answered, noting what the dash says.
3. rank()      with snapshots at 2+ different dash readings, score every byte and 16-bit
               word against the dash % under common scalings. A byte that equals the
               dash % every time is almost certainly it.

Candidate modules (29-bit Honda diagnostic IDs, per the openpilot project's Honda ECU
list): PGM-FI engine computer 18DA10F1, gauge cluster 18DA60F1. The 11-bit 7E0 also
reaches the engine computer.
"""

from __future__ import annotations

import json
import re
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

from .reader import Reader

MODULES = {
    "engine": "18DA10F1",
    "meter": "18DA60F1",
    "engine-11bit": "7E0",
}

BATTERY_FLOOR_V = 12.2
CHECK_BATTERY_EVERY = 200
GIVE_UP_AFTER_SILENT = 64      # this many timeouts in a row = the module isn't there
SAVE_EVERY = 100

SCALES: dict[str, Callable[[int], float]] = {
    "byte = %": lambda x: float(x),
    "byte x 100/255": lambda x: x * 100 / 255,
    "byte / 2": lambda x: x / 2,
    "word / 10": lambda x: x / 10,
    "word / 100": lambda x: x / 100,
    "word x 100/65535": lambda x: x * 100 / 65535,
}


def check_header(h: str) -> str:
    """Only plain diagnostic request headers: 11-bit 7xx or 29-bit 18DAxxF1."""
    h = h.strip().upper().replace(" ", "")
    if h in MODULES.values() or re.fullmatch(r"7[0-9A-F]{2}", h) or re.fullmatch(r"18DA[0-9A-F]{2}F1", h):
        return h
    raise ValueError(f"Not a diagnostic header this tool will use: {h!r}")


def module_header(name_or_header: str) -> str:
    return check_header(MODULES.get(name_or_header, name_or_header))


@dataclass
class SweepResult:
    header: str
    found: dict[int, str]     # DID -> hex payload
    next_did: int             # where to resume
    finished: bool
    stopped_reason: str | None = None


def _state_path(folder: Path, header: str) -> Path:
    return folder / f"sweep-{header}.json"


def load_sweep(folder: Path, header: str) -> dict:
    try:
        return json.loads(_state_path(folder, header).read_text())
    except (OSError, ValueError):
        return {}


def _save(folder: Path, header: str, found: dict[int, str], nxt: int, end: int, finished: bool) -> None:
    folder.mkdir(parents=True, exist_ok=True)
    _state_path(folder, header).write_text(json.dumps({
        "header": header, "next": nxt, "end": end, "finished": finished,
        "found": {f"{k:04X}": v for k, v in sorted(found.items())},
    }, indent=1))


def sweep(r: Reader, header: str, folder: Path, start: int = 0x0000, end: int = 0xFFFF,
          progress: Callable[[int, int, int], None] | None = None,
          should_stop: Callable[[], bool] | None = None) -> SweepResult:
    """Read every DID from start..end on one module, saving progress as it goes."""
    header = check_header(header)
    prev = load_sweep(folder, header)
    found = {int(k, 16): v for k, v in prev.get("found", {}).items()}
    did = max(start, int(prev.get("next", start))) if prev.get("end", end) == end else start
    silent, n = 0, 0
    while did <= end:
        if should_stop and should_stop():
            _save(folder, header, found, did, end, False)
            return SweepResult(header, found, did, False, "stopped by you")
        if n % CHECK_BATTERY_EVERY == 0:
            v = r.battery_volts()
            if v is not None and v < BATTERY_FLOOR_V:
                _save(folder, header, found, did, end, False)
                return SweepResult(header, found, did, False,
                                   f"battery dropped to {v:.1f} V (stops below {BATTERY_FLOOR_V} V). "
                                   "Start the engine for a few minutes, then resume")
        rep = r.read_did(header, did)
        n += 1
        if rep.timeout:
            silent += 1
            if silent >= GIVE_UP_AFTER_SILENT and not found:
                _save(folder, header, found, did, end, False)
                return SweepResult(header, found, did, False, f"module {header} isn't answering")
        else:
            silent = 0
            if rep.ok:
                found[did] = rep.data.hex().upper()
        did += 1
        if n % SAVE_EVERY == 0:
            _save(folder, header, found, did, end, False)
        if progress:
            progress(did, end, len(found))
    _save(folder, header, found, did, end, True)
    return SweepResult(header, found, did, True)


def snapshot(r: Reader, header: str, dids, dash_pct: float) -> dict:
    """Re-read the DIDs that answered, tagged with the dash oil life % right now."""
    header = check_header(header)
    values = {}
    for did in dids:
        rep = r.read_did(header, did)
        if rep.ok:
            values[f"{did:04X}"] = rep.data.hex().upper()
    return {"header": header, "t": time.time(), "dash_pct": float(dash_pct), "values": values}


def rank(snaps: list[dict], top: int = 15) -> list[dict]:
    """Score every byte / 16-bit word against the dash % under each scaling.
    Lower error = better.

    Needs at least two snapshots with different dash %. A position only counts if it
    changes between snapshots whose dash % differs."""
    snaps = [s for s in snaps if s.get("values")]
    if len({s["dash_pct"] for s in snaps}) < 2:
        raise ValueError("Need snapshots at two or more different dash oil-life readings")
    dids = set.intersection(*(set(s["values"]) for s in snaps))
    out = []
    for did in dids:
        blobs = [bytes.fromhex(s["values"][did]) for s in snaps]
        n = min(len(b) for b in blobs)
        for off in range(n):
            for width in (1, 2):
                if off + width > n:
                    continue
                raws = [int.from_bytes(b[off:off + width], "big") for b in blobs]
                if len(set(raws)) < 2:
                    continue
                for name, f in SCALES.items():
                    if (width == 1) != name.startswith("byte"):
                        continue
                    vals = [f(x) for x in raws]
                    if any(v < 0 or v > 100.5 for v in vals):
                        continue
                    err = sum(abs(v - s["dash_pct"]) for v, s in zip(vals, snaps)) / len(snaps)
                    out.append({"header": snaps[0]["header"], "did": did, "offset": off, "width": width,
                                "scale": name, "values": [round(v, 1) for v in vals],
                                "dash": [s["dash_pct"] for s in snaps], "mean_error": round(err, 2)})
    out.sort(key=lambda c: (c["mean_error"], c["width"]))
    return out[:top]


def read_with_recipe(r: Reader, recipe: dict) -> float | None:
    """Once a candidate is confirmed, this is how Link reads the real number."""
    rep = r.read_did(check_header(recipe["header"]), int(recipe["did"], 16))
    if not rep.ok or len(rep.data) < recipe["offset"] + recipe["width"]:
        return None
    raw = int.from_bytes(rep.data[recipe["offset"]:recipe["offset"] + recipe["width"]], "big")
    return round(SCALES[recipe["scale"]](raw), 1)
