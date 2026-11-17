"""Bluetooth helpers for Linux: scan, pair and trust an adapter via BlueZ's bluetoothctl.

Pairing is the one thing here that changes your computer (it adds the adapter to
your Bluetooth devices, same as the system settings would). It never touches the car.
On macOS/Windows apps can't pair classic Bluetooth devices themselves, so the GUI
shows the system-settings steps instead.
"""

from __future__ import annotations

import os
import queue
import re
import shutil
import socket
import subprocess
import sys
import threading
import time

MAC_RE = re.compile(r"^([0-9A-F]{2}:){5}[0-9A-F]{2}$")
PIN_RE = re.compile(r"^[0-9]{4,16}$")
_ANSI = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]|\x01|\x02")
_DEVICE_LINE = re.compile(r"Device ((?:[0-9A-F]{2}:){5}[0-9A-F]{2})(?: (.*))?$", re.I)
OBD_HINTS = ("veepeak", "obd", "elm", "vlink", "v-link", "vlinker", "obdlink", "konnwei", "car scanner")


class BluetoothError(RuntimeError):
    pass


def bluetoothctl_path() -> str | None:
    return os.environ.get("OBIDI_BLUETOOTHCTL") or shutil.which("bluetoothctl")


def sockets_supported() -> bool:
    """Can this Python open RFCOMM sockets directly (no rfcomm bind / root)?"""
    return sys.platform.startswith("linux") and hasattr(socket, "AF_BLUETOOTH") and hasattr(socket, "BTPROTO_RFCOMM")


def normalize_mac(mac: str) -> str:
    mac = (mac or "").strip().upper().replace("-", ":")
    if not MAC_RE.match(mac):
        raise BluetoothError(f"{mac!r} isn't a Bluetooth address (looks like 00:1D:A5:68:98:8B).")
    return mac


def likely_obd(name: str | None) -> bool:
    return bool(name) and any(h in name.lower() for h in OBD_HINTS)


def _clean(text: str) -> str:
    return _ANSI.sub("", text)


class BluetoothCtl:
    def __init__(self, path: str | None = None):
        self.path = path or bluetoothctl_path()

    @property
    def available(self) -> bool:
        if os.environ.get("OBIDI_BLUETOOTHCTL"):
            return True
        return bool(self.path) and sys.platform.startswith("linux")

    def _run(self, *args: str, timeout: float = 15) -> str:
        if not self.path:
            raise BluetoothError("bluetoothctl isn't installed (Fedora: sudo dnf install bluez).")
        try:
            out = subprocess.run(
                [self.path, *args], capture_output=True, text=True, timeout=timeout, stdin=subprocess.DEVNULL
            )
        except subprocess.TimeoutExpired as exc:
            out_text = exc.stdout.decode() if isinstance(exc.stdout, bytes) else (exc.stdout or "")
            return _clean(out_text)
        return _clean((out.stdout or "") + (out.stderr or ""))

    # -- listing ----------------------------------------------------------------

    @staticmethod
    def _parse_devices(text: str) -> dict[str, str]:
        found: dict[str, str] = {}
        for line in text.splitlines():
            m = _DEVICE_LINE.search(line.strip())
            if m:
                mac, name = m.group(1).upper(), (m.group(2) or "").strip()
                prop = re.match(r"^(\w+): (.*)$", name)
                if prop:  # "[CHG] Device X Name: Foo" style property updates
                    name = prop.group(2).strip() if prop.group(1) in ("Name", "Alias") else ""
                if name.replace("-", ":").upper() == mac:
                    name = ""
                found[mac] = name or found.get(mac, "")
        return found

    def paired(self) -> dict[str, str]:
        text = self._run("devices", "Paired")
        if "Invalid" in text or not self._parse_devices(text):
            legacy = self._run("paired-devices")
            if "Invalid" not in legacy:
                text = legacy
        return self._parse_devices(text)

    def known(self) -> dict[str, str]:
        return self._parse_devices(self._run("devices"))

    def scan(self, seconds: int = 12, on_found=None) -> list[dict]:
        """Discover nearby devices for `seconds`, calling on_found(mac, name) as they appear."""
        seconds = max(4, min(int(seconds), 30))
        self._run("power", "on", timeout=8)
        if not self.path:
            raise BluetoothError("bluetoothctl isn't installed.")
        proc = subprocess.Popen(
            [self.path, "--timeout", str(seconds), "scan", "on"],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, text=True,
        )
        seen: dict[str, str] = {}
        deadline = time.monotonic() + seconds + 5
        try:
            for line in proc.stdout:  # type: ignore[union-attr]
                line = _clean(line).strip()
                if "Device" in line and ("[NEW]" in line or "[CHG]" in line):
                    for mac, name in self._parse_devices(line).items():
                        if mac not in seen or (name and not seen[mac]):
                            seen[mac] = name or seen.get(mac, "")
                            if on_found:
                                on_found(mac, seen[mac])
                if time.monotonic() > deadline:
                    break
        finally:
            if proc.poll() is None:
                proc.kill()
        names = self.known()
        paired = self.paired()
        out = []
        for mac in seen:
            name = seen[mac] or names.get(mac, "")
            out.append({"mac": mac, "name": name, "paired": mac in paired, "likely_obd": likely_obd(name)})
        out.sort(key=lambda d: (not d["likely_obd"], not d["name"], d["name"].lower()))
        return out

    # -- pairing ------------------------------------------------------------------

    def pair(self, mac: str, pin: str = "1234", timeout: float = 45, log=None) -> dict:
        """Pair + trust. Answers PIN / passkey prompts automatically."""
        mac = normalize_mac(mac)
        pin = (pin or "1234").strip()
        if not PIN_RE.match(pin):
            raise BluetoothError("The PIN should be 4 to 16 digits (Veepeak's is usually 1234).")
        if not self.path:
            raise BluetoothError("bluetoothctl isn't installed (Fedora: sudo dnf install bluez).")

        proc = subprocess.Popen(
            [self.path], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, bufsize=0
        )
        chunks: queue.Queue[str] = queue.Queue()

        def reader():
            while True:
                try:
                    data = os.read(proc.stdout.fileno(), 4096)  # type: ignore[union-attr]
                except OSError:
                    break
                if not data:
                    break
                chunks.put(_clean(data.decode("utf-8", "replace")))

        threading.Thread(target=reader, daemon=True).start()

        def send(cmd: str) -> None:
            try:
                proc.stdin.write((cmd + "\n").encode())  # type: ignore[union-attr]
                proc.stdin.flush()  # type: ignore[union-attr]
            except BrokenPipeError:
                pass

        def note(msg: str) -> None:
            if log:
                log(msg)

        buf = ""
        result = {"mac": mac, "paired": False, "trusted": False, "message": ""}
        try:
            send("power on")
            send("agent KeyboardOnly")
            send("default-agent")
            note("Asking the adapter to pair…")
            send(f"pair {mac}")
            deadline = time.monotonic() + timeout
            answered = set()
            while time.monotonic() < deadline:
                try:
                    buf += chunks.get(timeout=0.3)
                except queue.Empty:
                    continue
                low = buf.lower()
                if ("enter pin code" in low or "enter passkey" in low) and "pin" not in answered:
                    answered.add("pin")
                    note(f"Sending PIN {pin}…")
                    send(pin)
                if ("confirm passkey" in low or "authorize service" in low or "(yes/no)" in low) and "yes" not in answered:
                    answered.add("yes")
                    send("yes")
                if "pairing successful" in low or "alreadyexists" in low or "already paired" in low:
                    result["paired"] = True
                    break
                failure = re.search(r"failed to pair[^\n]*|not available[^\n]*|authenticationfailed[^\n]*|"
                                    r"authenticationrejected[^\n]*|connectionattemptfailed[^\n]*", low)
                if failure:
                    result["message"] = _explain_failure(failure.group(0))
                    break
            else:
                result["message"] = ("The adapter didn't answer in time. Make sure it's plugged in, the ignition "
                                     "is on, and nothing else (like your phone) is connected to it.")

            if result["paired"]:
                note("Paired. Marking it as trusted…")
                send(f"trust {mac}")
                t_end = time.monotonic() + 6
                while time.monotonic() < t_end:
                    try:
                        buf += chunks.get(timeout=0.3)
                    except queue.Empty:
                        continue
                    if "trust succeeded" in buf.lower() or "trusted: yes" in buf.lower():
                        result["trusted"] = True
                        break
                result["message"] = "Paired and trusted." if result["trusted"] else "Paired."
        finally:
            send("quit")
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                proc.kill()
        return result


def _explain_failure(text: str) -> str:
    t = text.lower()
    if "authentication" in t:
        return "Pairing was rejected: the PIN was probably wrong. Veepeak adapters use 1234; some others use 0000."
    if "not available" in t:
        return "Your computer doesn't see that adapter anymore. Run the scan again with the ignition on."
    if "connectionattemptfailed" in t or "page timeout" in t:
        return "Couldn't reach the adapter. Is your phone connected to it? Disconnect it there and try again."
    return f"Pairing failed ({text.strip()})."


# ---------------------------------------------------------------------- platform help

PAIRING_STEPS = {
    "win32": [
        "Plug the Veepeak into the OBD port and turn the ignition on.",
        "Open Settings → Bluetooth & devices → Add device → Bluetooth, then pick VEEPEAK. If it asks for a PIN, enter 1234.",
        "Open Bluetooth & devices → Devices → More Bluetooth settings → COM Ports, and note the Outgoing port (like COM5).",
        "Come back here, press Refresh, and connect to that COM port.",
    ],
    "darwin": [
        "Plug the Veepeak into the OBD port and turn the ignition on.",
        "Open System Settings → Bluetooth and connect VEEPEAK. If it asks for a PIN, enter 1234.",
        "Come back here and press Refresh. Pick the port named like /dev/cu.VEEPEAK.",
        "No VEEPEAK port? macOS isn't exposing it as a serial port; a Windows or Linux laptop works more reliably.",
    ],
    "linux": [
        "Plug the Veepeak into the OBD port and turn the ignition on.",
        "Open your Bluetooth settings and pair VEEPEAK (PIN 1234 if asked).",
        "Come back here and press Refresh, then connect to it.",
        "Pairing from inside this app needs bluetoothctl (Fedora: sudo dnf install bluez).",
    ],
}


def pairing_steps() -> list[str]:
    if sys.platform.startswith("win"):
        return PAIRING_STEPS["win32"]
    if sys.platform == "darwin":
        return PAIRING_STEPS["darwin"]
    return PAIRING_STEPS["linux"]
