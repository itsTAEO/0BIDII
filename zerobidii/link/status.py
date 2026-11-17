"""Vehicle status, HondaLink "Virtual Dashboard" style: fuel, range, mileage,
warning lights, 12 V battery. Standard OBD-II reads only."""

from __future__ import annotations

import time
from dataclasses import asdict, dataclass, fields

from .reader import Reader

KM_PER_MI = 1.609344
TANK_GAL = 12.4          # 2023 Civic Si
DEFAULT_MPG = 31.0       # EPA combined for the Si; learned from your driving after that
MPG_MIN, MPG_MAX = 12.0, 55.0
MIN_MPG_MILES = 25       # need this many miles between reads to learn MPG
FILL_UP_JUMP = 5.0       # fuel % going up by more than this = you filled up


@dataclass
class Tracker:
    """Odometer and MPG bookkeeping that survives restarts."""

    odo_anchor_mi: float | None = None    # odometer you typed in (or the car reported)
    odo_extra_km: float = 0.0             # km counted since that anchor
    last_dsc_km: int | None = None        # PID 31: km since codes were cleared
    odo_from_car: bool = False
    mpg: float = DEFAULT_MPG
    mpg_learned: int = 0                  # how many legs went into the average
    leg_odo_mi: float | None = None
    leg_fuel_pct: float | None = None

    def to_dict(self) -> dict:
        return asdict(self)

    @classmethod
    def from_dict(cls, d: dict | None) -> "Tracker":
        names = {f.name for f in fields(cls)}
        return cls(**{k: v for k, v in (d or {}).items() if k in names})

    @property
    def tracked_mi(self) -> float | None:
        if self.odo_anchor_mi is None:
            return None
        return self.odo_anchor_mi + self.odo_extra_km / KM_PER_MI

    def set_odometer(self, mi: float) -> None:
        if not 0 <= mi < 1_000_000:
            raise ValueError("That doesn't look like an odometer reading.")
        self.odo_anchor_mi, self.odo_extra_km = float(mi), 0.0
        self.leg_odo_mi = None

    def count_km(self, dsc_km: int | None) -> None:
        """PID 31 counts km since codes were last cleared. Add whatever it moved."""
        if dsc_km is None:
            return
        if self.last_dsc_km is not None:
            delta = dsc_km - self.last_dsc_km
            if delta < 0:             # codes were cleared: the counter restarted at 0
                delta = dsc_km
            if delta <= 3000:         # bigger jumps are nonsense; skip, re-anchor
                self.odo_extra_km += delta
        self.last_dsc_km = dsc_km

    def learn_mpg(self, odo_mi: float | None, fuel_pct: float | None) -> None:
        if odo_mi is None or fuel_pct is None:
            return
        if self.leg_odo_mi is None or self.leg_fuel_pct is None:
            self.leg_odo_mi, self.leg_fuel_pct = odo_mi, fuel_pct
            return
        miles = odo_mi - self.leg_odo_mi
        used_pct = self.leg_fuel_pct - fuel_pct
        if fuel_pct - self.leg_fuel_pct > FILL_UP_JUMP or miles < 0:  # filled up / odometer reset
            self.leg_odo_mi, self.leg_fuel_pct = odo_mi, fuel_pct
            return
        if miles < MIN_MPG_MILES or used_pct < 3:
            return
        mpg = miles / (used_pct / 100 * TANK_GAL)
        if MPG_MIN <= mpg <= MPG_MAX:
            k = 1 / min(self.mpg_learned + 2, 8)   # quick at first, then a rolling average
            self.mpg = round(self.mpg * (1 - k) + mpg * k, 1)
            self.mpg_learned += 1
        self.leg_odo_mi, self.leg_fuel_pct = odo_mi, fuel_pct


def battery_verdict(volts: float | None, engine_running: bool) -> str:
    if volts is None:
        return "Couldn't read the battery"
    if engine_running:
        if volts >= 13.2:
            return "Charging normally"
        return "Engine's running but it isn't charging well"
    if volts >= 12.6:
        return "Healthy"
    if volts >= 12.4:
        return "OK"
    if volts >= 12.2:
        return "Low. A drive will top it up"
    return "Very low. Charge it or have it tested"


def _u16(b: bytes) -> int:
    return (b[0] << 8) | b[1]


def read_status(r: Reader, tr: Tracker) -> dict:
    """Read the car once and update the tracker. Returns a plain dict (JSON-ready)."""
    fuel_raw = r.obd(0x01, 0x2F)
    fuel_pct = round(fuel_raw[0] * 100 / 255, 1) if fuel_raw else None

    mil_raw = r.obd(0x01, 0x01)
    mil_on = bool(mil_raw[0] & 0x80) if mil_raw else None
    dtc_count = (mil_raw[0] & 0x7F) if mil_raw else None

    rpm_raw = r.obd(0x01, 0x0C)
    rpm = _u16(rpm_raw) / 4 if rpm_raw and len(rpm_raw) >= 2 else None
    running = bool(rpm and rpm > 300)

    odo_raw = r.obd(0x01, 0xA6)
    if odo_raw and len(odo_raw) >= 4:
        car_mi = int.from_bytes(odo_raw[:4], "big") / 10 / KM_PER_MI
        tr.odo_anchor_mi, tr.odo_extra_km, tr.odo_from_car = car_mi, 0.0, True
        tr.last_dsc_km = None
        odometer, odo_source = car_mi, "car"
    else:
        dsc_raw = r.obd(0x01, 0x31)
        tr.count_km(_u16(dsc_raw) if dsc_raw and len(dsc_raw) >= 2 else None)
        tr.odo_from_car = False
        odometer = tr.tracked_mi
        odo_source = "tracked" if odometer is not None else None

    volts = r.battery_volts()
    tr.learn_mpg(odometer, fuel_pct)

    gal = round(fuel_pct / 100 * TANK_GAL, 1) if fuel_pct is not None else None
    return {
        "time": time.time(),
        "fuel_pct": fuel_pct,
        "fuel_gal": gal,
        "tank_gal": TANK_GAL,
        "range_mi": round(gal * tr.mpg) if gal is not None else None,
        "mpg": tr.mpg,
        "mpg_learned": tr.mpg_learned > 0,
        "odometer_mi": round(odometer, 1) if odometer is not None else None,
        "odometer_source": odo_source,
        "dsc_km": tr.last_dsc_km,
        "mil_on": mil_on,
        "dtc_count": dtc_count,
        "engine_running": running,
        "battery_v": volts,
        "battery_verdict": battery_verdict(volts, running),
    }
