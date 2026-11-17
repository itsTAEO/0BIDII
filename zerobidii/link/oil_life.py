"""Oil-life estimate, Maintenance Minder style.

Honda's real oil-life number is computed by the engine computer from how the car is
driven (revs, temperatures, short trips) and isn't a standard OBD value. Until
did_hunt finds where it lives, this estimates it:

    oil life = 100 % - the larger of
        effective miles x learned wear rate      (driving)
        days since change / 365 x 100 %          (Honda's one-year limit)

"Effective miles" are odometer miles weighted by how hard they were on the oil:

- Miles driven while 0BIDII was reading the car get a weight from live data: cold
  engine (short trips, fuel dilution on turbo engines), very hot, high load, idling.
- Miles driven with nothing connected get the average weight seen so far.

The wear rate starts at 100 % per 7,500 miles and is learned from your dash: each
time you type in what the Maintenance Minder shows, the rate is refit to all your
readings since the last change. What it learns carries over to the next change.
"""

from __future__ import annotations

import time
from dataclasses import asdict, dataclass, field, fields

DAY = 86400.0
DEFAULT_RATE = 100 / 7500           # % per effective mile
RATE_MIN, RATE_MAX = 100 / 15000, 100 / 3000
MIN_CAL_MILES = 250                 # too early after a change to learn much
IDLE_MILES_PER_HOUR = 30            # an hour of idling wears oil about like 30 easy miles

# Honda's Maintenance Minder thresholds
DUE_SOON, DUE_NOW = 15, 5


def severity(speed_mph: float, rpm: float, coolant_f: float | None, load_pct: float | None) -> float:
    """How hard a stretch of driving is on the oil. 1.0 = easy, warm cruising."""
    w = 1.0
    if coolant_f is not None:
        if coolant_f < 140:
            w = max(w, 1.8)          # cold: condensation and fuel dilution
        elif coolant_f < 175:
            w = max(w, 1.3)
        elif coolant_f > 230:
            w = max(w, 1.4)
    if rpm > 4500 or (load_pct is not None and load_pct > 80):
        w = max(w, 1.5)
    return w


def status_for(pct: float | None) -> dict:
    if pct is None:
        return {"level": "unknown", "text": "Log your last oil change to start tracking"}
    if pct <= 0:
        return {"level": "past_due", "text": "Oil change past due"}
    if pct <= DUE_NOW:
        return {"level": "due_now", "text": "Oil change due now"}
    if pct <= DUE_SOON:
        return {"level": "due_soon", "text": "Oil change due soon"}
    return {"level": "ok", "text": "Oil life OK"}


@dataclass
class OilLife:
    changed_at: float | None = None        # unix time of the last change
    changed_odo_mi: float | None = None
    rate: float = DEFAULT_RATE             # learned; survives oil changes
    eff_mi: float = 0.0                    # effective miles since the change
    last_odo_mi: float | None = None
    live_mi_pending: float = 0.0           # miles seen live since the last odometer update
    live_eff_pending: float = 0.0
    weight_sum: float = 0.0                # for the average weight of live driving
    weight_mi: float = 0.0
    readings: list = field(default_factory=list)   # [{"t", "dash_pct", "eff_mi"}]
    honda_pct: float | None = None         # Honda's own number, once did_hunt finds it
    honda_at: float | None = None

    # -- persistence -----------------------------------------------------------
    def to_dict(self) -> dict:
        return asdict(self)

    @classmethod
    def from_dict(cls, d: dict | None) -> "OilLife":
        names = {f.name for f in fields(cls)}
        return cls(**{k: v for k, v in (d or {}).items() if k in names})

    # -- events ----------------------------------------------------------------
    def record_oil_change(self, odometer_mi: float | None, when: float | None = None) -> None:
        self.changed_at = when or time.time()
        self.changed_odo_mi = odometer_mi
        self.last_odo_mi = odometer_mi
        self.eff_mi = 0.0
        self.live_mi_pending = self.live_eff_pending = 0.0
        self.readings = []
        self.honda_pct = self.honda_at = None

    @property
    def avg_weight(self) -> float:
        return self.weight_sum / self.weight_mi if self.weight_mi > 1 else 1.15

    def feed_sample(self, speed_mph: float | None, rpm: float | None, coolant_f: float | None,
                    load_pct: float | None, dt_s: float) -> None:
        """One live reading covering dt_s seconds of driving."""
        if self.changed_at is None or not rpm or dt_s <= 0 or dt_s > 30:
            return
        speed = speed_mph or 0.0
        w = severity(speed, rpm, coolant_f, load_pct)
        if speed < 2:  # idling: counts as wear without miles
            self.live_eff_pending += IDLE_MILES_PER_HOUR * dt_s / 3600 * w
            return
        mi = speed * dt_s / 3600
        self.live_mi_pending += mi
        self.live_eff_pending += mi * w
        self.weight_sum += mi * w
        self.weight_mi += mi

    def update_odometer(self, odometer_mi: float | None) -> None:
        """Fold odometer miles into effective miles. Miles not seen live get the average weight."""
        if odometer_mi is None or self.changed_at is None:
            return
        if self.last_odo_mi is None:
            self.last_odo_mi = odometer_mi
            if self.changed_odo_mi is None:
                self.changed_odo_mi = odometer_mi
            return
        delta = odometer_mi - self.last_odo_mi
        if delta < 0 or delta > 5000:   # odometer re-set by hand, or nonsense: re-anchor
            self.last_odo_mi = odometer_mi
            return
        if self.live_mi_pending <= 0:          # nothing seen live (or only idling)
            self.eff_mi += self.live_eff_pending + delta * self.avg_weight
            self.live_eff_pending = 0.0
        else:
            # Live miles the odometer has caught up with move over; any extra stay pending
            # (the odometer can lag: PID 31 only counts whole km).
            seen = min(self.live_mi_pending, delta)
            frac = seen / self.live_mi_pending
            self.eff_mi += self.live_eff_pending * frac + (delta - seen) * self.avg_weight
            self.live_mi_pending -= seen
            self.live_eff_pending *= 1 - frac
        self.last_odo_mi = odometer_mi

    def calibrate(self, dash_pct: float, when: float | None = None) -> None:
        """You typed in what the dash shows. Refit the wear rate to every reading."""
        if not 0 <= dash_pct <= 100:
            raise ValueError("Oil life on the dash is between 0 and 100 %.")
        if self.changed_at is None:
            raise ValueError("Log your last oil change first, then the dash readings.")
        when = when or time.time()
        eff = self.eff_mi + self.live_eff_pending
        self.readings.append({"t": when, "dash_pct": float(dash_pct), "eff_mi": round(eff, 1)})
        self._refit()

    def _refit(self) -> None:
        num = den = 0.0
        for r in self.readings:
            used = 100 - r["dash_pct"]
            days = (r["t"] - self.changed_at) / DAY
            if r["eff_mi"] < MIN_CAL_MILES or days / 365 * 100 >= used - 2:
                continue  # too early, or the one-year limit is what the dash is showing
            num += r["eff_mi"] * used
            den += r["eff_mi"] ** 2
        if den:
            self.rate = min(RATE_MAX, max(RATE_MIN, num / den))

    def set_honda_value(self, pct: float, when: float | None = None) -> None:
        self.honda_pct, self.honda_at = float(pct), when or time.time()

    # -- answer ----------------------------------------------------------------
    def estimate(self, now: float | None = None) -> dict:
        now = now or time.time()
        if self.changed_at is None:
            return {"pct": None, "source": None, **status_for(None)}
        days = (now - self.changed_at) / DAY
        eff = self.eff_mi + self.live_eff_pending
        by_miles = eff * self.rate
        by_time = days / 365 * 100
        pct = max(0.0, 100 - max(by_miles, by_time))
        out = {
            "pct": round(pct),
            "source": "estimate",
            "limited_by": "time" if by_time > by_miles else "miles",
            "miles_since_change": (round(self.last_odo_mi - self.changed_odo_mi)
                                   if self.last_odo_mi is not None and self.changed_odo_mi is not None else None),
            "days_since_change": round(days),
            "miles_per_pct": round(1 / self.rate, 1),
            "calibrations": len(self.readings),
        }
        if self.honda_pct is not None and self.honda_at and now - self.honda_at < 7 * DAY:
            out |= {"pct": round(self.honda_pct), "source": "honda", "estimate_pct": round(pct)}
        return out | status_for(out["pct"])
