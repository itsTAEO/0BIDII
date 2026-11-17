"""The small, read-only interface the Link features need from the adapter.

0BIDII's Session gets a thin wrapper (SessionReader). Tests use a fake. Nothing above
this layer cares whether the adapter is on a laptop or a Pi living in the car.
"""

from __future__ import annotations

from dataclasses import dataclass
from typing import Protocol

from ..elm327 import AdapterError


@dataclass(frozen=True)
class DidReply:
    """Answer to a UDS ReadDataByIdentifier (0x22) request."""

    ok: bool
    data: bytes = b""          # payload after "62 <DID hi> <DID lo>"
    nrc: int | None = None     # negative response code when a module said no
    timeout: bool = False      # nobody answered


class Reader(Protocol):
    def obd(self, mode: int, pid: int) -> bytes | None:
        """Standard OBD request. Data bytes after the "4x <pid>" echo, or None."""

    def battery_volts(self) -> float | None:
        """12 V system voltage as the adapter measures it (ELM327 ATRV)."""

    def read_did(self, header: str, did: int) -> DidReply:
        """UDS 0x22 read of one data identifier from the module at `header`."""


def read_request_bytes(did: int) -> bytes:
    """The only request did_hunt ever builds: 22 <hi> <lo>."""
    if not 0 <= did <= 0xFFFF:
        raise ValueError(f"DID out of range: {did:#x}")
    return bytes((0x22, did >> 8, did & 0xFF))


class SessionReader:
    """Reader on top of a connected 0BIDII Session. Reads only, via ELM327.query()."""

    def __init__(self, session):
        self.session = session

    def _elm(self):
        if not self.session.connected:
            raise AdapterError("Not connected to the car.")
        return self.session.elm

    def obd(self, mode: int, pid: int) -> bytes | None:
        for rep in self._elm().query(mode, bytes([pid])):
            p = rep.payload
            if rep.positive and len(p) >= 2 and p[0] == 0x40 + mode and p[1] == pid:
                return p[2:]
        return None

    def battery_volts(self) -> float | None:
        return self._elm().voltage()

    def read_did(self, header: str, did: int) -> DidReply:
        req = read_request_bytes(did)
        replies = self._elm().query(req[0], req[1:], target=header, timeout=1.0)
        if not replies:
            return DidReply(False, timeout=True)
        for rep in replies:
            p = rep.payload
            if rep.positive and p[:3] == bytes((0x62,)) + req[1:]:
                return DidReply(True, p[3:])
        return DidReply(False, nrc=replies[0].negative_code)
