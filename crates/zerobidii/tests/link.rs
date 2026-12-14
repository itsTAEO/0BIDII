//! 0BIDII Link: status, oil life, the oil-life hunter, the phone server and relay.

use std::cell::RefCell;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use zerobidii::config::Paths;
use zerobidii::elm327::read_only;
use zerobidii::error::Result;
use zerobidii::link::did_hunt;
use zerobidii::link::monitor::{apply_calibration, compose, LinkMonitor};
use zerobidii::link::oil_life::{self, OilLife};
use zerobidii::link::reader::{read_request_bytes, DidReply, Reader, SessionReader};
use zerobidii::link::server::{self, Pusher, Relay};
use zerobidii::link::status::{read_status, Tracker};
use zerobidii::link::store::{LinkStore, Recipe};
use zerobidii::mock::MockTransport;
use zerobidii::session::Session;
use zerobidii::util::unix_now;
use zerobidii::webdash::{self, ServeOptions};

const DAY: f64 = 86400.0;

/// Reader-level fake. Odometer PID optional; oil life hidden in a cluster DID.
struct FakeCivic {
    odometer_pid: bool,
    fuel: f64,
    dsc_km: u32,
    volts: f64,
    oil: u8,
    odo_km: f64,
    mil: bool,
    codes: u8,
    rpm: u32,
    sent: RefCell<Vec<[u8; 3]>>,
}

impl Default for FakeCivic {
    fn default() -> Self {
        FakeCivic {
            odometer_pid: false,
            fuel: 60.0,
            dsc_km: 1000,
            volts: 12.6,
            oil: 80,
            odo_km: 20000.0,
            mil: false,
            codes: 0,
            rpm: 0,
            sent: RefCell::new(vec![]),
        }
    }
}

impl Reader for FakeCivic {
    fn obd(&self, mode: u8, pid: u8) -> Result<Option<Vec<u8>>> {
        assert_eq!(mode, 0x01);
        Ok(match pid {
            0x01 => Some(vec![(if self.mil { 0x80 } else { 0 }) | self.codes, 0, 0, 0]),
            0x0C => Some(((self.rpm * 4) as u16).to_be_bytes().to_vec()),
            0x2F => Some(vec![(self.fuel * 255.0 / 100.0).round() as u8]),
            0x31 => Some((self.dsc_km as u16).to_be_bytes().to_vec()),
            0xA6 if self.odometer_pid => Some(((self.odo_km * 10.0) as u32).to_be_bytes().to_vec()),
            _ => None,
        })
    }

    fn battery_volts(&self) -> Result<Option<f64>> {
        Ok(Some(self.volts))
    }

    fn read_did(&self, header: &str, did: u16) -> Result<DidReply> {
        self.sent.borrow_mut().push(read_request_bytes(did));
        if header == "18DA60F1" {
            return Ok(match did {
                0x2210 => DidReply::data(vec![0x01, 0x7F, self.oil, 0x00]),
                0x2211 => DidReply::data(vec![0x03, (unix_now() as u64 % 7) as u8]),
                _ => DidReply::nrc(0x31),
            });
        }
        Ok(DidReply::timed_out())
    }
}

struct Demo {
    s: Arc<Session>,
    sent: Arc<Mutex<Vec<String>>>,
    dir: tempfile::TempDir,
}

fn mock_session() -> Demo {
    let dir = tempfile::tempdir().unwrap();
    let s = Arc::new(Session::new(Paths::new(dir.path())));
    let t = MockTransport::default();
    let sent = t.sent.clone();
    s.attach(Box::new(t)).unwrap();
    Demo { s, sent, dir }
}

/// Everything that reached the adapter was an allowed AT command or a read-only service.
fn assert_only_reads(sent: &Arc<Mutex<Vec<String>>>) {
    for cmd in sent.lock().unwrap().iter() {
        if cmd.starts_with("AT") {
            continue;
        }
        let sid = u8::from_str_radix(&cmd[..2], 16).unwrap();
        assert!(read_only(sid).is_some(), "non-read request sent: {cmd}");
    }
}

fn approx(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

// ------------------------------------------------------------------ status

#[test]
fn status_reads_fuel_lights_battery_and_range() {
    let car = FakeCivic { fuel: 50.0, mil: true, codes: 2, ..Default::default() };
    let st = read_status(&car, &mut Tracker::default()).unwrap();
    assert!(approx(st["fuel_pct"].as_f64().unwrap(), 50.0, 0.3));
    assert!(approx(st["fuel_gal"].as_f64().unwrap(), 6.2, 0.05));
    assert!(approx(st["range_mi"].as_f64().unwrap(), 6.2 * 31.0, 3.0));
    assert_eq!(st["mil_on"], true);
    assert_eq!(st["dtc_count"], 2);
    assert_eq!(st["battery_v"], 12.6);
    assert_eq!(st["battery_verdict"], "Healthy");
    assert!(st["odometer_mi"].is_null()); // no odometer PID and nothing set yet
}

#[test]
fn odometer_from_the_car_when_it_answers() {
    let st = read_status(&FakeCivic { odometer_pid: true, ..Default::default() }, &mut Tracker::default()).unwrap();
    assert_eq!(st["odometer_source"], "car");
    assert!(approx(st["odometer_mi"].as_f64().unwrap(), 20000.0 / 1.609344, 0.1));
}

#[test]
fn tracked_odometer_survives_clearing_codes() {
    let mut car = FakeCivic { dsc_km: 1000, ..Default::default() };
    let mut tr = Tracker::default();
    tr.set_odometer(15000.0).unwrap();
    read_status(&car, &mut tr).unwrap();
    // PID 31 counts whole km, so the tracked odometer is good to about half a mile
    car.dsc_km = 1161; // +100 mi
    assert!(approx(read_status(&car, &mut tr).unwrap()["odometer_mi"].as_f64().unwrap(), 15100.0, 0.6));
    car.dsc_km = 0; // codes cleared
    assert!(approx(read_status(&car, &mut tr).unwrap()["odometer_mi"].as_f64().unwrap(), 15100.0, 0.6));
    car.dsc_km = 80; // +50 mi
    let st = read_status(&car, &mut tr).unwrap();
    assert_eq!(st["odometer_source"], "tracked");
    assert!(approx(st["odometer_mi"].as_f64().unwrap(), 15150.0, 0.6));
}

#[test]
fn mpg_learns_and_skips_fill_ups() {
    let mut car = FakeCivic { odometer_pid: true, fuel: 90.0, ..Default::default() };
    let mut tr = Tracker::default();
    read_status(&car, &mut tr).unwrap();
    car.odo_km += 100.0 * 1.609344; // 100 mi on 25 % of 12.4 gal = 32.3 mpg
    car.fuel = 65.0;
    read_status(&car, &mut tr).unwrap();
    assert_eq!(tr.mpg_learned, 1);
    assert!(31.0 < tr.mpg && tr.mpg < 33.0);
    car.fuel = 100.0; // filled up: not a leg
    read_status(&car, &mut tr).unwrap();
    assert_eq!(tr.mpg_learned, 1);
}

#[test]
fn battery_verdicts() {
    let car = FakeCivic { volts: 14.1, rpm: 800, ..Default::default() };
    assert_eq!(read_status(&car, &mut Tracker::default()).unwrap()["battery_verdict"], "Charging normally");
    let low = read_status(&FakeCivic { volts: 12.0, ..Default::default() }, &mut Tracker::default()).unwrap();
    assert!(low["battery_verdict"].as_str().unwrap().starts_with("Very low"));
}

// ------------------------------------------------------------------ oil life

#[test]
fn oil_life_needs_an_oil_change_first() {
    let mut o = OilLife::default();
    assert!(o.estimate(None)["pct"].is_null());
    assert!(o.calibrate(80.0, None).is_err());
}

#[test]
fn oil_life_counts_odometer_miles_and_follows_honda_thresholds() {
    let now = unix_now();
    let mut o = OilLife::default();
    o.record_oil_change(Some(10000.0), Some(now));
    o.update_odometer(Some(10000.0));
    o.update_odometer(Some(13000.0)); // 3000 unseen miles at the average weight
    let est = o.estimate(Some(now));
    assert!(approx(est["pct"].as_f64().unwrap(), 100.0 - 3000.0 * 1.15 * 100.0 / 7500.0, 1.0));
    assert_eq!(est["level"], "ok");
    assert_eq!(est["miles_since_change"], 3000);
    assert_eq!(oil_life::status_for(Some(14.0)).0, "due_soon");
    assert_eq!(oil_life::status_for(Some(5.0)).0, "due_now");
    assert_eq!(oil_life::status_for(Some(0.0)).0, "past_due");
}

#[test]
fn oil_life_one_year_limit() {
    let now = unix_now();
    let mut o = OilLife::default();
    o.record_oil_change(Some(10000.0), Some(now - 300.0 * DAY));
    let est = o.estimate(Some(now));
    assert_eq!(est["limited_by"], "time");
    assert!(approx(est["pct"].as_f64().unwrap(), 100.0 - 300.0 / 365.0 * 100.0, 1.0));
}

#[test]
fn oil_life_learns_from_the_dash_and_keeps_it_after_a_change() {
    let now = unix_now();
    let mut o = OilLife::default();
    o.record_oil_change(Some(0.0), Some(now - 30.0 * DAY));
    o.update_odometer(Some(0.0));
    o.update_odometer(Some(2000.0)); // 2300 effective miles
    o.calibrate(60.0, Some(now)).unwrap(); // dash says 60 % -> 40 % used
    assert!(approx(1.0 / o.rate, 2300.0 / 40.0, 2300.0 / 40.0 * 0.02)); // ~57.5 effective mi per %
    assert!(approx(o.estimate(Some(now))["pct"].as_f64().unwrap(), 60.0, 1.0));
    let learned = o.rate;
    o.record_oil_change(Some(2000.0), None);
    assert_eq!(o.rate, learned);
    assert_eq!(o.estimate(None)["pct"], 100);
}

#[test]
fn cold_and_hard_driving_wear_faster() {
    let (mut warm, mut cold) = (OilLife::default(), OilLife::default());
    warm.record_oil_change(Some(0.0), None);
    cold.record_oil_change(Some(0.0), None);
    for _ in 0..600 {
        warm.feed_sample(Some(60.0), Some(2200.0), Some(195.0), Some(40.0), 1.0);
        cold.feed_sample(Some(60.0), Some(2200.0), Some(110.0), Some(40.0), 1.0);
    }
    assert!(approx(warm.live_mi_pending, 10.0, 0.01));
    assert!(cold.live_eff_pending > warm.live_eff_pending * 1.7);
    warm.update_odometer(Some(0.0));
    warm.update_odometer(Some(10.0));
    assert!(approx(warm.eff_mi, 10.0, 0.05) && approx(warm.live_mi_pending, 0.0, 1e-6));
}

// ------------------------------------------------------------------ hunter

#[test]
fn sweep_only_sends_reads_and_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let car = FakeCivic::default();
    let res = did_hunt::sweep(&car, "18DA60F1", dir.path(), 0x2200, 0x221F, |_, _, _| {}, || false).unwrap();
    assert!(res.finished);
    assert_eq!(res.found.keys().copied().collect::<Vec<_>>(), [0x2210, 0x2211]);
    assert!(car.sent.borrow().iter().all(|r| r[0] == 0x22));
    car.sent.borrow_mut().clear();
    did_hunt::sweep(&car, "18DA60F1", dir.path(), 0x2200, 0x221F, |_, _, _| {}, || false).unwrap();
    assert!(car.sent.borrow().is_empty()); // already done, nothing re-sent
}

#[test]
fn sweep_stops_on_low_battery_and_missing_module() {
    let dir = tempfile::tempdir().unwrap();
    let res =
        did_hunt::sweep(&FakeCivic { volts: 12.0, ..Default::default() }, "18DA60F1", dir.path(), 0, 0xFF, |_, _, _| {}, || false).unwrap();
    assert!(!res.finished && res.stopped_reason.unwrap().contains("battery"));
    let res = did_hunt::sweep(&FakeCivic::default(), "18DA10F1", dir.path(), 0, 0xFFF, |_, _, _| {}, || false).unwrap();
    assert!(!res.finished && res.stopped_reason.unwrap().contains("isn't answering"));
}

#[test]
fn header_check_refuses_odd_targets() {
    for bad in ["7DF0", "18DB33F1", "zz", "18DA60"] {
        assert!(did_hunt::check_header(bad).is_err(), "{bad}");
    }
    assert_eq!(did_hunt::check_header(" 18da60f1 ").unwrap(), "18DA60F1");
    assert_eq!(did_hunt::module_header("meter").unwrap(), "18DA60F1");
}

#[test]
fn rank_finds_the_hidden_oil_byte() {
    let mut car = FakeCivic::default();
    let mut snaps = Vec::new();
    for pct in [92u8, 71, 48] {
        car.oil = pct;
        snaps.push(did_hunt::snapshot(&car, "18DA60F1", &[0x2210, 0x2211], pct as f64).unwrap());
    }
    let best = did_hunt::rank(&snaps, 15).unwrap().remove(0);
    assert_eq!((best.did.as_str(), best.offset, best.scale.as_str(), best.mean_error), ("2210", 2, "byte = %", 0.0));
    car.oil = 33;
    assert_eq!(did_hunt::read_with_recipe(&car, &best.recipe()).unwrap(), Some(33.0));
}

#[test]
fn rank_needs_different_dash_readings() {
    let s = did_hunt::snapshot(&FakeCivic::default(), "18DA60F1", &[0x2210], 80.0).unwrap();
    assert!(did_hunt::rank(&[s.clone(), s], 15).is_err());
}

// ------------------------------------------------------------------ on the demo car

#[test]
fn link_on_the_demo_car_reads_only() {
    let d = mock_session();
    let mon = LinkMonitor::new(d.s.clone(), Arc::new(LinkStore::new(d.dir.path().join("link"))), "laptop");
    let st = mon.refresh().unwrap();
    let fuel = st["fuel_pct"].as_f64().unwrap();
    assert!(55.0 < fuel && fuel <= 62.0);
    assert_eq!(st["mil_on"], false);
    assert_eq!(st["battery_v"], 14.2);
    assert!(st["odometer_mi"].is_null() && st["dsc_km"].as_i64().unwrap() >= 4210); // demo car doesn't answer 01A6
    let r = SessionReader::new(&d.s);
    assert_eq!(r.read_did("18DA60F1", 0x2210).unwrap().data[2], 73); // Honda's number in the cluster
    let res = did_hunt::sweep(&r, "18DA60F1", &d.dir.path().join("hunt"), 0x2208, 0x2212, |_, _, _| {}, || false).unwrap();
    assert_eq!(res.found.keys().copied().collect::<Vec<_>>(), [0x2210, 0x2211]);
    assert!(d.s.read_keys(&["rpm"]).unwrap()["rpm"].is_some()); // back on the engine computer afterwards
    assert_only_reads(&d.sent);
}

#[test]
fn recipe_switches_oil_life_to_hondas_number() {
    let d = mock_session();
    let store = Arc::new(LinkStore::new(d.dir.path().join("link")));
    apply_calibration(&store, &json!({"type": "oil_change", "odometer_mi": 1000})).unwrap();
    store.lock().recipe = Some(Recipe { header: "18DA60F1".into(), did: "2210".into(), offset: 2, width: 1, scale: "byte = %".into() });
    let st = LinkMonitor::new(d.s.clone(), store, "laptop").refresh().unwrap();
    assert_eq!(st["oil"]["source"], "honda");
    assert_eq!(st["oil"]["pct"], 73);
}

#[test]
fn settings_persist_and_never_touch_the_car() {
    let dir = tempfile::tempdir().unwrap();
    let store = LinkStore::new(dir.path());
    apply_calibration(&store, &json!({"type": "set_odometer", "mi": 15000})).unwrap();
    apply_calibration(&store, &json!({"type": "oil_change"})).unwrap();
    let again = LinkStore::new(dir.path());
    assert_eq!(again.lock().tracker.odo_anchor_mi, Some(15000.0));
    assert_eq!(again.lock().oil.changed_odo_mi, Some(15000.0));
    assert_eq!(compose(&again, None, None)["oil"]["pct"], 100);
    assert!(apply_calibration(&store, &json!({"type": "clear_codes"})).is_err());
}

#[test]
fn reads_state_files_from_the_python_version() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("state.json"),
        r#"{"tracker": {"odo_anchor_mi": 31200.0, "odo_extra_km": 12.0, "last_dsc_km": 4300, "odo_from_car": false, "mpg": 32.4, "mpg_learned": 3, "leg_odo_mi": null, "leg_fuel_pct": null},
            "oil": {"changed_at": 1763000000.0, "changed_odo_mi": 30000.0, "rate": 0.0133, "eff_mi": 900.5, "last_odo_mi": 31207.4, "live_mi_pending": 0.0, "live_eff_pending": 0.0, "weight_sum": 10.0, "weight_mi": 8.0, "readings": [{"t": 1763500000.0, "dash_pct": 85.0, "eff_mi": 800.0}], "honda_pct": null, "honda_at": null},
            "honda_oil_recipe": {"header": "18DA60F1", "did": "2210", "offset": 2, "width": 1, "scale": "byte = %"},
            "last_status": {"fuel_pct": 61.2, "odometer_mi": 31207.4}, "settings": {}}"#,
    )
    .unwrap();
    let store = LinkStore::new(dir.path());
    let st = store.lock();
    assert_eq!(st.tracker.mpg, 32.4);
    assert_eq!(st.oil.readings.len(), 1);
    assert_eq!(st.recipe.as_ref().unwrap().did, "2210");
    assert_eq!(st.last_status.as_ref().unwrap()["fuel_pct"], 61.2);
}

// ------------------------------------------------------------------ phone server + relay

fn req(url: &str, key: Option<&str>, body: Option<Value>) -> (u16, String) {
    let r = match &body {
        Some(_) => ureq::post(url),
        None => ureq::get(url),
    }
    .timeout(Duration::from_secs(5));
    let r = match key {
        Some(k) => r.set("X-Link-Key", k),
        None => r,
    };
    let res = match body {
        Some(b) => r.send_json(b),
        None => r.call(),
    };
    match res {
        Ok(resp) => (resp.status(), resp.into_string().unwrap_or_default()),
        Err(ureq::Error::Status(c, resp)) => (c, resp.into_string().unwrap_or_default()),
        Err(e) => panic!("{e}"),
    }
}

fn js(s: &str) -> Value {
    serde_json::from_str(s).unwrap()
}

#[test]
fn phone_server_needs_the_key_and_has_no_service_routes() {
    let d = mock_session();
    let mon = LinkMonitor::new(d.s.clone(), Arc::new(LinkStore::new(d.dir.path().join("link"))), "laptop");
    mon.refresh().unwrap();
    let mut srv = server::start(server::make_handler("sekrit".into(), Some(mon), None), "127.0.0.1", 18300).unwrap();
    let base = format!("http://127.0.0.1:{}", srv.port());
    let (code, page) = req(&format!("{base}/"), None, None);
    assert!(code == 200 && page.contains("0BIDII Link"));
    assert_eq!(req(&format!("{base}/icon-180.png"), None, None).0, 200);
    assert_eq!(js(&req(&format!("{base}/manifest.webmanifest"), None, None).1)["display"], "standalone");
    assert_eq!(req(&format!("{base}/api/status"), None, None).0, 401);
    assert_eq!(req(&format!("{base}/api/status"), Some("nope"), None).0, 401);
    let (code, body) = req(&format!("{base}/api/status"), Some("sekrit"), None);
    let st = js(&body);
    assert!(code == 200 && st["mode"] == "local" && st["fuel_pct"].as_f64().unwrap() > 0.0 && st["connected"] == true);
    // settings from the phone
    assert_eq!(req(&format!("{base}/api/calibrate"), Some("sekrit"), Some(json!({"type": "dash_oil", "pct": 80}))).0, 400); // no oil change yet
    assert_eq!(req(&format!("{base}/api/calibrate"), Some("sekrit"), Some(json!({"type": "dash_oil", "pct": 180}))).0, 400);
    let (code, body) = req(&format!("{base}/api/calibrate"), Some("sekrit"), Some(json!({"type": "oil_change", "odometer_mi": 18000})));
    assert_eq!(code, 200);
    assert_eq!(js(&body)["status"]["oil"]["pct"], 100);
    // nothing that could reach the service module
    for path in ["/api/service/clear", "/api/service/raw", "/api/connect", "/api/push"] {
        assert_eq!(req(&format!("{base}{path}"), Some("sekrit"), Some(json!({"confirm": "CLEAR"}))).0, 404, "{path}");
    }
    srv.shutdown();
    assert_only_reads(&d.sent);
}

#[test]
fn car_box_pushes_to_relay_and_picks_up_phone_settings() {
    let dir = tempfile::tempdir().unwrap();
    let relay = Arc::new(Relay::new(Some(dir.path().join("relay.json"))));
    let mut rsrv = server::start(server::make_handler("relaykey".into(), None, Some(relay)), "127.0.0.1", 18320).unwrap();
    let base = format!("http://127.0.0.1:{}", rsrv.port());
    let d = mock_session();
    let boxmon = LinkMonitor::new(d.s.clone(), Arc::new(LinkStore::new(d.dir.path().join("box"))), "car box");
    boxmon.refresh().unwrap();
    // phone, far from the car, logs an oil change: waits on the relay
    let (code, body) = req(&format!("{base}/api/calibrate"), Some("relaykey"), Some(json!({"type": "oil_change", "odometer_mi": 20000})));
    assert_eq!(code, 200);
    assert_eq!(js(&body)["queued"], 1);
    assert_eq!(req(&format!("{base}/api/push"), Some("wrong"), Some(json!({"status": {}}))).0, 401);
    let pusher = Pusher::new(boxmon.clone(), &base, "relaykey", 60.0);
    let events = pusher.push_once().unwrap();
    assert_eq!(events.iter().map(|e| e["type"].as_str().unwrap()).collect::<Vec<_>>(), ["oil_change"]);
    assert_eq!(boxmon.store.lock().oil.changed_odo_mi, Some(20000.0)); // applied on the car box
    pusher.push_once().unwrap();
    let st = js(&req(&format!("{base}/api/status"), Some("relaykey"), None).1);
    assert_eq!(st["mode"], "relay");
    assert_eq!(st["source"], "car box");
    assert_eq!(st["pending"], 0);
    assert!(st["fuel_pct"].as_f64().unwrap() > 0.0);
    assert_eq!(st["oil"]["pct"], 100);
    assert!(st["box_seen_s"].as_i64().unwrap() <= 1);
    // the relay remembers across restarts
    assert!(Relay::new(Some(dir.path().join("relay.json"))).snapshot()["fuel_pct"].is_number());
    rsrv.shutdown();
    assert_only_reads(&d.sent);
}

#[test]
fn laptop_phone_button_shares_and_stops() {
    let dir = tempfile::tempdir().unwrap();
    let s = Arc::new(Session::new(Paths::new(dir.path())));
    let mut served = webdash::serve(
        s.clone(),
        ServeOptions { http_port: 18340, open_browser: false, connect_mock: true, auto_connect: false, ..Default::default() },
    )
    .unwrap();
    let url = served.url.clone();
    for _ in 0..50 {
        if served.dash.conn.state() == "live" {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let (code, body) = req(&format!("{url}api/link/share"), None, Some(json!({"on": true})));
    let info = js(&body);
    assert!(code == 200 && info["sharing"] == true && info["urls"][0].as_str().unwrap().starts_with("http://"));
    let (code, svg) = req(&format!("{url}api/link/qr.svg"), None, None);
    assert!(code == 200 && svg.contains("<svg"));
    let local = info["local_url"].as_str().unwrap();
    let (base, key) = local.split_once("?k=").unwrap();
    let (code, body) = req(&format!("{base}api/status"), Some(key), None);
    assert_eq!(code, 200);
    assert_eq!(js(&body)["mode"], "local");
    assert_eq!(js(&req(&format!("{url}api/link/share"), None, Some(json!({"on": false}))).1)["sharing"], false);
    served.shutdown();
    s.disconnect();
}
