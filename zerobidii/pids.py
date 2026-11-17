"""Readings this app knows how to request and decode.

``confirmed=False`` marks forum-sourced readings that were found on 10th-gen
Civics / a 2020 Accord and have not been verified on an 11th-gen Si yet. Run
``0bidii discover`` on your car to see which ones answer with sane values.
"""

from __future__ import annotations

from dataclasses import dataclass
from typing import Callable

KPA_TO_PSI = 0.145038


def c_to_f(c: float) -> float:
    return round(c * 9 / 5 + 32, 1)


def _u16(d: bytes) -> int:
    return (d[0] << 8) | d[1]


@dataclass(frozen=True)
class Reading:
    key: str
    name: str
    unit: str
    service: int
    pid: bytes
    decode: Callable[[bytes], float | None]
    #: number of data bytes (mode 01 only; lets us batch several PIDs per request)
    length: int | None = None
    target: str = "ecm"
    source: str = "SAE J1979 standard"
    confirmed: bool = True
    note: str = ""

    @property
    def request(self) -> tuple[int, bytes, str]:
        return (self.service, self.pid, self.target)

    @property
    def request_hex(self) -> str:
        return f"{self.service:02X}{self.pid.hex().upper()}"

    def describe(self) -> dict:
        return {
            "key": self.key,
            "name": self.name,
            "unit": self.unit,
            "request": self.request_hex,
            "source": self.source,
            "confirmed_on_11th_gen": self.confirmed,
            "note": self.note,
        }


def _std(key, name, unit, pid, length, decode, note="") -> Reading:
    return Reading(key, name, unit, 0x01, bytes([pid]), decode, length=length, note=note)


_FORUM = "CivicX forum (10th-gen Civic)"

READINGS: list[Reading] = [
    # --- engine basics ------------------------------------------------------
    _std("rpm", "Engine speed", "rpm", 0x0C, 2, lambda d: _u16(d) / 4),
    _std("speed_mph", "Vehicle speed", "mph", 0x0D, 1, lambda d: round(d[0] * 0.621371, 1)),
    _std("load_pct", "Calculated engine load", "%", 0x04, 1, lambda d: round(d[0] * 100 / 255, 1)),
    _std("abs_load_pct", "Absolute load", "%", 0x43, 2, lambda d: round(_u16(d) * 100 / 255, 1)),
    _std("throttle_pct", "Throttle position", "%", 0x11, 1, lambda d: round(d[0] * 100 / 255, 1)),
    _std("pedal_pct", "Accelerator pedal position D", "%", 0x49, 1, lambda d: round(d[0] * 100 / 255, 1)),
    _std("timing_deg", "Ignition timing advance", "deg", 0x0E, 1, lambda d: d[0] / 2 - 64),
    _std("runtime_s", "Time since engine start", "s", 0x1F, 2, lambda d: _u16(d)),
    # --- air / boost ----------------------------------------------------------
    _std("map_kpa", "Manifold absolute pressure", "kPa", 0x0B, 1, lambda d: d[0]),
    _std("baro_kpa", "Barometric pressure", "kPa", 0x33, 1, lambda d: d[0]),
    _std("maf_gs", "Mass air flow", "g/s", 0x10, 2, lambda d: _u16(d) / 100),
    # --- fueling ------------------------------------------------------------------
    _std("stft_pct", "Short-term fuel trim (bank 1)", "%", 0x06, 1, lambda d: round((d[0] - 128) * 100 / 128, 1)),
    _std("ltft_pct", "Long-term fuel trim (bank 1)", "%", 0x07, 1, lambda d: round((d[0] - 128) * 100 / 128, 1)),
    _std("rail_psi", "Fuel rail pressure (direct injection)", "psi", 0x23, 2,
         lambda d: round(_u16(d) * 10 * KPA_TO_PSI)),
    _std("lambda_cmd", "Commanded lambda (1.00 = stoich)", "lambda", 0x44, 2, lambda d: round(_u16(d) / 32768, 3)),
    _std("o2_lambda", "Wideband O2 lambda (B1S1)", "lambda", 0x24, 4, lambda d: round(_u16(d) * 2 / 65536, 3)),
    _std("fuel_level_pct", "Fuel level", "%", 0x2F, 1, lambda d: round(d[0] * 100 / 255, 1)),
    # --- temps / electrical ---------------------------------------------------------
    _std("coolant_f", "Coolant temp (standard PID)", "F", 0x05, 1, lambda d: c_to_f(d[0] - 40)),
    _std("iat_std_f", "Intake air temp (standard PID)", "F", 0x0F, 1, lambda d: c_to_f(d[0] - 40)),
    _std("cat_temp_f", "Catalyst temp (B1S1)", "F", 0x3C, 2, lambda d: c_to_f(_u16(d) / 10 - 40)),
    _std("module_v", "Control module voltage", "V", 0x42, 2, lambda d: round(_u16(d) / 1000, 2)),
    # --- Honda-friendly temps the forums found (multi-sensor PIDs 67/68) ------------
    Reading(
        "ect_f", "Coolant temp (ECT, sensor 1)", "F", 0x01, b"\x67",
        lambda d: c_to_f(d[1] - 40) if len(d) >= 2 else None,
        source=_FORUM, confirmed=True,
        note="Confirmed vs. an Autel scanner on a 10th-gen Civic. Formula B-40 C.",
    ),
    Reading(
        "iat1_f", "Intake air temp, sensor 1 (pre-turbo)", "F", 0x01, b"\x68",
        lambda d: c_to_f(d[1] - 40) if len(d) >= 2 else None,
        source=_FORUM, confirmed=True,
        note="Confirmed vs. an Autel scanner on a 10th-gen Civic. Formula B-40 C.",
    ),
    Reading(
        "iat2_f", "Intake air temp, sensor 2 (maybe post-intercooler)", "F", 0x01, b"\x68",
        lambda d: c_to_f(d[2] - 40) if len(d) >= 3 and d[2] not in (0x00, 0xFF) else None,
        source=_FORUM, confirmed=False,
        note="Byte C of PID 68. Should track sensor 1 at idle and climb under boost if it's the post-intercooler sensor.",
    ),
    Reading(
        "iat3_f", "Intake air temp, sensor 3 (maybe post-intercooler)", "F", 0x01, b"\x68",
        lambda d: c_to_f(d[3] - 40) if len(d) >= 4 and d[3] not in (0x00, 0xFF) else None,
        source=_FORUM, confirmed=False,
        note="Byte D of PID 68. A ScanGauge code on the forum may point here instead of byte C.",
    ),
    # --- manufacturer (mode 22) ---------------------------------------------------------
    Reading(
        "knock_control", "Knock control (K.Con)", "-", 0x22, b"\x26\x62",
        lambda d: round(d[0] * 1.99 / 255, 2) if d else None,
        source="CivicX forum (2020 Accord 2.0T)", confirmed=False,
        note="Unverified on Civic: one Civic owner saw it stuck at 2.99. Lower is better (~0.5 is typical tuned).",
    ),
]

BY_KEY: dict[str, Reading] = {r.key: r for r in READINGS}

#: Values computed from other readings.
DERIVED = {
    "boost_psi": {
        "name": "Boost (MAP minus barometric)",
        "unit": "psi",
        "needs": ("map_kpa", "baro_kpa"),
        "calc": lambda v: round((v["map_kpa"] - v["baro_kpa"]) * KPA_TO_PSI, 1),
    },
}

#: What the live dashboard and default logs show, in order.
DEFAULT_KEYS = [
    "rpm", "speed_mph", "load_pct", "throttle_pct", "map_kpa", "baro_kpa",
    "timing_deg", "stft_pct", "ltft_pct", "lambda_cmd", "o2_lambda", "rail_psi",
    "ect_f", "coolant_f", "iat1_f", "iat2_f", "iat3_f", "cat_temp_f", "module_v",
    "knock_control",
]


def unit_of(key: str) -> str:
    if key in BY_KEY:
        return BY_KEY[key].unit
    if key in DERIVED:
        return DERIVED[key]["unit"]
    return ""


def name_of(key: str) -> str:
    if key in BY_KEY:
        return BY_KEY[key].name
    if key in DERIVED:
        return DERIVED[key]["name"]
    return key


def decode_dtc(two_bytes: bytes) -> str:
    """Turn a 2-byte trouble code into the familiar P0301-style string."""
    a, b = two_bytes[0], two_bytes[1]
    letter = "PCBU"[a >> 6]
    return f"{letter}{(a >> 4) & 0x3}{a & 0xF:X}{b >> 4:X}{b & 0xF:X}"
