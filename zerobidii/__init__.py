"""0BIDII: read-only OBD-II tools for a 2023 Honda Civic Si (Veepeak / ELM327 adapters)."""

import os

__version__ = "0.10.0"

APP_NAME = "0BIDII"
COMMAND = "0bidii"
APP_ID = "io.github.zerobidii.ZeroBIDII"  # IDs can't start with a digit, so the 0 is spelled out


def env(name: str, default: str | None = None) -> str | None:
    """Setting from the OBIDI_<name> environment variable."""
    return os.environ.get(f"OBIDI_{name}") or default
