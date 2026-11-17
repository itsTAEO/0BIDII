"""Keeps Link's status fresh while 0BIDII is talking to the car.

In the laptop app, the dashboard's poller hands every live reading to feed() (that's
what weights oil wear) and this re-reads fuel/odometer/lights/battery about once a
minute. Headless (`0bidii link serve`, the car box), it does its own light sampling.
"""

from __future__ import annotations

import logging
import threading
import time

from . import did_hunt
from .reader import SessionReader
from .status import read_status
from .store import LinkStore

log = logging.getLogger(__name__)

SAMPLE_KEYS = ["speed_mph", "rpm", "ect_f", "coolant_f", "load_pct"]


def compose(store: LinkStore, source: str | None = None, now: float | None = None) -> dict:
    """The JSON the phone gets: last car status + oil life worked out right now."""
    now = now or time.time()
    with store.lock:
        st = dict(store.last_status or {})
        st["oil"] = store.oil.estimate(now)
        st["odometer_set"] = store.tracker.odo_anchor_mi is not None or bool(st.get("odometer_source") == "car")
        st["oil_change_logged"] = store.oil.changed_at is not None
        st["honda_oil_found"] = store.recipe is not None
    if st.get("time"):
        st["age_s"] = round(now - st["time"])
    if source:
        st["source"] = source
    return st


def apply_calibration(store: LinkStore, ev: dict) -> dict:
    """Things you tell Link from the phone or the terminal. Never touches the car."""
    kind = ev.get("type")
    with store.lock:
        odo = store.tracker.tracked_mi
        if store.last_status and store.last_status.get("odometer_mi") is not None:
            odo = store.last_status["odometer_mi"]
        if kind == "oil_change":
            at = ev.get("odometer_mi")
            store.oil.record_oil_change(float(at) if at not in (None, "") else odo, ev.get("when"))
        elif kind == "dash_oil":
            store.oil.update_odometer(odo)
            store.oil.calibrate(float(ev["pct"]), ev.get("when"))
        elif kind == "set_odometer":
            store.tracker.set_odometer(float(ev["mi"]))
            if store.last_status is not None:
                store.last_status["odometer_mi"] = float(ev["mi"])
                store.last_status["odometer_source"] = "tracked"
        else:
            raise ValueError(f"Unknown setting: {kind!r}")
        store.save()
    return {"ok": True, "applied": kind}


class LinkMonitor(threading.Thread):
    def __init__(self, session, store: LinkStore | None = None, interval: float = 60.0,
                 sample: bool = False, sample_every: float = 2.0, source: str = "laptop"):
        super().__init__(daemon=True)
        self.session = session
        self.store = store or LinkStore()
        self.interval = interval
        self.sample = sample
        self.sample_every = sample_every
        self.source = source
        self.halt = threading.Event()
        self.kick = threading.Event()
        self._last_feed: float | None = None
        self.error: str | None = None
        self.fails = 0  # reads in a row that failed (headless serve reconnects after a few)

    # -- live readings from the dash poller (or our own sampling) ----------------
    def feed(self, values: dict) -> None:
        now = time.monotonic()
        dt = now - self._last_feed if self._last_feed else 0.0
        self._last_feed = now
        if not values:
            return
        coolant = values.get("ect_f") if values.get("ect_f") is not None else values.get("coolant_f")
        with self.store.lock:
            self.store.oil.feed_sample(values.get("speed_mph"), values.get("rpm"), coolant,
                                       values.get("load_pct"), dt)

    def refresh(self) -> dict:
        """Read the car once (read-only) and update everything."""
        r = SessionReader(self.session)
        with self.store.lock:
            st = read_status(r, self.store.tracker)
            if self.store.recipe:
                try:
                    pct = did_hunt.read_with_recipe(r, self.store.recipe)
                    if pct is not None:
                        self.store.oil.set_honda_value(pct)
                except Exception as exc:  # noqa: BLE001
                    log.debug("Honda oil-life read failed: %s", exc)
            self.store.oil.update_odometer(st["odometer_mi"])
            st["vin"] = self.session.vin
            st["vehicle"] = self.session.vehicle
            self.store.last_status = st
            self.store.save()
        self.error = None
        return compose(self.store, self.source)

    def status(self) -> dict:
        return compose(self.store, self.source)

    def run(self) -> None:
        next_refresh = 0.0
        while not self.halt.is_set():
            if self.session.connected:
                now = time.monotonic()
                if now >= next_refresh or self.kick.is_set():
                    self.kick.clear()
                    try:
                        self.refresh()
                        self.fails = 0
                    except Exception as exc:  # noqa: BLE001
                        self.error = str(exc)
                        self.fails += 1
                        log.debug("Link refresh failed: %s", exc)
                    next_refresh = time.monotonic() + self.interval
                if self.sample:
                    try:
                        self.feed(self.session.read(SAMPLE_KEYS))
                    except Exception as exc:  # noqa: BLE001
                        self.error = str(exc)
                        self.fails += 1
            else:
                self._last_feed = None
            self.halt.wait(self.sample_every if self.sample else 1.0)
