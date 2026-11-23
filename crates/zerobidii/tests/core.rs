//! Safety lock, protocol, logging, discovery, service tools and the local dashboard.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use zerobidii::config::{obj, Paths};
use zerobidii::elm327::WritePermit;
use zerobidii::mock::{MockCar, MockTransport};
use zerobidii::service;
use zerobidii::session::{summarize_log, Session};
use zerobidii::webdash::{self, ServeOptions, Served};
use zerobidii::Error;

struct Car {
    s: Arc<Session>,
    car: Arc<Mutex<MockCar>>,
    sent: Arc<Mutex<Vec<String>>>,
    _dir: tempfile::TempDir,
}

fn make_with(id_bits: u8, multi_pid: bool) -> Car {
    let dir = tempfile::tempdir().unwrap();
    let s = Arc::new(Session::new(Paths::new(dir.path())));
    let t = MockTransport::new(id_bits, multi_pid);
    let (car, sent) = (t.car.clone(), t.sent.clone());
    s.attach(Box::new(t)).unwrap();
    Car { s, car, sent, _dir: dir }
}

fn make() -> Car {
    make_with(29, true)
}

fn sent(c: &Car) -> Vec<String> {
    c.sent.lock().unwrap().clone()
}

// ---------------------------------------------------------------- safety lock

#[test]
fn write_services_are_refused_and_never_sent() {
    for service in [0x04u8, 0x10, 0x11, 0x14, 0x27, 0x2E, 0x2F, 0x31, 0x34, 0x3D] {
        let c = make();
        let before = sent(&c);
        let r = c.s.query(service, &[0x01, 0x02], "ecm", None);
        assert!(matches!(r, Err(Error::Safety(_))), "0x{service:02X}");
        assert_eq!(sent(&c), before, "nothing reached the adapter");
    }
}

#[test]
fn risky_or_odd_at_commands_are_refused() {
    let c = make();
    for cmd in ["ATMA", "ATWS", "ATPP0CSV01", "ATBRD23", "AT SH 7E0;04"] {
        let r = c.s.with_conn(|conn| conn.elm.at(cmd));
        assert!(matches!(r, Err(Error::Safety(_))), "{cmd}");
    }
}

#[test]
fn trouble_code_reading_never_sends_clear() {
    let c = make();
    c.s.trouble_codes().unwrap();
    assert!(!sent(&c).iter().any(|x| x.starts_with("04")));
}

// ---------------------------------------------------------------- protocol

#[test]
fn connect_and_read_on_both_can_id_sizes() {
    for bits in [29u8, 11] {
        let c = make_with(bits, true);
        assert_eq!(c.s.id_bits(), Some(bits));
        assert_eq!(c.s.vin().as_deref(), Some("2HGFE1E54PH000001")); // multi-frame reassembly works
        let v = c.s.vehicle().unwrap();
        assert_eq!(v["label"], "2023 Honda");
        assert_eq!(v["check_digit_ok"], true);
        let vals = c.s.read(None).unwrap();
        assert!((vals["rpm"].unwrap() - 750.0).abs() <= 5.0);
        assert_eq!(vals["baro_kpa"], Some(101.0));
        assert!(vals["ect_f"].is_some() && vals["iat1_f"].is_some());
    }
}

#[test]
fn falls_back_when_car_rejects_multi_pid_requests() {
    let c = make_with(29, false);
    let keys = ["rpm", "map_kpa", "baro_kpa", "speed_mph", "timing_deg"];
    let v = c.s.read_keys(&keys).unwrap();
    assert!(!c.s.batching_ok());
    for k in keys {
        assert!(v[k].is_some(), "{k}");
    }
}

#[test]
fn boost_and_post_intercooler_temp_during_pull() {
    let c = make();
    c.car.lock().unwrap().jump_to(40); // into the boost pull of the loop
    let v = c.s.read_keys(&["boost_psi", "iat1_f", "iat2_f", "knock_control"]).unwrap();
    assert!(v["boost_psi"].unwrap() > 5.0);
    assert!(v["iat2_f"].unwrap() > v["iat1_f"].unwrap());
    let k = v["knock_control"].unwrap();
    assert!((0.0..=2.0).contains(&k));
}

#[test]
fn unsupported_standard_pid_is_hidden() {
    let c = make();
    let keys = c.s.available_keys();
    assert!(!keys.contains(&"coolant_f".to_string())); // 0105 not supported on this "car"
    assert!(keys.contains(&"ect_f".to_string())); // forum PID still tried
}

#[test]
fn trouble_codes_reported() {
    let c = make();
    c.car.lock().unwrap().with_codes = true;
    assert_eq!(c.s.trouble_codes().unwrap()["stored"], json!([{"code": "P0301", "module": "ECM"}]));
}

// ---------------------------------------------------------------- logging / discovery

#[test]
fn logging_writes_csv_and_summary() {
    let c = make();
    c.s.start_logging(0.1, None, "unit test").unwrap();
    std::thread::sleep(Duration::from_millis(800));
    let st = c.s.stop_logging().unwrap();
    assert!(st["rows"].as_u64().unwrap() >= 3 && st["logging"] == false);
    let file = st["file"].as_str().unwrap();
    assert!(file.ends_with("_unit_test.csv"));
    let text = std::fs::read_to_string(file).unwrap();
    let rows: Vec<&str> = text.lines().collect();
    assert!(rows[0].starts_with("timestamp,elapsed_s,rpm (rpm)"));
    let summ = summarize_log(Some(std::path::Path::new(file)), &c.s.paths.logs()).unwrap();
    assert_eq!(summ["rows"].as_u64().unwrap() as usize, rows.len() - 1);
    assert!(summ["stats"].get("rpm (rpm)").is_some());
    // the latest log is found on its own too
    assert_eq!(summarize_log(None, &c.s.paths.logs()).unwrap()["file"], file);
}

#[test]
fn summary_flags_lean_trims() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("x.csv");
    std::fs::write(&p, "timestamp,elapsed_s,ltft_pct (%),module_v (V)\nt,0,12.5,13.9\nt,1,13.0,11.6\n").unwrap();
    let s = summarize_log(Some(&p), dir.path()).unwrap();
    let flags = s["flags"].as_array().unwrap().iter().map(|f| f.as_str().unwrap().to_string()).collect::<Vec<_>>().join(" ");
    assert!(flags.contains("Long-term fuel trim") && flags.contains("voltage"), "{flags}");
}

#[test]
fn discovery_finds_knock_did() {
    let c = make();
    let res = c.s.discover(0x2660, 0x2664).unwrap();
    let dids: Vec<&str> = res["mode22_scan"]["answered"].as_array().unwrap().iter().map(|h| h["did"].as_str().unwrap()).collect();
    assert_eq!(dids, ["2662"]);
    assert!(std::path::Path::new(res["saved_to"].as_str().unwrap()).exists());
    // discovery only ever sends read services
    for cmd in sent(&c).iter().filter(|c| !c.starts_with("AT")) {
        assert!(["01", "03", "07", "09", "0A", "22"].contains(&&cmd[..2]), "{cmd}");
    }
}

// ---------------------------------------------------------------- service: clears, resets, writes

fn svc(engine_off: bool) -> Car {
    let c = make();
    c.car.lock().unwrap().engine_off = engine_off;
    c
}

#[test]
fn writes_need_a_permit_and_flashing_never_goes_out() {
    let c = svc(true);
    let before = sent(&c);
    assert!(matches!(c.s.write(0x04, &[], "ecm", None, None), Err(Error::Safety(_))));
    for sid in [0x34u8, 0x36, 0x3D, 0x28, 0x85] {
        // flashing, memory writes, silencing the bus, hiding faults
        assert!(matches!(c.s.write(sid, &[0], "ecm", Some(WritePermit::new(sid, "test")), None), Err(Error::Safety(_))));
    }
    assert!(matches!(c.s.write(0x99, &[], "ecm", Some(WritePermit::new(0x99, "unknown")), None), Err(Error::Safety(_))));
    assert_eq!(sent(&c), before);

    // a permit is for one service only...
    assert!(matches!(c.s.write(0x2E, &[0x12, 0x34, 0x00], "ecm", Some(WritePermit::new(0x11, "test")), None), Err(Error::Safety(_))));
    // ...it expires...
    let stale = WritePermit::with_ttl(0x11, "test", Duration::from_millis(0));
    std::thread::sleep(Duration::from_millis(5));
    assert!(matches!(c.s.write(0x11, &[0x03], "ecm", Some(stale), None), Err(Error::Safety(_))));
    // ...and `write` takes it by value, so it can only ever be used once.
    let r = c.s.write(0x11, &[0x03], "ecm", Some(WritePermit::new(0x11, "test")), None).unwrap();
    assert!(r[0].positive());
}

#[test]
fn clear_codes_refuses_with_engine_running_or_without_confirm() {
    let c = svc(false);
    c.car.lock().unwrap().with_codes = true;
    let err = service::clear_codes(&c.s, Some("CLEAR")).unwrap_err();
    assert!(matches!(&err, Error::ServiceRefused { .. }) && err.to_string().contains("Engine off"), "{err}");
    c.car.lock().unwrap().engine_off = true;
    assert!(matches!(service::clear_codes(&c.s, Some("yes")), Err(Error::ServiceRefused { .. })));
    assert!(!sent(&c).iter().any(|x| x.starts_with("04")));
    let why: Vec<String> = service::history(&c.s, 30).iter().map(|h| h["why"].as_str().unwrap().to_string()).collect();
    assert_eq!(why, ["not confirmed", "safety check failed"]);
}

#[test]
fn clear_codes_backs_up_then_clears() {
    let c = svc(true);
    c.car.lock().unwrap().with_codes = true;
    let res = service::clear_codes(&c.s, Some("clear")).unwrap();
    assert_eq!(res["ok"], true);
    assert_eq!(res["codes_after"]["stored"], json!([]));
    let backup: Value = serde_json::from_str(&std::fs::read_to_string(res["backup"].as_str().unwrap()).unwrap()).unwrap();
    assert_eq!(backup["codes"]["stored"][0]["code"], "P0301"); // what was there before is kept
    assert_eq!(sent(&c).iter().filter(|x| *x == "04").count(), 1); // sent exactly once
    assert_eq!(service::history(&c.s, 30)[0]["result"], "sent");
}

#[test]
fn low_battery_blocks_writes() {
    let c = svc(true);
    c.car.lock().unwrap().volts_override = Some(11.4);
    let err = service::reset_module(&c.s, "ecm", "soft", Some("RESET")).unwrap_err();
    assert!(err.to_string().contains("Battery"), "{err}");
}

#[test]
fn reset_and_expert_console() {
    let c = svc(true);
    assert_eq!(service::reset_module(&c.s, "ecm", "hard", Some("RESET")).unwrap()["replies"][0]["hex"], "51 01");
    assert_eq!(service::raw_request(&c.s, "", "22 26 62", None).unwrap()["ok"], true); // reads need no confirmation
    let locked = service::raw_request(&c.s, "18DA10F1", "2E F1 90 01", Some("WRITE")).unwrap();
    assert_eq!(locked["ok"], false);
    assert!(locked["replies"][0]["error"].as_str().unwrap().contains("security access"));
    for bad in ["34 00 44", "3D 14 00 00 10 00 01 FF", "99 00"] {
        assert!(matches!(service::raw_request(&c.s, "ecm", bad, Some("WRITE")), Err(Error::ServiceRefused { .. })), "{bad}");
    }
    // header injection
    assert!(service::raw_request(&c.s, "7E0;ATMA", "3E 00", Some("WRITE")).unwrap_err().is_safety());
    assert_eq!(service::explain("2e f1 90 01").unwrap()["kind"], "write");
}

#[test]
fn claude_connector_cannot_write() {
    let src = include_str!("../src/mcp.rs");
    assert!(!src.contains("service::") && !src.contains("use crate::service"));
    assert!(!src.contains(".write(") && !src.contains("clear_codes") && !src.contains("WritePermit"));
}

#[test]
fn no_old_names_left() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let old = regex::Regex::new(r"civic_obd|CIVIC_OBD|ZeroBiDi|zerobidi\.|\b0bidi\b|0BiDi|CivicOBD").unwrap();
    let mut hits = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let p = e.path();
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            if p.is_dir() {
                if !["target", ".git", "tests", "node_modules", "vendor"].contains(&name.as_str()) {
                    stack.push(p);
                }
                continue;
            }
            let ext = p.extension().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
            if !["rs", "html", "toml", "desktop", "yml", "sh", "json"].contains(&ext.as_str()) {
                continue;
            }
            for (n, line) in std::fs::read_to_string(&p).unwrap_or_default().lines().enumerate() {
                if old.is_match(line) && !line.contains("// old") && !line.contains("before the rename") && !line.contains("old names") {
                    hits.push(format!("{}:{}: {}", p.display(), n + 1, line.trim()));
                }
            }
        }
    }
    assert!(hits.is_empty(), "{}", hits.join("\n"));
}

// ---------------------------------------------------------------- graphical dash

fn start_dash(port: u16, dir: &std::path::Path, opts: ServeOptions) -> (Arc<Session>, Served) {
    let s = Arc::new(Session::new(Paths::new(dir)));
    let served = webdash::serve(s.clone(), ServeOptions { http_port: port, open_browser: false, ..opts }).unwrap();
    (s, served)
}

fn get(url: &str) -> Value {
    ureq::get(url).timeout(Duration::from_secs(5)).call().unwrap().into_json().unwrap()
}

fn get_code(url: &str) -> u16 {
    match ureq::get(url).timeout(Duration::from_secs(5)).call() {
        Ok(r) => r.status(),
        Err(ureq::Error::Status(c, _)) => c,
        Err(e) => panic!("{e}"),
    }
}

fn post(url: &str, body: Value) -> Result<Value, u16> {
    match ureq::post(url).timeout(Duration::from_secs(5)).send_json(body) {
        Ok(r) => Ok(r.into_json().unwrap()),
        Err(ureq::Error::Status(c, _)) => Err(c),
        Err(e) => panic!("{e}"),
    }
}

fn wait_for<T>(mut f: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if let Some(v) = f() {
            return v;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    panic!("timed out");
}

#[test]
fn dash_opens_offline_then_connects_from_the_page() {
    use std::io::{BufRead, BufReader, Read, Write};
    let dir = tempfile::tempdir().unwrap();
    let (_s, mut served) = start_dash(18100, dir.path(), ServeOptions::default());
    let url = served.url.clone();
    let page = ureq::get(&url).call().unwrap().into_string().unwrap();
    assert!(page.contains("<title>0BIDII</title>") && page.contains("Pairing mode"));

    let st = get(&format!("{url}api/status"));
    assert_eq!(st["app"], "0bidii");
    assert_eq!(st["link"]["state"], "offline");

    // DNS rebinding: a request for another host name is refused
    let r = ureq::get(&url).set("Host", "evil.example").call();
    assert!(matches!(r, Err(ureq::Error::Status(403, _))));
    // garbage address is refused
    assert_eq!(post(&format!("{url}api/connect"), json!({"port": "bt:not-a-mac"})), Err(400));
    // must be JSON (no cross-site form posts)
    let r = ureq::post(&format!("{url}api/connect")).set("Content-Type", "text/plain").send_string("{\"mock\":true}");
    assert!(matches!(r, Err(ureq::Error::Status(415, _))));

    post(&format!("{url}api/connect"), json!({"mock": true})).unwrap();
    wait_for(|| (get(&format!("{url}api/status"))["link"]["state"] == "live").then_some(()));

    // the live stream
    let mut sock = std::net::TcpStream::connect(served.server.addr).unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(sock, "GET /events HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").unwrap();
    let mut reader = BufReader::new(sock.try_clone().unwrap());
    let snap = wait_for(|| {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let data = line.strip_prefix("data: ")?;
        let v: Value = serde_json::from_str(data).ok()?;
        v["values"]["rpm"].is_number().then_some(v)
    });
    assert_eq!(snap["link"]["mock"], true);
    drop(reader);
    let _ = sock.shutdown(std::net::Shutdown::Both);
    let _ = sock.read(&mut [0u8; 1]);

    post(&format!("{url}api/disconnect"), json!({})).unwrap();
    assert_eq!(get(&format!("{url}api/status"))["link"]["state"], "offline");
    served.shutdown();
}

#[test]
fn pairing_mode_through_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let fake = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fakes/bluetoothctl");
    std::env::set_var("OBIDI_BLUETOOTHCTL", &fake);
    std::env::set_var("FAKE_BT_STATE", dir.path().join("paired"));
    let (_s, mut served) = start_dash(18120, dir.path(), ServeOptions::default());
    let url = served.url.clone();
    assert_eq!(get(&format!("{url}api/status"))["can_pair"], true);
    post(&format!("{url}api/pair/scan"), json!({"seconds": 4})).unwrap();
    let st = wait_for(|| {
        let x = get(&format!("{url}api/pair/status"));
        (x["job"].is_null() && !x["devices"].as_array().unwrap().is_empty()).then_some(x)
    });
    let vee = st["devices"][0].clone();
    assert_eq!(vee["name"], "VEEPEAK");
    assert_eq!(vee["likely_obd"], true);
    let mac = vee["mac"].as_str().unwrap().to_string();

    post(&format!("{url}api/pair/pair"), json!({"mac": mac, "pin": "0000"})).unwrap();
    let st = wait_for(|| {
        let x = get(&format!("{url}api/pair/status"));
        (x["job"].is_null() && !x["result"].is_null()).then_some(x)
    });
    assert_eq!(st["result"]["paired"], false);
    assert!(st["result"]["message"].as_str().unwrap().contains("PIN"));

    post(&format!("{url}api/pair/pair"), json!({"mac": mac, "pin": "1234"})).unwrap();
    let st = wait_for(|| {
        let x = get(&format!("{url}api/pair/status"));
        (x["job"].is_null() && x["result"]["paired"] == true).then_some(x)
    });
    assert_eq!(st["result"]["trusted"], true);

    let adapters = get(&format!("{url}api/adapters"));
    assert!(adapters["adapters"].as_array().unwrap().iter().any(|a| a["port"] == format!("bt:{mac}") && a["kind"] == "bluetooth"));
    // PIN must be digits (nothing odd reaches bluetoothctl)
    assert!(post(&format!("{url}api/pair/pair"), json!({"mac": mac, "pin": "12;quit"})).is_err());
    served.shutdown();
}

#[test]
fn remembered_adapter_reconnects_on_start() {
    let dir = tempfile::tempdir().unwrap();
    Paths::new(dir.path()).save_config(obj([("last_port", json!("/dev/does-not-exist")), ("auto_connect", json!(true))]));
    let (_s, mut served) = start_dash(18140, dir.path(), ServeOptions::default());
    let url = served.url.clone();
    let st = wait_for(|| {
        let x = get(&format!("{url}api/status"));
        (x["link"]["state"] == "error").then_some(x)
    });
    assert_eq!(st["link"]["target"], "/dev/does-not-exist"); // it tried, failed cleanly, page stays up
    served.shutdown();
}

#[test]
fn custom_car_picture_is_served_from_the_data_folder() {
    let dir = tempfile::tempdir().unwrap();
    let (_s, mut served) = start_dash(18160, dir.path(), ServeOptions { auto_connect: false, ..Default::default() });
    let url = served.url.clone();
    assert_eq!(get(&format!("{url}api/status"))["car_image"], false);
    assert_eq!(get_code(&format!("{url}api/car-image")), 404);
    let png = zerobidii::util::from_hex(
        "89504e470d0a1a0a0000000d4948445200000001000000010806000000\
        1f15c4890000000d49444154789c6360000002000154a24f5d0000000049454e44ae426082",
    )
    .unwrap();
    std::fs::write(dir.path().join("car.png"), &png).unwrap();
    assert_eq!(get(&format!("{url}api/status"))["car_image"], true);
    let r = ureq::get(&format!("{url}api/car-image")).call().unwrap();
    assert_eq!(r.header("Content-Type"), Some("image/png"));
    assert!(r.header("Content-Security-Policy").unwrap().contains("sandbox"));
    let mut body = Vec::new();
    std::io::Read::read_to_end(&mut r.into_reader(), &mut body).unwrap();
    assert_eq!(body, png);
    served.shutdown();
}

#[test]
fn make_logo_shows_for_detected_car() {
    let dir = tempfile::tempdir().unwrap();
    let (_s, mut served) = start_dash(18180, dir.path(), ServeOptions { auto_connect: false, ..Default::default() });
    let url = served.url.clone();
    assert_eq!(get(&format!("{url}api/status"))["logos"], json!([]));
    std::fs::create_dir_all(dir.path().join("logos")).unwrap();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><circle cx="5" cy="5" r="4"/></svg>"#;
    std::fs::write(dir.path().join("logos/honda.svg"), svg).unwrap();
    assert_eq!(get(&format!("{url}api/status"))["logos"], json!(["honda"]));
    let r = ureq::get(&format!("{url}api/brand-logo?make=honda")).call().unwrap();
    assert_eq!(r.header("Content-Type"), Some("image/svg+xml"));
    assert_eq!(r.into_string().unwrap().as_bytes(), svg);
    for bad in ["..%2F..%2Fetc%2Fpasswd", "toyota", ""] {
        // unknown names and missing files are refused
        assert_eq!(get_code(&format!("{url}api/brand-logo?make={bad}")), 404, "{bad}");
    }
    post(&format!("{url}api/connect"), json!({"mock": true})).unwrap();
    let st = wait_for(|| {
        let x = get(&format!("{url}api/status"));
        (x["link"]["state"] == "live").then_some(x)
    });
    assert_eq!(st["link"]["vehicle"]["slug"], "honda"); // the demo car reports a 2023 Honda VIN
    served.shutdown();
}

#[test]
fn service_api_and_theme() {
    let dir = tempfile::tempdir().unwrap();
    let (_s, mut served) = start_dash(18200, dir.path(), ServeOptions { auto_connect: false, ..Default::default() });
    let url = served.url.clone();
    assert_eq!(post(&format!("{url}api/settings"), json!({"theme": "light"})).unwrap()["theme"], "light");
    assert_eq!(get(&format!("{url}api/status"))["theme"], "light");
    assert_eq!(post(&format!("{url}api/settings"), json!({"theme": "neon"})), Err(400));
    post(&format!("{url}api/connect"), json!({"mock": true})).unwrap();
    wait_for(|| (get(&format!("{url}api/status"))["link"]["state"] == "live").then_some(()));
    // demo engine is running
    assert_eq!(post(&format!("{url}api/service/clear"), json!({"confirm": "CLEAR"})), Err(409));
    post(&format!("{url}api/service/demo-engine"), json!({"off": true})).unwrap();
    assert_eq!(get(&format!("{url}api/service/check"))["ok"], true);
    assert_eq!(post(&format!("{url}api/service/clear"), json!({"confirm": "CLEAR"})).unwrap()["ok"], true);
    assert_eq!(post(&format!("{url}api/service/explain"), json!({"data": "34"})).unwrap()["kind"], "blocked");
    let svc = get(&format!("{url}api/service"));
    assert_eq!(svc["history"][0]["action"], "clear");
    assert_eq!(svc["demo_engine_off"], true);
    // logging from the page
    let st = post(&format!("{url}api/log"), json!({"action": "start"})).unwrap();
    assert_eq!(st["logging"], true);
    assert_eq!(post(&format!("{url}api/log"), json!({"action": "stop"})).unwrap()["logging"], false);
    served.shutdown();
}

#[test]
fn quit_button_stops_the_dash() {
    let dir = tempfile::tempdir().unwrap();
    let (_s, served) = start_dash(18220, dir.path(), ServeOptions { auto_connect: false, ..Default::default() });
    let url = served.url.clone();
    assert_eq!(post(&format!("{url}api/quit"), json!({})).unwrap()["quitting"], true);
    let t0 = Instant::now();
    served.wait();
    assert!(t0.elapsed() < Duration::from_secs(5));
}
