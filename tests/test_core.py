import csv
import os
import time

import pytest

os.environ.setdefault("OBIDI_HOME", "/tmp/obidi_test_home")

from zerobidii import session as session_mod  # noqa: E402
from zerobidii.elm327 import ELM327, SafetyBlock  # noqa: E402
from zerobidii.mock import MockTransport  # noqa: E402
from zerobidii.pids import decode_dtc  # noqa: E402
from zerobidii.session import Session, summarize_log  # noqa: E402


def make(**kw):
    s = Session()
    t = MockTransport(**kw)
    s.attach(t)
    return s, t


# ---------------------------------------------------------------- safety lock


@pytest.mark.parametrize("service", [0x04, 0x10, 0x11, 0x14, 0x27, 0x2E, 0x2F, 0x31, 0x34, 0x3D])
def test_write_services_are_refused_and_never_sent(service):
    s, t = make()
    before = list(t.sent)
    with pytest.raises(SafetyBlock):
        s.elm.query(service, b"\x01\x02")
    assert t.sent == before  # nothing reached the adapter


@pytest.mark.parametrize("cmd", ["ATMA", "ATWS", "ATPP0CSV01", "ATBRD23", "AT SH 7E0;04"])
def test_risky_or_odd_at_commands_are_refused(cmd):
    s, t = make()
    with pytest.raises(SafetyBlock):
        s.elm.at(cmd)


def test_trouble_code_reading_never_sends_clear():
    s, t = make()
    s.trouble_codes()
    assert not any(c == "04" or c.startswith("04") for c in t.sent)


# ---------------------------------------------------------------- protocol


@pytest.mark.parametrize("bits", [29, 11])
def test_connect_and_read_on_both_can_id_sizes(bits):
    s, _ = make(id_bits=bits)
    assert s.elm.id_bits == bits
    assert s.vin == "2HGFE1E54PH000001"  # multi-frame reassembly works
    assert s.vehicle["label"] == "2023 Honda" and s.vehicle["check_digit_ok"]
    v = s.read()
    assert v["rpm"] == pytest.approx(750, abs=5)
    assert v["baro_kpa"] == 101
    assert v["ect_f"] is not None and v["iat1_f"] is not None


def test_falls_back_when_car_rejects_multi_pid_requests():
    s, _ = make(multi_pid=False)
    v = s.read(["rpm", "map_kpa", "baro_kpa", "speed_mph", "timing_deg"])
    assert s._batching_ok is False
    assert all(v[k] is not None for k in ("rpm", "map_kpa", "baro_kpa", "speed_mph", "timing_deg"))


def test_boost_and_post_intercooler_temp_during_pull():
    s, t = make()
    t.car.t0 = time.monotonic() - 40  # jump into the boost pull of the loop
    v = s.read(["boost_psi", "iat1_f", "iat2_f", "knock_control"])
    assert v["boost_psi"] > 5
    assert v["iat2_f"] > v["iat1_f"]
    assert 0 <= v["knock_control"] <= 2


def test_unsupported_standard_pid_is_hidden():
    s, _ = make()
    assert "coolant_f" not in s.available_keys()  # 0105 not supported on this "car"
    assert "ect_f" in s.available_keys()  # forum PID still tried


def test_dtc_decoding():
    assert decode_dtc(bytes([0x03, 0x01])) == "P0301"
    assert decode_dtc(bytes([0x40, 0x35])) == "C0035"
    assert decode_dtc(bytes([0xC1, 0x00])) == "U0100"


def test_trouble_codes_reported(monkeypatch):
    monkeypatch.setenv("OBIDI_MOCK_DTC", "1")
    s, _ = make()
    assert s.trouble_codes()["stored"] == [{"code": "P0301", "module": "ECM"}]


def test_iso_tp_reassembly_with_padding():
    frames = [
        bytes.fromhex("1014490201313233"),
        bytes.fromhex("2134353637383930"),
        bytes.fromhex("2241424344454647"),
    ]
    (reply,) = ELM327._reassemble("18DAF110", frames)
    assert reply.module == "ECM"
    assert reply.payload == bytes.fromhex("490201") + b"1234567890ABCDEFG"[: 0x14 - 3]


# ---------------------------------------------------------------- logging / discovery


def test_logging_writes_csv_and_summary(tmp_path, monkeypatch):
    monkeypatch.setattr(session_mod, "LOG_DIR", tmp_path)
    s, _ = make()
    st = s.start_logging(interval_s=0.1, label="unit test")
    time.sleep(0.8)
    st = s.stop_logging()
    assert st["rows"] >= 3 and not st["logging"]
    with open(st["file"]) as fh:
        rows = list(csv.reader(fh))
    assert rows[0][:3] == ["timestamp", "elapsed_s", "rpm (rpm)"]
    summ = summarize_log(st["file"])
    assert summ["rows"] == len(rows) - 1
    assert "rpm (rpm)" in summ["stats"]


def test_summary_flags_lean_trims(tmp_path):
    p = tmp_path / "x.csv"
    p.write_text("timestamp,elapsed_s,ltft_pct (%),module_v (V)\nt,0,12.5,13.9\nt,1,13.0,11.6\n")
    flags = " ".join(summarize_log(p)["flags"])
    assert "Long-term fuel trim" in flags and "voltage" in flags


def test_discovery_finds_knock_did(tmp_path, monkeypatch):
    monkeypatch.setattr(session_mod, "DISCOVERY_DIR", tmp_path)
    s, t = make()
    res = s.discover(0x2660, 0x2664)
    assert [h["did"] for h in res["mode22_scan"]["answered"]] == ["2662"]
    assert os.path.exists(res["saved_to"])
    # discovery only ever sends read services
    obd = [c for c in t.sent if not c.startswith("AT")]
    assert all(c[:2] in ("01", "03", "07", "09", "0A", "22") for c in obd)


# ---------------------------------------------------------------- packaging


def test_claude_launch_command_outside_and_inside_flatpak(monkeypatch):
    from zerobidii import cli

    monkeypatch.setattr(cli, "FLATPAK_ID", None)
    monkeypatch.delenv("OBIDI_LAUNCHER", raising=False)
    plain = cli._server_launch("/dev/rfcomm0", False)
    assert plain["args"][-3:] == ["mcp", "--port", "/dev/rfcomm0"]

    monkeypatch.setenv("OBIDI_LAUNCHER", "/usr/bin/0bidii")
    assert cli._server_launch(None, False) == {"command": "/usr/bin/0bidii", "args": ["mcp"]}

    monkeypatch.setattr(cli, "FLATPAK_ID", "io.github.zerobidii.ZeroBIDII")
    fp = cli._server_launch(None, True)
    assert fp == {
        "command": "flatpak",
        "args": ["run", "--command=0bidii", "io.github.zerobidii.ZeroBIDII", "mcp", "--mock"],
    }


# ---------------------------------------------------------------- cluster look


def test_cluster_renders_with_live_and_missing_data():
    import io as _io

    from rich.console import Console

    from zerobidii.cluster import MIN_WIDTH, render_dashboard

    s, t = make()
    t.car.t0 = time.monotonic() - 40  # boost pull, redline-ish rpm
    c = Console(width=MIN_WIDTH, file=_io.StringIO(), color_system=None)
    for values in (s.read(), {}, {"rpm": 9000, "speed_mph": 200, "boost_psi": 40}):
        c.print(render_dashboard(values, {"mock": True, "started": time.time()}, 5.0))
    out = c.file.getvalue()
    assert "mph" in out and "DEMO" in out


# ---------------------------------------------------------------- graphical dash


def _start_dash(monkeypatch, tmp_path, **kw):
    import threading as _th

    from zerobidii import session as sm
    from zerobidii import webdash

    monkeypatch.setattr(sm, "CONFIG_FILE", tmp_path / "config.json")
    monkeypatch.setattr(webdash, "load_config", sm.load_config)
    s = Session()
    server, poller, url, link = webdash.serve(s, http_port=18088, open_browser=False, **kw)
    _th.Thread(target=server.serve_forever, daemon=True).start()
    return s, server, poller, url, link


def _get(url):
    import json as _json
    import urllib.request

    return _json.load(urllib.request.urlopen(url, timeout=5))


def _post(url, body):
    import json as _json
    import urllib.request

    req = urllib.request.Request(url, data=_json.dumps(body).encode(), headers={"Content-Type": "application/json"})
    return _json.load(urllib.request.urlopen(req, timeout=5))


def _wait(fn, timeout=8.0):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        v = fn()
        if v:
            return v
        time.sleep(0.15)
    raise AssertionError("timed out")


def test_dash_opens_offline_then_connects_from_the_page(monkeypatch, tmp_path):
    import urllib.request

    s, server, poller, url, link = _start_dash(monkeypatch, tmp_path)
    try:
        page = urllib.request.urlopen(url, timeout=5).read().decode()
        assert "<title>0BIDII</title>" in page and "Pairing mode" in page

        st = _get(url + "api/status")
        assert st["app"] == "0bidii" and st["link"]["state"] == "offline"

        bad = urllib.request.Request(url, headers={"Host": "evil.example"})
        with pytest.raises(urllib.error.HTTPError) as err:
            urllib.request.urlopen(bad, timeout=5)
        assert err.value.code == 403

        with pytest.raises(urllib.error.HTTPError) as err:  # garbage address is refused
            _post(url + "api/connect", {"port": "bt:not-a-mac"})
        assert err.value.code == 400

        _post(url + "api/connect", {"mock": True})
        _wait(lambda: _get(url + "api/status")["link"]["state"] == "live")

        with urllib.request.urlopen(url + "events", timeout=5) as resp:
            def live_snapshot():
                line = resp.readline().decode()
                if line.startswith("data:"):
                    snap = __import__("json").loads(line[5:])
                    return snap if snap["values"].get("rpm") is not None else None
            snap = _wait(live_snapshot)
        assert snap["link"]["mock"] is True

        _post(url + "api/disconnect", {})
        assert _get(url + "api/status")["link"]["state"] == "offline"
    finally:
        poller.halt.set()
        server.shutdown()
        server.server_close()


def test_pairing_mode_through_the_page(monkeypatch, tmp_path):
    from pathlib import Path

    fake = Path(__file__).parent / "fakes" / "bluetoothctl"
    monkeypatch.setenv("OBIDI_BLUETOOTHCTL", str(fake))
    monkeypatch.setenv("FAKE_BT_STATE", str(tmp_path / "paired"))
    s, server, poller, url, link = _start_dash(monkeypatch, tmp_path)
    try:
        assert _get(url + "api/status")["can_pair"] is True
        _post(url + "api/pair/scan", {"seconds": 4})
        st = _wait(lambda: (lambda x: x if not x["job"] and x["devices"] else None)(_get(url + "api/pair/status")))
        vee = st["devices"][0]
        assert vee["name"] == "VEEPEAK" and vee["likely_obd"]

        _post(url + "api/pair/pair", {"mac": vee["mac"], "pin": "0000"})
        st = _wait(lambda: (lambda x: x if not x["job"] and x["result"] else None)(_get(url + "api/pair/status")))
        assert st["result"]["paired"] is False and "PIN" in st["result"]["message"]

        _post(url + "api/pair/pair", {"mac": vee["mac"], "pin": "1234"})
        st = _wait(lambda: (lambda x: x if not x["job"] and x["result"] and x["result"]["paired"] else None)(
            _get(url + "api/pair/status")))
        assert st["result"]["trusted"] is True

        adapters = _get(url + "api/adapters")["adapters"]
        assert any(a["port"] == f"bt:{vee['mac']}" and a["kind"] == "bluetooth" for a in adapters)

        import urllib.request
        with pytest.raises(urllib.error.HTTPError):  # PIN must be digits (nothing odd reaches bluetoothctl)
            _post(url + "api/pair/pair", {"mac": vee["mac"], "pin": "12;quit"})
    finally:
        poller.halt.set()
        server.shutdown()
        server.server_close()


def test_remembered_adapter_reconnects_on_start(monkeypatch, tmp_path):
    from zerobidii import session as sm

    monkeypatch.setattr(sm, "CONFIG_FILE", tmp_path / "config.json")
    sm.save_config(last_port="/dev/does-not-exist", auto_connect=True)
    s, server, poller, url, link = _start_dash(monkeypatch, tmp_path)
    try:
        st = _wait(lambda: (lambda x: x if x["link"]["state"] == "error" else None)(_get(url + "api/status")))
        assert st["link"]["target"] == "/dev/does-not-exist"  # it tried, failed cleanly, page stays up
    finally:
        poller.halt.set()
        server.shutdown()
        server.server_close()


# ---------------------------------------------------------------- app window


def test_plain_command_opens_the_app_window():
    from zerobidii.cli import default_to_app

    assert default_to_app([]) == ["app"]
    assert default_to_app(["--mock"]) == ["app", "--mock"]
    assert default_to_app(["--port", "bt:00:1D:A5:68:98:8B"]) == ["app", "--port", "bt:00:1D:A5:68:98:8B"]
    assert default_to_app(["gauge"]) == ["gauge"]  # browser mode still there
    assert default_to_app(["--help"]) == ["--help"]


def test_browser_override_and_external_links(monkeypatch):
    from zerobidii import appwindow

    monkeypatch.setenv("OBIDI_WINDOW", "browser")
    assert appwindow.open_window("http://127.0.0.1:8088/") is None  # caller falls back to a tab

    base = "http://127.0.0.1:8088/"
    assert not appwindow._external(base + "api/status", base)
    assert not appwindow._external("data:image/svg+xml;base64,AAAA", base)
    assert appwindow._external("https://example.com/", base)  # opens in the real browser, not the window


def test_custom_car_picture_is_served_from_the_data_folder(monkeypatch, tmp_path):
    import urllib.request

    from zerobidii import session as sm

    monkeypatch.setattr(sm, "DATA_DIR", tmp_path)
    s, server, poller, url, link = _start_dash(monkeypatch, tmp_path)
    try:
        assert _get(url + "api/status")["car_image"] is False
        with pytest.raises(urllib.error.HTTPError) as err:
            urllib.request.urlopen(url + "api/car-image", timeout=5)
        assert err.value.code == 404

        png = bytes.fromhex("89504e470d0a1a0a0000000d4948445200000001000000010806000000"
                            "1f15c4890000000d49444154789c6360000002000154a24f5d0000000049454e44ae426082")
        (tmp_path / "car.png").write_bytes(png)
        assert _get(url + "api/status")["car_image"] is True
        with urllib.request.urlopen(url + "api/car-image", timeout=5) as r:
            assert r.headers["Content-Type"] == "image/png"
            assert "sandbox" in r.headers["Content-Security-Policy"]
            assert r.read() == png
    finally:
        poller.halt.set()
        server.shutdown()
        server.server_close()


def test_old_data_folder_moves_to_the_new_name(monkeypatch, tmp_path):
    from zerobidii import session as sm

    monkeypatch.delenv("OBIDI_HOME", raising=False)
    monkeypatch.delenv("OBIDI_HOME", raising=False)
    monkeypatch.setattr(sm.Path, "home", classmethod(lambda cls: tmp_path))
    (tmp_path / "0BiDi" / "logs").mkdir(parents=True)
    (tmp_path / "0BiDi" / "logs" / "drive.csv").write_text("x")
    new = sm._data_dir()
    assert new == tmp_path / "0BIDII"
    assert (new / "logs" / "drive.csv").read_text() == "x" and not (tmp_path / "0BiDi").exists()


# ---------------------------------------------------------------- VIN + make logos


def test_vin_decoding():
    from zerobidii.vin import WMI, MAKES, decode

    v = decode("1M8GDM9AXKP042788")  # the classic textbook VIN: valid check digit, 1989
    assert v["check_digit_ok"] and v["year"] == 1989 and v["make"] is None
    si = decode("2hgfe1e54ph000001")
    assert (si["make"], si["year"], si["country"]) == ("Honda", 2023, "Canada") and si["check_digit_ok"]
    assert decode("2HGFE1E50PH000001")["check_digit_ok"] is False
    assert decode("1HGCM82633A12345")["valid"] is False  # 16 characters
    assert decode("IHGCM82633A123456")["valid"] is False  # letter I never appears in a VIN
    assert all(slug in MAKES for slug, _, _ in WMI.values())


def test_make_logo_shows_for_detected_car(monkeypatch, tmp_path):
    import urllib.request

    from zerobidii import session as sm

    monkeypatch.setattr(sm, "DATA_DIR", tmp_path)
    s, server, poller, url, link = _start_dash(monkeypatch, tmp_path)
    try:
        assert _get(url + "api/status")["logos"] == []
        (tmp_path / "logos").mkdir()
        svg = b'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><circle cx="5" cy="5" r="4"/></svg>'
        (tmp_path / "logos" / "honda.svg").write_bytes(svg)
        assert _get(url + "api/status")["logos"] == ["honda"]
        with urllib.request.urlopen(url + "api/brand-logo?make=honda", timeout=5) as r:
            assert r.headers["Content-Type"] == "image/svg+xml" and r.read() == svg
        for bad in ("../../etc/passwd", "toyota", ""):  # unknown names and missing files are refused
            with pytest.raises(urllib.error.HTTPError) as err:
                urllib.request.urlopen(url + "api/brand-logo?make=" + urllib.parse.quote(bad), timeout=5)
            assert err.value.code == 404

        _post(url + "api/connect", {"mock": True})
        st = _wait(lambda: (lambda x: x if x["link"]["state"] == "live" else None)(_get(url + "api/status")))
        assert st["link"]["vehicle"]["slug"] == "honda"  # the demo car reports a 2023 Honda VIN
    finally:
        poller.halt.set()
        server.shutdown()
        server.server_close()


def test_window_fallback_says_why(monkeypatch):
    from zerobidii import appwindow

    monkeypatch.setenv("OBIDI_WINDOW", "browser")
    assert appwindow.open_window("http://127.0.0.1:1/") is None
    assert "browser" in appwindow.last_errors[0]
    assert appwindow.install_hint()
    assert any(row[0] == "Python" for row in appwindow.diagnose())


def test_no_old_names_left():
    import pathlib
    import re

    root = pathlib.Path(__file__).resolve().parents[1]
    old = re.compile(r"civic_obd|CIVIC_OBD|ZeroBiDi|zerobidi\.|\b0bidi\b|0BiDi|CivicOBD")
    hits = []
    for f in root.rglob("*"):
        if f.is_file() and f.suffix in {".py", ".html", ".toml", ".desktop", ".yml", ".sh", ".json"} \
                and "tests" not in f.parts:
            for n, line in enumerate(f.read_text(errors="ignore").splitlines(), 1):
                if old.search(line) and "# old" not in line and "before the rename" not in line:
                    hits.append(f"{f.relative_to(root)}:{n}: {line.strip()}")
    assert not hits, "\n".join(hits)


# ---------------------------------------------------------------- service: clears, resets, writes


def _svc(monkeypatch, tmp_path, engine_off=True):
    from zerobidii import service
    from zerobidii import session as sm

    monkeypatch.setattr(sm, "DATA_DIR", tmp_path)
    s, t = make()
    t.car.engine_off = engine_off
    return s, t, service


def test_writes_need_a_permit_and_flashing_never_goes_out(monkeypatch, tmp_path):
    from zerobidii.elm327 import WritePermit

    s, t, _ = _svc(monkeypatch, tmp_path)
    before = list(t.sent)
    with pytest.raises(SafetyBlock):
        s.elm.write(0x04, permit=None)
    for sid in (0x34, 0x36, 0x3D, 0x28, 0x85):  # flashing, memory writes, silencing the bus, hiding faults
        with pytest.raises(SafetyBlock):
            s.elm.write(sid, b"\x00", permit=WritePermit(sid, "test"))
    with pytest.raises(SafetyBlock):
        s.elm.write(0x99, permit=WritePermit(0x99, "unknown service"))
    assert t.sent == before

    permit = WritePermit(0x11, "test")
    with pytest.raises(SafetyBlock):  # a permit is for one service only...
        s.elm.write(0x2E, b"\x12\x34\x00", permit=permit)
    permit = WritePermit(0x11, "test")
    assert s.elm.write(0x11, b"\x03", permit=permit)[0].positive
    with pytest.raises(SafetyBlock):  # ...and one use only
        s.elm.write(0x11, b"\x03", permit=permit)


def test_clear_codes_refuses_with_engine_running_or_without_confirm(monkeypatch, tmp_path):
    s, t, service = _svc(monkeypatch, tmp_path, engine_off=False)
    t.with_codes = True
    with pytest.raises(service.ServiceRefused) as err:
        service.clear_codes(s, "CLEAR")
    assert "Engine off" in str(err.value)
    t.car.engine_off = True
    with pytest.raises(service.ServiceRefused):
        service.clear_codes(s, "yes")
    assert not any(c.startswith("04") for c in t.sent)
    assert [h["why"] for h in service.history()] == ["not confirmed", "safety check failed"]


def test_clear_codes_backs_up_then_clears(monkeypatch, tmp_path):
    import json as _json

    s, t, service = _svc(monkeypatch, tmp_path)
    t.with_codes = True
    res = service.clear_codes(s, "clear")
    assert res["ok"] and res["codes_after"]["stored"] == []
    backup = _json.loads(open(res["backup"]).read())
    assert backup["codes"]["stored"][0]["code"] == "P0301"  # what was there before is kept
    assert sum(c == "04" for c in t.sent) == 1  # sent exactly once
    assert service.history()[0]["result"] == "sent"


def test_low_battery_blocks_writes(monkeypatch, tmp_path):
    s, t, service = _svc(monkeypatch, tmp_path)
    monkeypatch.setattr(s.elm, "voltage", lambda: 11.4)
    with pytest.raises(service.ServiceRefused) as err:
        service.reset_module(s, "ecm", "soft", "RESET")
    assert "Battery" in str(err.value)


def test_reset_and_expert_console(monkeypatch, tmp_path):
    s, t, service = _svc(monkeypatch, tmp_path)
    assert service.reset_module(s, "ecm", "hard", "RESET")["replies"][0]["hex"] == "51 01"
    assert service.raw_request(s, "", "22 26 62", None)["ok"]  # reads need no confirmation
    locked = service.raw_request(s, "18DA10F1", "2E F1 90 01", "WRITE")
    assert not locked["ok"] and "security access" in locked["replies"][0]["error"]
    for bad in ("34 00 44", "3D 14 00 00 10 00 01 FF", "99 00"):
        with pytest.raises(service.ServiceRefused):
            service.raw_request(s, "ecm", bad, "WRITE")
    with pytest.raises(SafetyBlock):
        service.raw_request(s, "7E0;ATMA", "3E 00", "WRITE")  # header injection
    assert service.explain("2e f1 90 01")["kind"] == "write"


def test_claude_connector_cannot_write():
    import ast
    import pathlib

    src = pathlib.Path(__file__).resolve().parents[1] / "zerobidii" / "mcp_server.py"
    text = src.read_text()
    assert "service" not in {n.module for n in ast.walk(ast.parse(text)) if isinstance(n, ast.ImportFrom) and n.module}
    assert ".write(" not in text and "clear_codes" not in text


def test_service_api_and_theme(monkeypatch, tmp_path):
    import urllib.error

    from zerobidii import session as sm

    monkeypatch.setattr(sm, "DATA_DIR", tmp_path)
    s, server, poller, url, link = _start_dash(monkeypatch, tmp_path)
    try:
        assert _post(url + "api/settings", {"theme": "light"})["theme"] == "light"
        assert _get(url + "api/status")["theme"] == "light"
        _post(url + "api/connect", {"mock": True})
        _wait(lambda: _get(url + "api/status")["link"]["state"] == "live")
        with pytest.raises(urllib.error.HTTPError) as err:  # demo engine is running
            _post(url + "api/service/clear", {"confirm": "CLEAR"})
        assert err.value.code == 409
        _post(url + "api/service/demo-engine", {"off": True})
        assert _get(url + "api/service/check")["ok"]
        assert _post(url + "api/service/clear", {"confirm": "CLEAR"})["ok"]
        assert _post(url + "api/service/explain", {"data": "34"})["kind"] == "blocked"
    finally:
        poller.halt.set()
        server.shutdown()
        server.server_close()
