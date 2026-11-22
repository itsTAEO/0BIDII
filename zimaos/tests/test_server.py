import io
import json
import sys
import threading
import urllib.error
import urllib.request
import zipfile
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "app"))
import server  # noqa: E402


def start(tmp_path, password=""):
    store = server.Store(tmp_path)
    h = server.make_handler(store, ROOT / "app" / "web", password)
    srv = server.ThreadingHTTPServer(("127.0.0.1", 0), h)
    srv.daemon_threads = True
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return srv, f"http://127.0.0.1:{srv.server_address[1]}", store


def req(url, method="GET", body=None, headers=None, raw=False):
    data = None
    headers = dict(headers or {})
    if body is not None and not isinstance(body, bytes):
        data = json.dumps(body).encode()
        headers.setdefault("Content-Type", "application/json")
    elif isinstance(body, bytes):
        data = body
    r = urllib.request.Request(url, data=data, method=method, headers=headers)
    with urllib.request.urlopen(r, timeout=5) as resp:
        out = resp.read()
        return (resp, out) if raw else json.loads(out)


@pytest.fixture
def app(tmp_path):
    srv, url, store = start(tmp_path)
    yield url, store
    srv.shutdown()


def test_index_and_status(app):
    url, _ = app
    resp, html = req(url + "/", raw=True)
    assert b"0BIDII" in html
    st = req(url + "/api/status")
    assert st["app"] == "0bidii" and "Oil change" in st["categories"]
    resp, _ = req(url + "/manifest.webmanifest", raw=True)
    assert "manifest" in resp.headers["Content-Type"]


def test_static_traversal_blocked(app):
    url, _ = app
    with pytest.raises(urllib.error.HTTPError) as e:
        req(url + "/..%2f..%2fserver.py", raw=True)
    assert e.value.code == 404


def test_record_crud_receipts_and_export(app):
    url, store = app
    rec = req(url + "/api/records", "POST", {
        "date": "2026-10-01", "odometer": "31,200", "category": "Oil change", "title": "0W-20 + filter",
        "parts": "Honda 15400-PLM-A02", "cost_parts": 42.5, "cost_labor": 0, "diy": True, "notes": "Line 1\nLine | 2"})
    assert rec["odometer"] == 31200 and rec["cost_total"] == 42.5 and rec["diy"] is True

    jpg = b"\xff\xd8\xff\xe0fakejpeg"
    rc = req(url + f"/api/records/{rec['id']}/receipts?filename=..%2F..%2Fevil%20receipt.jpg", "POST", jpg,
             {"Content-Type": "image/jpeg"})
    assert rc["filename"] == "evil receipt.jpg"
    resp, got = req(url + f"/api/receipts/{rc['id']}/x.jpg", raw=True)
    assert got == jpg and resp.headers["Content-Type"] == "image/jpeg"

    with pytest.raises(urllib.error.HTTPError) as e:
        req(url + f"/api/records/{rec['id']}/receipts?filename=x.exe", "POST", b"MZ",
            {"Content-Type": "application/x-msdownload"})
    assert e.value.code == 415

    rec2 = req(url + f"/api/records/{rec['id']}", "PUT", {**rec, "title": "Oil + filter"})
    assert rec2["title"] == "Oil + filter" and len(rec2["receipts"]) == 1
    assert [r["id"] for r in req(url + "/api/records?q=filter")] == [rec["id"]]
    assert req(url + "/api/records?category=Brakes") == []

    resp, md = req(url + "/api/export.md?tzo=300", raw=True)
    md = md.decode()
    assert "attachment" in resp.headers["Content-Disposition"]
    assert "# 0BIDII Maintenance Log — 2023 Honda Civic Si" in md
    assert "### 2026-10-01 · Oil change · 31,200 mi" in md
    assert "Line \\| 2" not in md and "> Line | 2" in md  # notes kept verbatim in quote block
    assert f"/api/receipts/{rc['id']}/evil%20receipt.jpg" in md

    resp, zbytes = req(url + "/api/export.zip", raw=True)
    z = zipfile.ZipFile(io.BytesIO(zbytes))
    names = z.namelist()
    assert "0BIDII-maintenance-log.md" in names and "records.json" in names
    rname = [n for n in names if n.startswith("receipts/")][0]
    assert z.read(rname) == jpg
    assert rname in z.read("0BIDII-maintenance-log.md").decode()

    req(url + f"/api/records/{rec['id']}", "DELETE")
    assert req(url + "/api/records") == []
    assert list((store.dir / "receipts").iterdir()) == []


def test_bad_record_rejected(app):
    url, _ = app
    with pytest.raises(urllib.error.HTTPError) as e:
        req(url + "/api/records", "POST", {"date": "yesterday", "title": "x"})
    assert e.value.code == 400


def test_link_oil_life_and_reminders(app):
    url, _ = app
    from datetime import date, timedelta
    d = (date.today() - timedelta(days=30)).isoformat()
    req(url + "/api/records", "POST", {"date": d, "odometer": 30000, "category": "Oil change", "title": "Oil"})
    req(url + "/api/snapshot", "POST", {"odometer": 32500, "fuel": 61.2, "mil": False})
    link = req(url + "/api/link")
    assert link["odometer"] == 32500 and link["odometer_source"] == "car"
    assert link["oil_life"]["percent"] == 50  # 2,500 of 5,000 mi beats the time basis
    oil = next(r for r in link["reminders"] if r["category"] == "Oil change")
    assert oil["due_odometer"] == 35000 and oil["miles_left"] == 2500 and oil["status"] == "ok"
    req(url + "/api/snapshot", "POST", {"odometer": 34800})
    oil = next(r for r in req(url + "/api/link")["reminders"] if r["category"] == "Oil change")
    assert oil["status"] == "soon"


def test_telemetry_trip_stats_and_csv(app):
    url, _ = app
    t0 = 1_760_000_000_000
    samples = [{"ts": t0 + i * 1000, "speed": 60, "rpm": 2500 + i, "boost": 5.5, "coolant": 190} for i in range(61)]
    samples.append({"ts": t0, "bogus": 1})
    out = req(url + "/api/telemetry", "POST", {"trip": "abc12345", "samples": samples, "source": "iphone",
                                                "snapshot": {"fuel": 50, "odometer": 40000}})
    assert out["stored"] == 61
    req(url + "/api/telemetry", "POST", {"trip": "abc12345", "samples": [{"ts": t0 + 61000, "speed": 60}],
                                         "ended": "2026-11-16T10:00:00Z"})
    trips = req(url + "/api/trips")
    assert len(trips) == 1 and trips[0]["samples"] == 62 and trips[0]["ended"]
    assert abs(trips[0]["distance_mi"] - 61 / 60) < 0.01 and trips[0]["max_rpm"] == 2560
    resp, csv = req(url + f"/api/trips/{trips[0]['id']}/csv", raw=True)
    lines = csv.decode().splitlines()
    assert lines[0].startswith("time,") and len(lines) == 63
    assert lines[0].split(",") == ["time", "rpm", "speed_mph", "boost_psi", "coolant_f"]
    with pytest.raises(urllib.error.HTTPError):
        req(url + "/api/telemetry", "POST", {"trip": "../x", "samples": []})


def test_dtc_events(app):
    url, _ = app
    req(url + "/api/dtc", "POST", {"action": "read", "codes": ["P0420"], "mil": True})
    assert req(url + "/api/link")["snapshot"]["codes"] == ["P0420"]
    req(url + "/api/dtc", "POST", {"action": "cleared"})
    link = req(url + "/api/link")
    assert link["snapshot"]["codes"] == [] and link["snapshot"]["mil"] is False
    assert [e["action"] for e in req(url + "/api/dtc")] == ["cleared", "read"]


def test_password_and_cross_site(tmp_path):
    srv, url, _ = start(tmp_path, password="hunter22")
    try:
        assert req(url + "/api/status")["auth"] is True
        with pytest.raises(urllib.error.HTTPError) as e:
            req(url + "/api/records")
        assert e.value.code == 401
        with pytest.raises(urllib.error.HTTPError):
            req(url + "/api/login", "POST", {"password": "nope"})
        resp, _ = req(url + "/api/login", "POST", {"password": "hunter22"}, raw=True)
        cookie = resp.headers["Set-Cookie"].split(";")[0]
        assert req(url + "/api/records", headers={"Cookie": cookie}) == []
        with pytest.raises(urllib.error.HTTPError) as e:
            req(url + "/api/records", "POST", {"date": "2026-01-01", "title": "x"},
                {"Cookie": cookie, "Origin": "http://evil.example"})
        assert e.value.code == 403
    finally:
        srv.shutdown()


def test_settings(app):
    url, _ = app
    s = req(url + "/api/settings", "PUT", {"vehicle": {"nickname": "Rio II", "vin": "2HGFE1E5XPH000000"},
                                           "oil_interval_miles": "6000", "bogus": 1,
                                           "reminders": [{"category": "Brakes", "miles": "20000"}]})
    assert s["vehicle"]["nickname"] == "Rio II" and s["vehicle"]["model"] == "Civic"
    assert s["oil_interval_miles"] == 6000 and "bogus" not in s
    assert s["reminders"] == [{"category": "Brakes", "miles": 20000, "months": 0}]


def test_hunt_state_and_samples(app):
    url, _ = app
    assert req(url + "/api/hunt")["sample_bytes"] == 0
    st = req(url + "/api/hunt", "PUT", {"found": {"2614": "5A 01"}, "done": ["2600-26FF"], "junk": 1,
                                        "pins": [{"name": "Oil temp", "did": "2614", "offset": 0, "kind": "c40"}]})
    assert st["found"] == {"2614": "5A 01"} and "junk" not in st and st["pins"][0]["did"] == "2614"
    req(url + "/api/hunt/samples", "POST", {"samples": [{"t": 1, "did": "2614", "hex": "5A01", "ect": 80}]})
    req(url + "/api/hunt/samples", "POST", {"samples": [{"t": 2, "did": "2614", "hex": "5C01", "ect": 82}]})
    rows = req(url + "/api/hunt/samples")
    assert [r["t"] for r in rows] == [1, 2]
    assert req(url + "/api/hunt")["sample_bytes"] > 0
    req(url + "/api/hunt/samples", "DELETE")
    assert req(url + "/api/hunt/samples") == []


def test_csv_blanks_and_gap_marker(app):
    url, _ = app
    t0 = 1_760_000_000_000
    samples = [{"ts": t0, "rpm": 800, "map": 21, "baro": 101, "stft": 1.5},
               {"ts": t0 + 1000, "rpm": 810, "map": 22},
               {"ts": t0 + 61000, "rpm": 2500, "speed": 30, "gap": 60, "lambda": 1.0}]
    req(url + "/api/telemetry", "POST", {"trip": "gap12345", "samples": samples})
    tid = req(url + "/api/trips")[0]["id"]
    _, csv = req(url + f"/api/trips/{tid}/csv", raw=True)
    rows = [r.split(",") for r in csv.decode().splitlines()]
    assert rows[0] == ["time", "rpm", "speed_mph", "map_kpa", "baro_kpa", "stft_pct", "lambda", "gap_s"]
    assert rows[2][rows[0].index("stft_pct")] == ""  # not read that sample: blank, not carried forward
    assert rows[3][rows[0].index("gap_s")] == "60"
