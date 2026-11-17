"""Low-level ELM327 driver with a read-only default and a gated write path.

Every command that reaches the adapter goes through one of three choke points:

* ``ELM327.at()``    – adapter configuration commands, checked against an allow-list
* ``ELM327.query()`` – OBD/UDS reads, checked against READ_ONLY_SERVICES
* ``ELM327.write()`` – clears, resets and writes. Only services in WRITE_SERVICES,
  and only with a single-use WritePermit, which ``service.py`` hands out after
  its safety checks (car stopped, engine off, battery healthy, typed confirmation).

NEVER_SERVICES (ECU flashing, raw memory writes, silencing the bus) are refused
always, permit or not.
"""

from __future__ import annotations

import logging
import re
import threading
import time
from dataclasses import dataclass

log = logging.getLogger(__name__)

# ---------------------------------------------------------------------------
# Safety
# ---------------------------------------------------------------------------

#: Diagnostic services this app is allowed to send. All of them only *read*.
READ_ONLY_SERVICES = {
    0x01: "Show current data",
    0x02: "Show freeze-frame data",
    0x03: "Show stored trouble codes",
    0x06: "On-board monitoring test results",
    0x07: "Show pending trouble codes",
    0x09: "Vehicle information (VIN, calibration)",
    0x0A: "Show permanent trouble codes",
    0x22: "Read data by identifier (manufacturer data)",
}

#: Services that change something in a module. Each send needs a WritePermit.
WRITE_SERVICES = {
    0x04: "Clear trouble codes and freeze frames (OBD)",
    0x08: "On-board system test control",
    0x10: "Diagnostic session control",
    0x11: "ECU reset",
    0x14: "Clear diagnostic information (UDS)",
    0x27: "Security access",
    0x2E: "Write data by identifier",
    0x2F: "Input/output control",
    0x31: "Routine control",
    0x3E: "Tester present",
}

#: Refused no matter what. Flashing or raw memory writes over a Bluetooth ELM327
#: can brick a module if the link drops for a moment; the others can silence
#: modules or hide faults while the car is in use.
NEVER_SERVICES = {
    0x28: "Communication control (can make modules stop talking)",
    0x34: "Request download (ECU flashing)",
    0x35: "Request upload (ECU flashing)",
    0x36: "Transfer data (ECU flashing)",
    0x37: "Request transfer exit (ECU flashing)",
    0x38: "Request file transfer (ECU flashing)",
    0x3D: "Write memory by address",
    0x83: "Access timing parameters",
    0x84: "Secured data transmission",
    0x85: "Control DTC setting (can hide faults)",
    0x86: "Response on event",
    0x87: "Link control (bus speed change)",
}

NEGATIVE_RESPONSES = {
    0x10: "general reject", 0x11: "service not supported", 0x12: "sub-function not supported",
    0x13: "wrong message length or format", 0x14: "response too long", 0x21: "busy, try again",
    0x22: "conditions not correct (e.g. engine running, wrong session)", 0x24: "request sequence error",
    0x31: "request out of range", 0x33: "security access denied (unlock the module first)",
    0x35: "invalid key", 0x36: "too many attempts", 0x37: "time delay not expired",
    0x72: "general programming failure", 0x78: "response pending",
    0x7E: "sub-function not supported in this session", 0x7F: "service not supported in this session",
}


def describe_service(service: int) -> str:
    return (READ_ONLY_SERVICES.get(service) or WRITE_SERVICES.get(service) or NEVER_SERVICES.get(service)
            or "unknown service")

_ALLOWED_AT = re.compile(
    r"^AT("
    r"Z|D|I|@1|RV|DPN|DP|"
    r"E[01]|L[01]|S[01]|H[01]|"
    r"SP[0-9A-C]|AT[0-2]|ST[0-9A-F]{2}|"
    r"CAF[01]|CFC[01]|"
    r"CP[0-9A-F]{2}|SH[0-9A-F]{3}|SH[0-9A-F]{6}"
    r")$"
)


class AdapterError(RuntimeError):
    """The adapter or car did not respond the way we expected."""


class SafetyBlock(PermissionError):
    """A command was refused by the safety rules."""


class WritePermit:
    """One approved write. Made by service.py after its checks; valid once, briefly."""

    _issued: set[int] = set()

    def __init__(self, service: int, reason: str, ttl_s: float = 30.0):
        self.service = service
        self.reason = reason
        self.expires = time.monotonic() + ttl_s
        self.used = False
        WritePermit._issued.add(id(self))

    def consume(self, service: int) -> None:
        if id(self) not in WritePermit._issued or self.used:
            raise SafetyBlock("This write approval was already used. Confirm again.")
        if time.monotonic() > self.expires:
            raise SafetyBlock("This write approval expired. Run the safety checks and confirm again.")
        if service != self.service:
            raise SafetyBlock(f"Approval was for service 0x{self.service:02X}, not 0x{service:02X}.")
        self.used = True
        WritePermit._issued.discard(id(self))


# ---------------------------------------------------------------------------
# Transports
# ---------------------------------------------------------------------------


class SerialTransport:
    """Bluetooth (SPP), USB or any serial ELM327 adapter via pyserial."""

    def __init__(self, port: str, baudrate: int = 38400):
        import serial  # imported here so mock mode works without pyserial

        self.port = port
        try:
            self._ser = serial.Serial(port, baudrate=baudrate, timeout=0.05)
        except serial.SerialException as exc:
            hint = ""
            if "Permission denied" in str(exc) or "Errno 13" in str(exc):
                hint = (
                    " Your user can't open serial ports. On Linux run "
                    "'sudo usermod -aG dialout $USER' (Arch: 'uucp' group), then log out and back in."
                )
            elif "No such file" in str(exc) or "Errno 2" in str(exc):
                hint = " That port doesn't exist. Run '0bidii ports' to see what's there."
            raise AdapterError(f"Couldn't open {port}: {exc}.{hint}") from exc

    def write(self, text: str) -> None:
        self._ser.reset_input_buffer()
        self._ser.write(text.encode("ascii"))
        self._ser.flush()

    def read_until_prompt(self, timeout: float) -> str:
        deadline = time.monotonic() + timeout
        buf = bytearray()
        while time.monotonic() < deadline:
            chunk = self._ser.read(self._ser.in_waiting or 1)
            if chunk:
                buf += chunk
                if b">" in buf:
                    break
        else:
            raise AdapterError(
                f"Adapter didn't answer within {timeout:.1f}s on {self.port}. "
                "Is the car's ignition on and the adapter paired?"
            )
        return buf.split(b">")[0].decode("ascii", errors="replace")

    def close(self) -> None:
        try:
            self._ser.close()
        except Exception:  # pragma: no cover
            pass


class RfcommTransport:
    """Classic Bluetooth (SPP) straight to the adapter by its address. Linux only.

    No 'rfcomm bind', no root, nothing to redo after a reboot. The adapter must be
    paired first (the GUI's pairing mode does that).
    """

    def __init__(self, mac: str, channel: int = 1, connect_timeout: float = 12.0):
        import socket

        if not (hasattr(socket, "AF_BLUETOOTH") and hasattr(socket, "BTPROTO_RFCOMM")):
            raise AdapterError(
                "This computer's Python can't talk to Bluetooth adapters directly. Create a serial port "
                f"for it instead: run 'sudo rfcomm bind 0 {mac} {channel}' in a terminal, then connect "
                "to /dev/rfcomm0."
            )
        self.port = f"bt:{mac}"
        self._sock = socket.socket(socket.AF_BLUETOOTH, socket.SOCK_STREAM, socket.BTPROTO_RFCOMM)
        self._sock.settimeout(connect_timeout)
        try:
            self._sock.connect((mac, channel))
        except OSError as exc:
            self._sock.close()
            hint = ""
            if getattr(exc, "errno", None) in (111, 112, 113) or "refused" in str(exc).lower():
                hint = " Is the ignition on, and is your phone disconnected from the adapter?"
            elif getattr(exc, "errno", None) == 13:
                hint = " Pair it first (Pairing mode), then try again."
            raise AdapterError(f"Couldn't connect to {mac} over Bluetooth: {exc}.{hint}") from exc
        self._sock.settimeout(0.05)

    def write(self, text: str) -> None:
        import socket

        try:  # drop anything left over from a previous reply
            while self._sock.recv(4096):
                pass
        except (socket.timeout, BlockingIOError):
            pass
        self._sock.sendall(text.encode("ascii"))

    def read_until_prompt(self, timeout: float) -> str:
        import socket

        deadline = time.monotonic() + timeout
        buf = bytearray()
        while time.monotonic() < deadline:
            try:
                chunk = self._sock.recv(4096)
            except socket.timeout:
                continue
            if not chunk:
                raise AdapterError("The Bluetooth connection to the adapter closed.")
            buf += chunk
            if b">" in buf:
                return buf.split(b">")[0].decode("ascii", errors="replace")
        raise AdapterError(f"Adapter didn't answer within {timeout:.1f}s over Bluetooth.")

    def close(self) -> None:
        try:
            self._sock.close()
        except Exception:  # pragma: no cover
            pass


def list_serial_ports() -> list[dict]:
    """Serial ports on this computer, with a guess at which one is the adapter."""
    try:
        from serial.tools import list_ports
    except ImportError:  # pragma: no cover
        return []
    hints = ("veepeak", "obd", "elm", "vlink", "obdlink", "bluetooth", "rfcomm")
    ports = []
    for p in list_ports.comports():
        text = " ".join(filter(None, [p.device, p.description, p.hwid])).lower()
        ports.append(
            {
                "device": p.device,
                "description": p.description,
                "likely_obd_adapter": any(h in text for h in hints),
            }
        )
    ports.sort(key=lambda d: not d["likely_obd_adapter"])
    return ports


# ---------------------------------------------------------------------------
# Driver
# ---------------------------------------------------------------------------

#: ELM327 protocol numbers -> CAN identifier size.
_CAN_PROTOCOLS = {6: 11, 7: 29, 8: 11, 9: 29}

#: Request headers. 29-bit uses priority byte 0x18 (set with AT CP).
_HEADERS = {
    11: {"functional": "7DF", "ecm": "7E0"},
    29: {"functional": "DB33F1", "ecm": "DA10F1"},
}

def parse_header(text: str, id_bits: int | None) -> str:
    """Validate a request header the user typed: 3 hex digits (11-bit) or 6/8 (29-bit)."""
    h = text.strip().upper().replace(" ", "")
    if id_bits == 11 and re.fullmatch(r"[0-7][0-9A-F]{2}", h):
        return h
    if id_bits == 29 and re.fullmatch(r"(18)?[0-9A-F]{6}", h):
        return h
    want = "3 hex digits like 7E0" if id_bits == 11 else "6 or 8 hex digits like 18DA10F1"
    raise SafetyBlock(f"Header {text!r} doesn't look right for this car: use {want}.")


#: Response headers -> friendly module names.
_RESPONDERS = {
    "7E8": "ECM",
    "7E9": "TCM",
    "18DAF110": "ECM",
    "18DAF111": "ECM",
    "18DAF118": "TCM",
}

_ERROR_REPLIES = (
    "UNABLE TO CONNECT",
    "CAN ERROR",
    "BUS ERROR",
    "BUS INIT",
    "DATA ERROR",
    "BUFFER FULL",
    "FB ERROR",
    "LV RESET",
)


@dataclass
class Reply:
    module: str  # e.g. "ECM"
    header: str  # raw response header
    payload: bytes  # ISO-TP reassembled payload, starting with the response SID

    @property
    def positive(self) -> bool:
        return bool(self.payload) and self.payload[0] != 0x7F

    @property
    def negative_code(self) -> int | None:
        if len(self.payload) >= 3 and self.payload[0] == 0x7F:
            return self.payload[2]
        return None


class ELM327:
    def __init__(self, transport, timeout: float = 2.0):
        self.t = transport
        self.timeout = timeout
        self.lock = threading.RLock()
        self.protocol: int | None = None
        self.id_bits: int | None = None
        self.version: str = ""
        self._target: str | None = None
        self._ecm_reachable = True

    # -- raw I/O -----------------------------------------------------------

    def _send(self, cmd: str, timeout: float | None = None) -> list[str]:
        with self.lock:
            self.t.write(cmd + "\r")
            raw = self.t.read_until_prompt(timeout or self.timeout)
        lines = []
        for line in raw.replace("\r", "\n").split("\n"):
            line = line.strip()
            if not line or line == cmd or line.upper().startswith("SEARCHING"):
                continue
            lines.append(line)
        return lines

    def at(self, cmd: str, timeout: float | None = None) -> list[str]:
        cmd = cmd.upper().replace(" ", "")
        if not _ALLOWED_AT.match(cmd):
            raise SafetyBlock(f"Adapter command {cmd!r} is not on the read-only allow-list.")
        return self._send(cmd, timeout)

    # -- setup -------------------------------------------------------------

    def initialize(self) -> dict:
        """Reset the adapter, find the car's protocol, and pick request headers."""
        with self.lock:
            ident = self.at("ATZ", timeout=5.0)
            time.sleep(0.3)
            self.version = next((l for l in ident if "ELM" in l.upper()), " ".join(ident))
            for cmd in ("ATE0", "ATL0", "ATS0", "ATH1", "ATCAF1", "ATAT1", "ATSP0"):
                self.at(cmd)
            # First request makes the adapter search for the protocol.
            first = self._send("0100", timeout=12.0)
            if any("UNABLE TO CONNECT" in l.upper() for l in first):
                raise AdapterError(
                    "Adapter is on, but the car isn't answering. Turn the ignition ON "
                    "(engine running is best) and try again."
                )
            dpn = (self.at("ATDPN") or ["0"])[0].upper().lstrip("A")
            try:
                self.protocol = int(dpn, 16)
            except ValueError as exc:
                raise AdapterError(f"Couldn't read protocol from adapter (got {dpn!r}).") from exc
            if self.protocol not in _CAN_PROTOCOLS:
                raise AdapterError(
                    f"Car is using protocol {self.protocol}, not CAN. This app is built for "
                    "CAN cars (every 2008+ US car, including your Civic)."
                )
            self.id_bits = _CAN_PROTOCOLS[self.protocol]
            self._target = None
            # Prefer talking to the engine computer directly; fall back if it won't answer.
            self._ecm_reachable = bool(self.query(0x01, b"\x00", target="ecm"))
        return {"adapter": self.version, "protocol": self.protocol, "can_id_bits": self.id_bits}

    def voltage(self) -> float | None:
        try:
            text = self.at("ATRV")[0]
            return float(text.upper().rstrip("V"))
        except (IndexError, ValueError):
            return None

    def _set_target(self, target: str) -> None:
        """target: "ecm", "functional", or a raw request header like "18DA10F1" / "DA10F1" / "7E0"."""
        if target == "ecm" and not self._ecm_reachable:
            target = "functional"
        if target == self._target:
            return
        if target in ("ecm", "functional"):
            header = _HEADERS[self.id_bits][target]
            priority = "18"
        else:
            raw = parse_header(target, self.id_bits)
            priority, header = (raw[:2], raw[2:]) if len(raw) == 8 else ("18", raw)
        if self.id_bits == 29:
            self.at("ATCP" + priority)
        self.at("ATSH" + header)
        self._target = target

    # -- requests ----------------------------------------------------------

    def query(
        self,
        service: int,
        data: bytes = b"",
        target: str = "ecm",
        timeout: float | None = None,
    ) -> list[Reply]:
        """Send one read-only request and return every module's reassembled reply."""
        if service not in READ_ONLY_SERVICES:
            raise SafetyBlock(
                f"Service 0x{service:02X} is not read-only, so this app will never send it."
            )
        if self.id_bits is None:
            raise AdapterError("Adapter not initialized. Call connect() first.")
        cmd = f"{service:02X}{data.hex().upper()}"
        with self.lock:
            self._set_target(target)
            for _attempt in range(4):
                lines = self._send(cmd, timeout)
                replies = self._parse(lines)
                pending = [
                    r for r in replies if r.payload[:1] == b"\x7f" and r.negative_code == 0x78
                ]
                if not pending:
                    return replies
                time.sleep(0.25)  # module said "response pending" – ask again
        return [r for r in replies if r.negative_code != 0x78]

    def write(
        self,
        service: int,
        data: bytes = b"",
        target: str = "ecm",
        *,
        permit: WritePermit,
        timeout: float | None = None,
    ) -> list[Reply]:
        """Send one approved clear/reset/write request. See WritePermit."""
        if service in NEVER_SERVICES:
            raise SafetyBlock(f"0x{service:02X} ({NEVER_SERVICES[service]}) is never sent by this app.")
        if service not in WRITE_SERVICES:
            raise SafetyBlock(f"Service 0x{service:02X} isn't on the write list, so this app won't send it.")
        if not isinstance(permit, WritePermit):
            raise SafetyBlock("Writes need an approval from the safety checks.")
        if self.id_bits is None:
            raise AdapterError("Adapter not initialized. Call connect() first.")
        permit.consume(service)
        cmd = f"{service:02X}{data.hex().upper()}"
        with self.lock:
            self._set_target(target)
            # Sent exactly once, never retried: a blank line would make the ELM327 repeat it.
            # The adapter itself keeps listening when a module answers "response pending" (0x78).
            return self._parse(self._send(cmd, timeout or 6.0))

    def _parse(self, lines: list[str]) -> list[Reply]:
        hlen = 3 if self.id_bits == 11 else 8
        frames: dict[str, list[bytes]] = {}
        order: list[str] = []
        for line in lines:
            upper = line.upper()
            if upper in ("NO DATA", "STOPPED", "?", "OK"):
                continue
            if any(err in upper for err in _ERROR_REPLIES):
                raise AdapterError(f"Adapter reported: {line}")
            hexonly = re.sub(r"[^0-9A-F]", "", upper)
            if len(hexonly) <= hlen or (len(hexonly) - hlen) % 2:
                log.debug("Skipping unparseable line %r", line)
                continue
            header, body = hexonly[:hlen], bytes.fromhex(hexonly[hlen:])
            if header not in frames:
                frames[header] = []
                order.append(header)
            frames[header].append(body)

        replies: list[Reply] = []
        for header in order:
            replies.extend(self._reassemble(header, frames[header]))
        return replies

    @staticmethod
    def _reassemble(header: str, bodies: list[bytes]) -> list[Reply]:
        """ISO 15765-2 (ISO-TP) reassembly of single and multi-frame messages."""
        module = _RESPONDERS.get(header, header)
        out: list[Reply] = []
        buf = bytearray()
        expected = 0
        for body in bodies:
            if not body:
                continue
            kind = body[0] >> 4
            if kind == 0:  # single frame
                length = body[0] & 0x0F
                out.append(Reply(module, header, bytes(body[1 : 1 + length])))
            elif kind == 1:  # first frame
                expected = ((body[0] & 0x0F) << 8) | body[1]
                buf = bytearray(body[2:])
            elif kind == 2 and expected:  # consecutive frame
                buf += body[1:]
                if len(buf) >= expected:
                    out.append(Reply(module, header, bytes(buf[:expected])))
                    buf, expected = bytearray(), 0
        if expected and buf:  # truncated multi-frame – return what we have
            out.append(Reply(module, header, bytes(buf)))
        return out

    def close(self) -> None:
        self.t.close()
