"""A pretend ELM327 + Civic Si, so the app can be tried without the car.

It speaks the same text protocol as a real adapter (29-bit CAN like a Honda,
ISO-TP multi-frame replies, multi-PID requests) and loops through a short
drive: idle -> cruise -> a boost pull -> cruise.
"""

from __future__ import annotations

import math
import os
import time

HEADER = "18DAF110"  # ECM -> tester
METER_REQ = "DA60F1"  # gauge cluster (combination meter), where the demo hides Honda's oil life
METER_OIL_DID = 0x2210
SUPPORTED = {
    0x01, 0x03, 0x04, 0x06, 0x07, 0x0B, 0x0C, 0x0D, 0x0E, 0x11, 0x1C, 0x1F, 0x20,
    0x21, 0x23, 0x24, 0x2F, 0x31, 0x33, 0x3C, 0x40, 0x42, 0x43, 0x44, 0x47, 0x49,
    0x4A, 0x51, 0x60, 0x67,
}  # 0xA6 (odometer) left out on purpose: like many Hondas, the demo car doesn't answer it
# Like the forum's 2017 Civic dump: 05/0F/10 not supported, 68 marked unsupported
# but answers anyway.
DATA_LEN = {
    0x04: 1, 0x06: 1, 0x07: 1, 0x0B: 1, 0x0C: 2, 0x0D: 1, 0x0E: 1, 0x11: 1, 0x1F: 2,
    0x23: 2, 0x24: 4, 0x2F: 1, 0x33: 1, 0x3C: 2, 0x42: 2, 0x43: 2, 0x44: 2, 0x47: 1,
    0x49: 1, 0x4A: 1, 0x67: 3, 0x68: 7,
}


class MockCar:
    def __init__(self):
        self.t0 = time.monotonic()
        self.engine_off = False  # ignition on, engine off: what clearing codes / resets need
        self.mil = False
        self.oil_pct = 73       # Honda's Maintenance Minder %, hidden in a cluster DID
        self.dsc_km_base = 4210  # km since codes were last cleared

    def dsc_km(self) -> int:
        return int(self.dsc_km_base + (time.monotonic() - self.t0) * 0.018)

    def fuel_pct(self) -> float:
        return max(3.0, 62.0 - (time.monotonic() - self.t0) * 0.002)

    def state(self) -> dict:
        t = (time.monotonic() - self.t0) % 60  # 60-second drive loop
        warm = min(1.0, (time.monotonic() - self.t0) / 120)
        if self.engine_off:
            rpm, mph, thr, map_kpa = 0, 0, 0, 101
        elif t < 10:  # idle
            rpm, mph, thr, map_kpa = 750, 0, 0, 32
        elif t < 35:  # cruise
            rpm, mph, thr, map_kpa = 2100 + 100 * math.sin(t), 45, 14, 55
        elif t < 42:  # boost pull
            k = (t - 35) / 7
            rpm, mph, thr, map_kpa = 2500 + 4000 * k, 45 + 35 * k, 95, 100 + 95 * min(1, k * 2)
        else:  # back to cruise
            rpm, mph, thr, map_kpa = 2200, 60, 16, 58
        boosting = map_kpa > 101
        ambient_c = 12
        return {
            "rpm": rpm,
            "kph": mph / 0.621371,
            "throttle": thr,
            "map": map_kpa,
            "baro": 101,
            "load": 0 if self.engine_off else min(100, map_kpa / 2),
            "timing": 8 if boosting else 22,
            "stft": 2 * math.sin(t * 1.7),
            "ltft": -1.6,
            "ect": 20 + 70 * warm,
            "iat1": ambient_c + 3,
            "iat2": ambient_c + 6 + (map_kpa - 100) * 0.12 if boosting else ambient_c + 6,
            "rail_kpa": 5000 if not boosting else 18000,
            "lambda_cmd": 0.82 if boosting else 1.0,
            "o2": 0.83 if boosting else 1.0 + 0.01 * math.sin(t * 3),
            "cat": 450 + 100 * warm,
            "volts": 12.6 if self.engine_off else 14.2,
            "knock": 0.5 if boosting else 0.3,
        }

    def pid_data(self, pid: int) -> bytes | None:
        s = self.state()
        u16 = lambda v: int(max(0, min(65535, v))).to_bytes(2, "big")
        u8 = lambda v: bytes([int(max(0, min(255, round(v))))])
        table = {
            0x04: lambda: u8(s["load"] * 255 / 100),
            0x06: lambda: u8(s["stft"] * 128 / 100 + 128),
            0x07: lambda: u8(s["ltft"] * 128 / 100 + 128),
            0x0B: lambda: u8(s["map"]),
            0x0C: lambda: u16(s["rpm"] * 4),
            0x0D: lambda: u8(s["kph"]),
            0x0E: lambda: u8((s["timing"] + 64) * 2),
            0x11: lambda: u8(s["throttle"] * 255 / 100),
            0x1F: lambda: u16(time.monotonic() - self.t0),
            0x23: lambda: u16(s["rail_kpa"] / 10),
            0x24: lambda: u16(s["o2"] * 65536 / 2) + b"\x80\x00",
            0x01: lambda: bytes([(0x81 if self.mil else 0x00), 0x07, 0xE5, 0x00]),
            0x2F: lambda: u8(self.fuel_pct() * 255 / 100),
            0x31: lambda: u16(self.dsc_km()),
            0x33: lambda: u8(s["baro"]),
            0x3C: lambda: u16((s["cat"] + 40) * 10),
            0x42: lambda: u16(s["volts"] * 1000),
            0x43: lambda: u16(s["load"] * 255 / 100),
            0x44: lambda: u16(s["lambda_cmd"] * 32768),
            0x47: lambda: u8(s["throttle"] * 255 / 100),
            0x49: lambda: u8(s["throttle"] * 255 / 100),
            0x4A: lambda: u8(s["throttle"] * 255 / 200),
            0x67: lambda: bytes([0x01]) + u8(s["ect"] + 40) + b"\x00",
            0x68: lambda: bytes([0x03]) + u8(s["iat1"] + 40) + u8(s["iat2"] + 40) + b"\x00\x00\x00\x00",
        }
        if pid in (0x00, 0x20, 0x40, 0x60):
            bits = 0
            for i in range(32):
                if (pid + i + 1) in SUPPORTED:
                    bits |= 1 << (31 - i)
            return bits.to_bytes(4, "big")
        fn = table.get(pid)
        return fn() if fn else None


class MockTransport:
    def __init__(self, id_bits: int = 29, multi_pid: bool = True):
        self.car = MockCar()
        self.id_bits = id_bits
        self.multi_pid = multi_pid
        self.headers = False
        self.spaces = True
        self._out = ""
        self.with_codes = os.environ.get("OBIDI_MOCK_DTC") == "1"
        self.sent: list[str] = []  # everything the app sent (used by tests)
        self.req_header = "DB33F1"  # what ATSH last set (without priority)
        self.car.mil = self.with_codes

    # transport API ------------------------------------------------------------
    def write(self, text: str) -> None:
        cmd = text.strip().upper().replace(" ", "")
        self.sent.append(cmd)
        self._out = self._handle(cmd) + "\r\r>"

    def read_until_prompt(self, timeout: float) -> str:
        time.sleep(0.002)
        out, self._out = self._out, ""
        return out.split(">")[0]

    def close(self) -> None:
        pass

    # adapter emulation ----------------------------------------------------------
    def _handle(self, cmd: str) -> str:
        if cmd.startswith("AT"):
            body = cmd[2:]
            if body == "Z":
                self.headers, self.spaces = False, True
                return "ELM327 v1.5 (mock)"
            if body == "RV":
                return f"{self.car.state()['volts']:.1f}V"
            if body == "DPN":
                return "A7" if self.id_bits == 29 else "A6"
            if body in ("H1", "H0"):
                self.headers = body == "H1"
            if body.startswith("SH"):
                self.req_header = body[2:]
            if body in ("S0", "S1"):
                self.spaces = body == "S1"
            return "OK"
        try:
            raw = bytes.fromhex(cmd)
        except ValueError:
            return "?"
        service, args = raw[0], raw[1:]
        self.car.mil = self.with_codes
        if self.req_header.endswith(METER_REQ):
            return self._meter(service, args)
        payload = self._respond(service, args)
        if payload is None:
            return "NO DATA"
        return "\r".join(self._frames(payload))

    def _respond(self, service: int, args: bytes) -> bytes | None:
        if service == 0x01:
            out = bytearray([0x41])
            if not self.multi_pid:
                args = args[:1]
            for pid in args:
                data = self.car.pid_data(pid)
                if data is not None:
                    out += bytes([pid]) + data
            return bytes(out) if len(out) > 1 else None
        if service == 0x03:
            if self.with_codes:
                return bytes([0x43, 0x01, 0x03, 0x01])  # P0301
            return bytes([0x43, 0x00])
        if service in (0x07, 0x0A):
            return bytes([service + 0x40, 0x00])
        if service == 0x04:  # clear codes: only with the engine off, like the real thing
            if not self.car.engine_off:
                return bytes([0x7F, 0x04, 0x22])
            self.with_codes = False
            return b"\x44"
        if service == 0x14:
            self.with_codes = False
            return b"\x54"
        if service == 0x11 and args[:1] in (b"\x01", b"\x02", b"\x03"):
            return bytes([0x51]) + args[:1]
        if service == 0x10 and args[:1] in (b"\x01", b"\x03"):
            return bytes([0x50]) + args[:1] + b"\x00\x32\x01\xf4"
        if service == 0x3E:
            return b"\x7e\x00"
        if service == 0x2E:
            return bytes([0x7F, 0x2E, 0x33])  # security access denied: locked, like a real ECU
        if service == 0x02:
            return bytes([0x42]) + args[:2] + (b"\x03\x01" if self.with_codes else b"\x00\x00")
        if service == 0x09 and args == b"\x02":
            return b"\x49\x02\x01" + b"2HGFE1E54PH000001"  # synthetic 2023 Honda (Canada) VIN
        if service == 0x22:
            if args == b"\x26\x62":
                return b"\x62\x26\x62" + bytes([int(self.car.state()["knock"] * 255 / 1.99)])
            return bytes([0x7F, 0x22, 0x31])
        return bytes([0x7F, service, 0x11])

    def _meter(self, service: int, args: bytes) -> str:
        """The gauge cluster: answers manufacturer reads only. Oil life sits in DID 2210."""
        if service != 0x22 or len(args) != 2:
            return "NO DATA"
        did = int.from_bytes(args, "big")
        if did == METER_OIL_DID:
            payload = b"\x62" + args + bytes([0x01, 0x7F, int(self.car.oil_pct), 0x00])
        elif did == 0x2211:
            payload = b"\x62" + args + bytes([0x03, int(time.monotonic()) % 7])
        elif did == 0xF190:
            payload = b"\x62" + args + b"2HGFE1E54PH000001"
        else:
            payload = bytes([0x7F, 0x22, 0x31])
        return "\r".join(self._frames(payload, "18DAF160"))

    def _frames(self, payload: bytes, header: str | None = None) -> list[str]:
        if len(payload) <= 7:
            frames = [bytes([len(payload)]) + payload]
        else:
            n = len(payload)
            frames = [bytes([0x10 | (n >> 8), n & 0xFF]) + payload[:6]]
            rest, seq = payload[6:], 1
            while rest:
                frames.append(bytes([0x20 | (seq & 0xF)]) + rest[:7])
                rest, seq = rest[7:], seq + 1
        lines = []
        for f in frames:
            f = f + b"\x00" * (8 - len(f)) if len(f) < 8 else f  # CAN padding
            hexs = f.hex().upper()
            if self.spaces:
                hexs = " ".join(hexs[i : i + 2] for i in range(0, len(hexs), 2))
            if self.headers:
                header = header or (HEADER if self.id_bits == 29 else "7E8")
                hexs = header + (" " if self.spaces else "") + hexs
            lines.append(hexs)
        return lines
