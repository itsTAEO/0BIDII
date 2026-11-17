"""Claude Desktop connector (MCP server) for 0BIDII.

Claude Desktop launches this over stdio. Nothing may be printed to stdout
except MCP traffic, so all logging goes to stderr.
"""

from __future__ import annotations

import logging
import sys

try:  # MCP Python SDK 2.x
    from mcp.server.mcpserver import MCPServer as _Server
except ImportError:  # SDK 1.x
    from mcp.server.fastmcp import FastMCP as _Server

from . import env
from .elm327 import list_serial_ports
from .pids import BY_KEY, DERIVED, READINGS
from .session import Session
from .session import summarize_log as _summarize

logging.basicConfig(stream=sys.stderr, level=logging.INFO, format="0bidii: %(message)s")

INSTRUCTIONS = """\
Tools for reading live data from the user's 2023 Honda Civic Si through a Veepeak
OBDCheck BLE (ELM327) adapter. Every tool here is READ-ONLY by design: you cannot
clear codes, reset modules or write anything. The user can do those themselves in the
0BIDII window (Service) or with `0bidii clear-codes` / `reset-module` / `send` in a
terminal, behind safety checks (car stopped, engine off, ignition on, battery 12 V+)
and a typed confirmation. If clearing makes sense, say so and point them there, and
mention that clearing resets readiness monitors (an emissions inspection will fail
until they finish). Typical flow: connect -> snapshot / read_values -> start_logging for a
drive -> stop_logging -> summarize_log. Readings marked confirmed_on_11th_gen=false
came from forum posts about other Hondas; treat their values with suspicion until a
discovery run shows they track reality. The 1.5T has no oil temperature sensor.
Never encourage the user to look at the screen while driving; logging runs
hands-free and can be reviewed after parking.
"""

mcp = _Server("0bidii", instructions=INSTRUCTIONS)
session = Session()


def _guard(fn):
    """Turn exceptions into a readable error dict instead of a crashed tool."""
    import functools

    @functools.wraps(fn)
    def wrapper(*args, **kwargs):
        try:
            return fn(*args, **kwargs)
        except Exception as exc:  # noqa: BLE001
            return {"error": type(exc).__name__, "message": str(exc)}

    return wrapper


@mcp.tool()
@_guard
def list_ports() -> dict:
    """List serial ports on this computer and flag the one that looks like the OBD adapter."""
    return {"ports": list_serial_ports(), "default_port": env("PORT")}


@mcp.tool()
@_guard
def connect(port: str | None = None, mock: bool = False) -> dict:
    """Connect to the car. Leave port empty to auto-detect (or use OBIDI_PORT).
    Set mock=true to use a simulated Civic Si for testing without the car."""
    return session.connect(port=port, mock=mock or env("MOCK") == "1")


@mcp.tool()
@_guard
def disconnect() -> dict:
    """Stop any logging and release the adapter."""
    session.disconnect()
    return {"connected": False}


@mcp.tool()
@_guard
def vehicle_info() -> dict:
    """VIN, adapter, protocol, battery voltage, and which readings this car answers."""
    return session.info()


@mcp.tool()
@_guard
def list_readings() -> dict:
    """Catalog of every reading the app knows, with formula source and whether it's
    confirmed on an 11th-gen Civic."""
    items = [r.describe() for r in READINGS]
    items += [
        {"key": k, "name": d["name"], "unit": d["unit"], "derived_from": list(d["needs"])}
        for k, d in DERIVED.items()
    ]
    available = session.available_keys() if session.connected else None
    return {"readings": items, "available_on_this_car": available}


@mcp.tool()
@_guard
def snapshot() -> dict:
    """Read the main engine values right now (rpm, boost, trims, temps, voltage...)."""
    return session.snapshot()


@mcp.tool()
@_guard
def read_values(keys: list[str], samples: int = 1, interval_s: float = 0.5) -> dict:
    """Read specific values by key (see list_readings). samples>1 takes several readings
    in a row (max 40) so short trends are visible."""
    import time

    unknown = [k for k in keys if k not in BY_KEY and k not in DERIVED]
    samples = max(1, min(40, samples))
    rows = []
    for i in range(samples):
        rows.append(session.read(keys))
        if i < samples - 1:
            time.sleep(max(0.0, interval_s))
    return {"samples": rows, "unknown_keys": unknown}


@mcp.tool()
@_guard
def read_trouble_codes() -> dict:
    """Stored, pending and permanent trouble codes. Read-only: does not clear anything."""
    return session.trouble_codes()


@mcp.tool()
@_guard
def start_logging(interval_s: float = 0.5, keys: list[str] | None = None, label: str = "drive") -> dict:
    """Start recording values to a CSV in the background (~/0BIDII/logs). Keeps going
    until stop_logging. Leave keys empty for the default set."""
    return session.start_logging(interval_s=interval_s, keys=keys, label=label)


@mcp.tool()
@_guard
def logging_status() -> dict:
    """Is a log running, how many rows, which file."""
    return session.logging_status() or {"logging": False}


@mcp.tool()
@_guard
def stop_logging() -> dict:
    """Stop the background log and return where it was saved."""
    return session.stop_logging() or {"logging": False, "note": "No log was running."}


@mcp.tool()
@_guard
def summarize_log(path: str | None = None) -> dict:
    """Min/avg/max for every column of a drive log plus plain-English flags.
    Leave path empty for the most recent log."""
    return _summarize(path)


@mcp.tool()
@_guard
def discover(did_start: str = "2600", did_end: str = "26FF") -> dict:
    """Read-only discovery run: tests the forum Honda readings and scans a range of
    manufacturer (mode 22) IDs on the engine computer, up to 512 IDs per run.
    Best with the engine idling and warm. Saves a JSON report in ~/0BIDII/discovery."""
    return session.discover(int(did_start, 16), int(did_end, 16))


def main() -> None:
    if env("MOCK") == "1":
        logging.info("Mock mode enabled via OBIDI_MOCK=1")
    mcp.run()


if __name__ == "__main__":
    main()
