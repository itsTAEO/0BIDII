"""0BIDII Link: status, oil life, the oil-life hunter, the phone server and relay."""

import json
import os
import time
import urllib.error
import urllib.request

import pytest

os.environ.setdefault("OBIDI_HOME", "/tmp/obidi_test_home")

from zerobidii.elm327 import READ_ONLY_SERVICES  # noqa: E402
from zerobidii.link import did_hunt, oil_life, server  # noqa: E402
from zerobidii.link.monitor import LinkMonitor, apply_calibration, compose  # noqa: E402
from zerobidii.link.reader import DidReply, SessionReader, read_request_bytes  # noqa: E402
from zerobidii.link.status import Tracker, read_status  # noqa: E402
from zerobidii.link.store import LinkStore  # noqa: E402
from zerobidii.mock import MockTransport  # noqa: E402
from zerobidii.session import Session  # noqa: E402

DAY = 86400


class FakeCivic:
    """Reader-level fake. Odometer PID optional; oil life hidden in a cluster DID."""

    def __init__(self, odometer_pid=False, fuel=60.0, dsc_km=1000, volts=12.6, oil=80):
        self.odometer_pid, self.fuel, self.dsc_km, self.volts, self.oil = odometer_pid, fuel, dsc_km, volts, oil
        self.odo_km = 20000.0
        self.mil, self.codes, self.rpm = False, 0, 0
        self.sent = []

    def obd(self, mode, pid):
        assert mode == 0x01
        return {
            0x01: bytes([(0x80 if self.mil else 0) | self.codes, 0, 0, 0]),
            0x0C: (self.rpm * 4).to_bytes(2, "big"),
            0x2F: bytes([round(self.fuel * 255 / 100)]),
            0x31: int(self.dsc_km).to_bytes(2, "big"),
            0xA6: int(self.odo_km * 10).to_bytes(4, "big") if self.odometer_pid else None,
        }.get(pid)

    def battery_volts(self):
        return self.volts

    def read_did(self, header, did):
        self.sent.append(read_request_bytes(did))
        if header == "18DA60F1":
            if did == 0x2210:
                return DidReply(True, bytes([0x01, 0x7F, self.oil, 0x00]))
            if did == 0x2211:
                return DidReply(True, bytes([0x03, round(time.time()) % 7]))
            return DidReply(False, nrc=0x31)
        return DidReply(False, timeout=True)


def mock_session():
    s = Session()
    t = MockTransport()
    s.attach(t)
    return s, t


def assert_only_reads(sent):
    """Everything that reached the adapter was an allowed AT command or a read-only service."""
    for cmd in sent:
        if cmd.startswith("AT"):
            continue
        assert int(cmd[:2], 16) in READ_ONLY_SERVICES, f"non-read request sent: {cmd}"


# ------------------------------------------------------------------ status


def test_status_reads_fuel_lights_battery_and_range():
    car = FakeCivic(fuel=50)
    car.mil, car.codes = True, 2
    st = read_status(car, Tracker())
    assert st["fuel_pct"] == pytest.approx(50, abs=0.3)
    assert st["fuel_gal"] == pytest.approx(6.2, abs=0.05)
    assert st["range_mi"] == pytest.approx(6.2 * 31, abs=3)
    assert st["mil_on"] is True and st["dtc_count"] == 2
    assert st["battery_v"] == 12.6 and st["battery_verdict"] == "Healthy"
    assert st["odometer_mi"] is None  # no odometer PID and nothing set yet


def test_odometer_from_the_car_when_it_answers():
    st = read_status(FakeCivic(odometer_pid=True), Tracker())
    assert st["odometer_source"] == "car"
    assert st["odometer_mi"] == pytest.approx(20000 / 1.609344, abs=0.1)


def test_tracked_odometer_survives_clearing_codes():
    car, tr = FakeCivic(dsc_km=1000), Tracker()
    tr.set_odometer(15000)
    read_status(car, tr)
    # PID 31 counts whole km, so the tracked odometer is good to about half a mile
    car.dsc_km = 1161                                         # +100 mi
    assert read_status(car, tr)["odometer_mi"] == pytest.approx(15100, abs=0.6)
    car.dsc_km = 0                                            # codes cleared
    assert read_status(car, tr)["odometer_mi"] == pytest.approx(15100, abs=0.6)
    car.dsc_km = 80                                           # +50 mi
    st = read_status(car, tr)
    assert st["odometer_source"] == "tracked"
    assert st["odometer_mi"] == pytest.approx(15150, abs=0.6)


def test_mpg_learns_and_skips_fill_ups():
    car, tr = FakeCivic(odometer_pid=True, fuel=90), Tracker()
    read_status(car, tr)
    car.odo_km += 100 * 1.609344                              # 100 mi on 25 % of 12.4 gal = 32.3 mpg
    car.fuel = 65
    read_status(car, tr)
    assert tr.mpg_learned == 1 and 31 < tr.mpg < 33
    car.fuel = 100                                            # filled up: not a leg
    read_status(car, tr)
    assert tr.mpg_learned == 1


def test_battery_verdicts():
    car = FakeCivic(volts=14.1)
    car.rpm = 800
    assert read_status(car, Tracker())["battery_verdict"] == "Charging normally"
    assert read_status(FakeCivic(volts=12.0), Tracker())["battery_verdict"].startswith("Very low")


# ------------------------------------------------------------------ oil life


def test_oil_life_needs_an_oil_change_first():
    o = oil_life.OilLife()
    assert o.estimate()["pct"] is None
    with pytest.raises(ValueError):
        o.calibrate(80)


def test_oil_life_counts_odometer_miles_and_follows_honda_thresholds():
    now = time.time()
    o = oil_life.OilLife()
    o.record_oil_change(10000, when=now)
    o.update_odometer(10000)
    o.update_odometer(13000)                                  # 3000 unseen miles at the average weight
    est = o.estimate(now)
    assert est["pct"] == pytest.approx(100 - 3000 * 1.15 * 100 / 7500, abs=1)
    assert est["level"] == "ok" and est["miles_since_change"] == 3000
    assert oil_life.status_for(14)["level"] == "due_soon"
    assert oil_life.status_for(5)["level"] == "due_now"
    assert oil_life.status_for(0)["level"] == "past_due"


def test_oil_life_one_year_limit():
    now = time.time()
    o = oil_life.OilLife()
    o.record_oil_change(10000, when=now - 300 * DAY)
    est = o.estimate(now)
    assert est["limited_by"] == "time" and est["pct"] == pytest.approx(100 - 300 / 365 * 100, abs=1)


def test_oil_life_learns_from_the_dash_and_keeps_it_after_a_change():
    now = time.time()
    o = oil_life.OilLife()
    o.record_oil_change(0, when=now - 30 * DAY)
    o.update_odometer(0)
    o.update_odometer(2000)                                   # 2300 effective miles
    o.calibrate(60, when=now)                                 # dash says 60 % -> 40 % used
    assert 1 / o.rate == pytest.approx(2300 / 40, rel=0.02)   # ~57.5 effective mi per %
    assert o.estimate(now)["pct"] == pytest.approx(60, abs=1)
    learned = o.rate
    o.record_oil_change(2000)
    assert o.rate == learned and o.estimate()["pct"] == 100


def test_cold_and_hard_driving_wear_faster():
    warm, cold = oil_life.OilLife(), oil_life.OilLife()
    for o in (warm, cold):
        o.record_oil_change(0)
    for _ in range(600):
        warm.feed_sample(60, 2200, 195, 40, 1.0)
        cold.feed_sample(60, 2200, 110, 40, 1.0)
    assert warm.live_mi_pending == pytest.approx(10, abs=0.01)
    assert cold.live_eff_pending > warm.live_eff_pending * 1.7
    warm.update_odometer(0)
    warm.update_odometer(10)
    assert warm.eff_mi == pytest.approx(10, abs=0.05) and warm.live_mi_pending == pytest.approx(0, abs=1e-6)


# ------------------------------------------------------------------ hunter


def test_sweep_only_sends_reads_and_resumes(tmp_path):
    car = FakeCivic()
    res = did_hunt.sweep(car, "18DA60F1", tmp_path, 0x2200, 0x221F)
    assert res.finished and set(res.found) == {0x2210, 0x2211}
    assert all(req[0] == 0x22 and len(req) == 3 for req in car.sent)
    car.sent.clear()
    res = did_hunt.sweep(car, "18DA60F1", tmp_path, 0x2200, 0x221F)
    assert car.sent == []                                     # already done, nothing re-sent


def test_sweep_stops_on_low_battery_and_missing_module(tmp_path):
    res = did_hunt.sweep(FakeCivic(volts=12.0), "18DA60F1", tmp_path, 0, 0xFF)
    assert not res.finished and "battery" in res.stopped_reason
    res = did_hunt.sweep(FakeCivic(), "18DA10F1", tmp_path, 0, 0xFFF)
    assert not res.finished and "isn't answering" in res.stopped_reason


def test_header_check_refuses_odd_targets():
    for bad in ("7DF0", "18DB33F1", "zz", "18DA60"):
        with pytest.raises(ValueError):
            did_hunt.check_header(bad)
    assert did_hunt.check_header(" 18da60f1 ") == "18DA60F1"
    assert did_hunt.module_header("meter") == "18DA60F1"


def test_rank_finds_the_hidden_oil_byte():
    car = FakeCivic()
    snaps = []
    for pct in (92, 71, 48):
        car.oil = pct
        snaps.append(did_hunt.snapshot(car, "18DA60F1", [0x2210, 0x2211], pct))
    best = did_hunt.rank(snaps)[0]
    assert (best["did"], best["offset"], best["scale"], best["mean_error"]) == ("2210", 2, "byte = %", 0)
    recipe = {k: best[k] for k in ("header", "did", "offset", "width", "scale")}
    car.oil = 33
    assert did_hunt.read_with_recipe(car, recipe) == 33


def test_rank_needs_different_dash_readings():
    s = did_hunt.snapshot(FakeCivic(), "18DA60F1", [0x2210], 80)
    with pytest.raises(ValueError):
        did_hunt.rank([s, s])


# ------------------------------------------------------------------ on the demo car


def test_link_on_the_demo_car_reads_only(tmp_path):
    s, t = mock_session()
    mon = LinkMonitor(s, LinkStore(tmp_path))
    st = mon.refresh()
    assert 55 < st["fuel_pct"] <= 62 and st["mil_on"] is False and st["battery_v"] == 14.2
    assert st["odometer_mi"] is None and st["dsc_km"] >= 4210   # demo car doesn't answer 01A6
    r = SessionReader(s)
    assert r.read_did("18DA60F1", 0x2210).data[2] == 73        # Honda's number in the cluster
    res = did_hunt.sweep(r, "18DA60F1", tmp_path / "hunt", 0x2208, 0x2212)
    assert set(res.found) == {0x2210, 0x2211}
    assert s.read(["rpm"])["rpm"] is not None                  # back on the engine computer afterwards
    assert_only_reads(t.sent)


def test_recipe_switches_oil_life_to_hondas_number(tmp_path):
    s, t = mock_session()
    store = LinkStore(tmp_path)
    apply_calibration(store, {"type": "oil_change", "odometer_mi": 1000})
    store.recipe = {"header": "18DA60F1", "did": "2210", "offset": 2, "width": 1, "scale": "byte = %"}
    st = LinkMonitor(s, store).refresh()
    assert st["oil"]["source"] == "honda" and st["oil"]["pct"] == 73


def test_settings_persist_and_never_touch_the_car(tmp_path):
    store = LinkStore(tmp_path)
    apply_calibration(store, {"type": "set_odometer", "mi": 15000})
    apply_calibration(store, {"type": "oil_change"})
    again = LinkStore(tmp_path)
    assert again.tracker.odo_anchor_mi == 15000
    assert again.oil.changed_odo_mi == 15000
    assert compose(again)["oil"]["pct"] == 100
    with pytest.raises(ValueError):
        apply_calibration(store, {"type": "clear_codes"})


# ------------------------------------------------------------------ phone server + relay


def _req(url, key=None, body=None):
    headers = {"X-Link-Key": key} if key else {}
    data = None
    if body is not None:
        data, headers["Content-Type"] = json.dumps(body).encode(), "application/json"
    req = urllib.request.Request(url, data=data, headers=headers, method="POST" if body is not None else "GET")
    try:
        with urllib.request.urlopen(req, timeout=5) as r:
            return r.status, r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.read()


def test_phone_server_needs_the_key_and_has_no_service_routes(tmp_path):
    s, t = mock_session()
    mon = LinkMonitor(s, LinkStore(tmp_path))
    mon.refresh()
    srv = server.start(server.make_handler("sekrit", monitor=mon), "127.0.0.1", 18099)
    base = f"http://127.0.0.1:{srv.server_address[1]}"
    try:
        code, page = _req(base + "/")
        assert code == 200 and b"0BIDII Link" in page
        assert _req(base + "/icon-180.png")[0] == 200
        assert json.loads(_req(base + "/manifest.webmanifest")[1])["display"] == "standalone"
        assert _req(base + "/api/status")[0] == 401
        assert _req(base + "/api/status", "nope")[0] == 401
        code, body = _req(base + "/api/status", "sekrit")
        st = json.loads(body)
        assert code == 200 and st["mode"] == "local" and st["fuel_pct"] > 0 and st["connected"]
        # settings from the phone
        assert _req(base + "/api/calibrate", "sekrit", {"type": "dash_oil", "pct": 80})[0] == 400  # no oil change yet
        assert _req(base + "/api/calibrate", "sekrit", {"type": "dash_oil", "pct": 180})[0] == 400
        code, body = _req(base + "/api/calibrate", "sekrit", {"type": "oil_change", "odometer_mi": 18000})
        assert code == 200 and json.loads(body)["status"]["oil"]["pct"] == 100
        # nothing that could reach service.py
        for path in ("/api/service/clear", "/api/service/raw", "/api/connect", "/api/push"):
            assert _req(base + path, "sekrit", {"confirm": "CLEAR"})[0] == 404
    finally:
        srv.shutdown()
    assert_only_reads(t.sent)


def test_car_box_pushes_to_relay_and_picks_up_phone_settings(tmp_path):
    relay = server.Relay()
    relay.path = tmp_path / "relay.json"
    relay.status, relay.queue = None, []
    rsrv = server.start(server.make_handler("relaykey", relay=relay), "127.0.0.1", 18199)
    base = f"http://127.0.0.1:{rsrv.server_address[1]}"
    s, t = mock_session()
    box = LinkMonitor(s, LinkStore(tmp_path / "box"), source="car box")
    box.refresh()
    try:
        # phone, far from the car, logs an oil change: waits on the relay
        code, body = _req(base + "/api/calibrate", "relaykey", {"type": "oil_change", "odometer_mi": 20000})
        assert code == 200 and json.loads(body)["queued"] == 1
        assert _req(base + "/api/push", "wrong", {"status": {}})[0] == 401
        pusher = server.Pusher(box, base, "relaykey")
        events = pusher.push_once()
        assert [e["type"] for e in events] == ["oil_change"]
        assert box.store.oil.changed_odo_mi == 20000          # applied on the car box
        pusher.push_once()
        st = json.loads(_req(base + "/api/status", "relaykey")[1])
        assert st["mode"] == "relay" and st["source"] == "car box" and st["pending"] == 0
        assert st["fuel_pct"] > 0 and st["oil"]["pct"] == 100 and st["box_seen_s"] <= 1
    finally:
        rsrv.shutdown()
    assert_only_reads(t.sent)


def test_laptop_phone_button_shares_and_stops(tmp_path, monkeypatch):
    from zerobidii import webdash
    from zerobidii.link import store as store_mod

    monkeypatch.setattr(store_mod, "link_dir", lambda: tmp_path)
    s = Session()
    srv, poller, url, link = webdash.serve(s, http_port=18288, open_browser=False, connect_mock=True, auto_connect=False)
    import threading
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    try:
        for _ in range(50):
            if link.state == "live":
                break
            time.sleep(0.1)
        code, body = _req(url + "api/link/share", None, {"on": True})
        info = json.loads(body)
        assert code == 200 and info["sharing"] and info["urls"][0].startswith("http://")
        try:
            import qrcode  # noqa: F401  (optional: the QR code is a Recommends)
            assert _req(url + "api/link/qr.svg")[0] == 200
        except ImportError:
            assert _req(url + "api/link/qr.svg")[0] == 404
        code, body = _req(info["local_url"].split("?")[0] + "api/status", info["local_url"].split("k=")[1])
        assert code == 200 and json.loads(body)["mode"] == "local"
        assert json.loads(_req(url + "api/link/share", None, {"on": False})[1])["sharing"] is False
    finally:
        poller.halt.set()
        srv.shutdown()
        s.disconnect()
        from zerobidii.session import save_config
        save_config(link_share=False)
