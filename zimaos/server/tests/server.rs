//! The ZimaOS server end to end, over HTTP.

use std::io::Read;
use std::sync::Arc;

use obidii_zima::store::Store;
use obidii_zima::web::App;
use serde_json::{json, Value};
use zb_httpd::{Options, ServerHandle};

struct Srv {
    url: String,
    h: ServerHandle,
    dir: tempfile::TempDir,
}

impl Drop for Srv {
    fn drop(&mut self) {
        self.h.shutdown();
    }
}

fn start(password: &str) -> Srv {
    let dir = tempfile::tempdir().unwrap();
    let app = App::new(Store::open(dir.path()).unwrap(), None, password);
    let h = zb_httpd::serve("127.0.0.1:0", app.handler(), Options { max_body: obidii_zima::MAX_UPLOAD, ..Default::default() }).unwrap();
    Srv { url: format!("http://127.0.0.1:{}", h.port()), h, dir }
}

/// (status, headers lookup, body)
struct Resp {
    code: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Resp {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
    fn header(&self, k: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.as_str())
    }
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

fn req(url: &str, method: &str, body: Option<Value>, raw: Option<(&[u8], &str)>, headers: &[(&str, &str)]) -> Resp {
    let mut r = ureq::request(method, url);
    for (k, v) in headers {
        r = r.set(k, v);
    }
    let res = if let Some(b) = body {
        r.send_json(b)
    } else if let Some((bytes, ctype)) = raw {
        r.set("Content-Type", ctype).send_bytes(bytes)
    } else {
        r.call()
    };
    let resp = match res {
        Ok(x) => x,
        Err(ureq::Error::Status(_, x)) => x,
        Err(e) => panic!("{e}"),
    };
    let code = resp.status();
    let headers = resp.headers_names().into_iter().map(|n| (n.clone(), resp.header(&n).unwrap_or("").to_string())).collect();
    let mut body = Vec::new();
    resp.into_reader().read_to_end(&mut body).unwrap();
    Resp { code, headers, body }
}

fn get(url: &str) -> Value {
    let r = req(url, "GET", None, None, &[]);
    assert_eq!(r.code, 200, "{url}: {}", r.text());
    r.json()
}

fn send(url: &str, method: &str, body: Value) -> Value {
    let r = req(url, method, Some(body), None, &[]);
    assert!(r.code < 300, "{url}: {} {}", r.code, r.text());
    r.json()
}

#[test]
fn index_and_status() {
    let s = start("");
    let page = req(&format!("{}/", s.url), "GET", None, None, &[]);
    assert!(page.text().contains("0BIDII"));
    let st = get(&format!("{}/api/status", s.url));
    assert_eq!(st["app"], "0bidii");
    assert!(st["categories"].as_array().unwrap().contains(&json!("Oil change")));
    let m = req(&format!("{}/manifest.webmanifest", s.url), "GET", None, None, &[]);
    assert!(m.header("Content-Type").unwrap().contains("manifest"));
    // client-side routes get the app, unknown files 404
    assert!(req(&format!("{}/trips", s.url), "GET", None, None, &[]).text().contains("0BIDII"));
    assert_eq!(req(&format!("{}/nope.js", s.url), "GET", None, None, &[]).code, 404);
}

#[test]
fn static_traversal_blocked() {
    let s = start("");
    assert_eq!(req(&format!("{}/..%2f..%2fserver.py", s.url), "GET", None, None, &[]).code, 404);
    assert_eq!(req(&format!("{}/..%2f..%2fCargo.toml", s.url), "GET", None, None, &[]).code, 404);
}

#[test]
fn record_crud_receipts_and_export() {
    let s = start("");
    let u = &s.url;
    let rec = send(
        &format!("{u}/api/records"),
        "POST",
        json!({
        "date": "2026-10-01", "odometer": "31,200", "category": "Oil change", "title": "0W-20 + filter",
        "parts": "Honda 15400-PLM-A02", "cost_parts": 42.5, "cost_labor": 0, "diy": true, "notes": "Line 1\nLine | 2"}),
    );
    assert_eq!(rec["odometer"], 31200);
    assert_eq!(rec["cost_total"], 42.5);
    assert_eq!(rec["diy"], true);
    let id = rec["id"].as_i64().unwrap();

    let jpg: &[u8] = b"\xff\xd8\xff\xe0fakejpeg";
    let rc =
        req(&format!("{u}/api/records/{id}/receipts?filename=..%2F..%2Fevil%20receipt.jpg"), "POST", None, Some((jpg, "image/jpeg")), &[]);
    assert_eq!(rc.code, 201);
    let rc = rc.json();
    assert_eq!(rc["filename"], "evil receipt.jpg");
    let got = req(&format!("{u}/api/receipts/{}/x.jpg", rc["id"]), "GET", None, None, &[]);
    assert_eq!(got.body, jpg);
    assert_eq!(got.header("Content-Type"), Some("image/jpeg"));

    let bad = req(&format!("{u}/api/records/{id}/receipts?filename=x.exe"), "POST", None, Some((b"MZ", "application/x-msdownload")), &[]);
    assert_eq!(bad.code, 415);

    let mut edited = rec.clone();
    edited["title"] = json!("Oil + filter");
    let rec2 = send(&format!("{u}/api/records/{id}"), "PUT", edited);
    assert_eq!(rec2["title"], "Oil + filter");
    assert_eq!(rec2["receipts"].as_array().unwrap().len(), 1);
    let found: Vec<i64> = get(&format!("{u}/api/records?q=filter")).as_array().unwrap().iter().map(|r| r["id"].as_i64().unwrap()).collect();
    assert_eq!(found, [id]);
    assert_eq!(get(&format!("{u}/api/records?category=Brakes")), json!([]));

    let md = req(&format!("{u}/api/export.md?tzo=300"), "GET", None, None, &[]);
    assert!(md.header("Content-Disposition").unwrap().contains("attachment"));
    let md = md.text();
    assert!(md.contains("# 0BIDII Maintenance Log — 2023 Honda Civic Si"), "{md}");
    assert!(md.contains("### 2026-10-01 · Oil change · 31,200 mi"));
    assert!(!md.contains("Line \\| 2") && md.contains("> Line | 2")); // notes kept verbatim in quote block
    assert!(md.contains(&format!("/api/receipts/{}/evil%20receipt.jpg", rc["id"])));
    assert!(md.contains("- **Done by:** DIY") && md.contains("- **Cost:** $42.50 (parts $42.50)"));

    let zbytes = req(&format!("{u}/api/export.zip"), "GET", None, None, &[]).body;
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(zbytes)).unwrap();
    let names: Vec<String> = z.file_names().map(str::to_string).collect();
    assert!(names.contains(&"0BIDII-maintenance-log.md".to_string()) && names.contains(&"records.json".to_string()));
    let rname = names.iter().find(|n| n.starts_with("receipts/")).unwrap().clone();
    let mut data = Vec::new();
    z.by_name(&rname).unwrap().read_to_end(&mut data).unwrap();
    assert_eq!(data, jpg);
    let mut mdz = String::new();
    z.by_name("0BIDII-maintenance-log.md").unwrap().read_to_string(&mut mdz).unwrap();
    assert!(mdz.contains(&rname));

    send(&format!("{u}/api/records/{id}"), "DELETE", json!({}));
    assert_eq!(get(&format!("{u}/api/records")), json!([]));
    assert_eq!(std::fs::read_dir(s.dir.path().join("receipts")).unwrap().count(), 0);
}

#[test]
fn bad_record_rejected() {
    let s = start("");
    assert_eq!(req(&format!("{}/api/records", s.url), "POST", Some(json!({"date": "yesterday", "title": "x"})), None, &[]).code, 400);
    assert_eq!(req(&format!("{}/api/records/abc", s.url), "GET", None, None, &[]).code, 404);
    assert_eq!(req(&format!("{}/api/records/999", s.url), "GET", None, None, &[]).code, 404);
}

#[test]
fn link_oil_life_and_reminders() {
    let s = start("");
    let u = &s.url;
    let d = (chrono::Utc::now().date_naive() - chrono::Duration::days(30)).format("%Y-%m-%d").to_string();
    send(&format!("{u}/api/records"), "POST", json!({"date": d, "odometer": 30000, "category": "Oil change", "title": "Oil"}));
    send(&format!("{u}/api/snapshot"), "POST", json!({"odometer": 32500, "fuel": 61.2, "mil": false}));
    let link = get(&format!("{u}/api/link"));
    assert_eq!(link["odometer"], 32500);
    assert_eq!(link["odometer_source"], "car");
    assert_eq!(link["oil_life"]["percent"], 50); // 2,500 of 5,000 mi beats the time basis
    let oil = link["reminders"].as_array().unwrap().iter().find(|r| r["category"] == "Oil change").unwrap().clone();
    assert_eq!((oil["due_odometer"].clone(), oil["miles_left"].clone(), oil["status"].clone()), (json!(35000), json!(2500), json!("ok")));
    send(&format!("{u}/api/snapshot"), "POST", json!({"odometer": 34800}));
    let link = get(&format!("{u}/api/link"));
    let oil = link["reminders"].as_array().unwrap().iter().find(|r| r["category"] == "Oil change").unwrap().clone();
    assert_eq!(oil["status"], "soon");
}

#[test]
fn telemetry_trip_stats_and_csv() {
    let s = start("");
    let u = &s.url;
    let t0: i64 = 1_760_000_000_000;
    let mut samples: Vec<Value> =
        (0..61).map(|i| json!({"ts": t0 + i * 1000, "speed": 60, "rpm": 2500 + i, "boost": 5.5, "coolant": 190})).collect();
    samples.push(json!({"ts": t0, "bogus": 1}));
    let out = send(
        &format!("{u}/api/telemetry"),
        "POST",
        json!({"trip": "abc12345", "samples": samples, "source": "iphone", "snapshot": {"fuel": 50, "odometer": 40000}}),
    );
    assert_eq!(out["stored"], 61);
    send(
        &format!("{u}/api/telemetry"),
        "POST",
        json!({"trip": "abc12345", "samples": [{"ts": t0 + 61000, "speed": 60}], "ended": "2026-11-16T10:00:00Z"}),
    );
    let trips = get(&format!("{u}/api/trips"));
    let t = &trips[0];
    assert_eq!(trips.as_array().unwrap().len(), 1);
    assert_eq!(t["samples"], 62);
    assert!(t["ended"].is_string());
    assert!((t["distance_mi"].as_f64().unwrap() - 61.0 / 60.0).abs() < 0.01);
    assert_eq!(t["max_rpm"].as_f64(), Some(2560.0));
    let csv = req(&format!("{u}/api/trips/{}/csv", t["id"]), "GET", None, None, &[]).text();
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(lines.len(), 63);
    assert_eq!(lines[0].split(',').collect::<Vec<_>>(), ["time", "rpm", "speed_mph", "boost_psi", "coolant_f"]);
    assert!(lines[1].starts_with("2025-10-09T08:53:20.000Z,2500,60,5.5,190"), "{}", lines[1]);
    // named for when the trip finished (last sample, 08:54:21Z), in the browser's local time
    let r = req(&format!("{u}/api/trips/{}/csv", t["id"]), "GET", None, None, &[]);
    assert_eq!(r.header("Content-Disposition"), Some("attachment; filename=\"0BIDII-trip-2025-10-09_08-54.csv\""));
    let r = req(&format!("{u}/api/trips/{}/csv?tzo=300", t["id"]), "GET", None, None, &[]);
    assert_eq!(r.header("Content-Disposition"), Some("attachment; filename=\"0BIDII-trip-2025-10-09_03-54.csv\""));
    assert_eq!(get(&format!("{u}/api/link"))["snapshot"]["odometer"], 40000);
    assert_eq!(req(&format!("{u}/api/telemetry"), "POST", Some(json!({"trip": "../x", "samples": []})), None, &[]).code, 400);
    send(&format!("{u}/api/trips/{}", t["id"]), "DELETE", json!({}));
    assert_eq!(get(&format!("{u}/api/trips")), json!([]));
}

#[test]
fn dtc_events() {
    let s = start("");
    let u = &s.url;
    send(&format!("{u}/api/dtc"), "POST", json!({"action": "read", "codes": ["P0420"], "mil": true}));
    assert_eq!(get(&format!("{u}/api/link"))["snapshot"]["codes"], json!(["P0420"]));
    send(&format!("{u}/api/dtc"), "POST", json!({"action": "cleared"}));
    let link = get(&format!("{u}/api/link"));
    assert_eq!(link["snapshot"]["codes"], json!([]));
    assert_eq!(link["snapshot"]["mil"], false);
    let actions: Vec<Value> = get(&format!("{u}/api/dtc")).as_array().unwrap().iter().map(|e| e["action"].clone()).collect();
    assert_eq!(actions, [json!("cleared"), json!("read")]);
    let md = req(&format!("{u}/api/export.md"), "GET", None, None, &[]).text();
    assert!(md.contains("## Trouble code history") && md.contains("| read | P0420 | — |"));
}

#[test]
fn password_and_cross_site() {
    let s = start("hunter22");
    let u = &s.url;
    assert_eq!(get(&format!("{u}/api/status"))["auth"], true);
    assert_eq!(req(&format!("{u}/api/records"), "GET", None, None, &[]).code, 401);
    assert_eq!(req(&format!("{u}/api/login"), "POST", Some(json!({"password": "nope"})), None, &[]).code, 401);
    let ok = req(&format!("{u}/api/login"), "POST", Some(json!({"password": "hunter22"})), None, &[]);
    assert_eq!(ok.code, 200);
    let cookie = ok.header("Set-Cookie").unwrap().split(';').next().unwrap().to_string();
    assert!(ok.header("Set-Cookie").unwrap().contains("HttpOnly"));
    let r = req(&format!("{u}/api/records"), "GET", None, None, &[("Cookie", &cookie)]);
    assert_eq!(r.json(), json!([]));
    let r = req(
        &format!("{u}/api/records"),
        "POST",
        Some(json!({"date": "2026-01-01", "title": "x"})),
        None,
        &[("Cookie", &cookie), ("Origin", "http://evil.example")],
    );
    assert_eq!(r.code, 403);
    // too many wrong tries get throttled
    for _ in 0..12 {
        req(&format!("{u}/api/login"), "POST", Some(json!({"password": "nope"})), None, &[]);
    }
    assert_eq!(req(&format!("{u}/api/login"), "POST", Some(json!({"password": "hunter22"})), None, &[]).code, 429);
}

#[test]
fn settings() {
    let s = start("");
    let st = send(
        &format!("{}/api/settings", s.url),
        "PUT",
        json!({
        "vehicle": {"nickname": "Rio II", "vin": "2HGFE1E5XPH000000"},
        "oil_interval_miles": "6000", "bogus": 1,
        "reminders": [{"category": "Brakes", "miles": "20000"}]}),
    );
    assert_eq!(st["vehicle"]["nickname"], "Rio II");
    assert_eq!(st["vehicle"]["model"], "Civic");
    assert_eq!(st["oil_interval_miles"], 6000);
    assert!(st.get("bogus").is_none());
    assert_eq!(st["reminders"], json!([{"category": "Brakes", "miles": 20000, "months": 0}]));
}

#[test]
fn hunt_state_and_samples() {
    let s = start("");
    let u = &s.url;
    assert_eq!(get(&format!("{u}/api/hunt"))["sample_bytes"], 0);
    let st = send(
        &format!("{u}/api/hunt"),
        "PUT",
        json!({"found": {"2614": "5A 01"}, "done": ["2600-26FF"], "junk": 1,
        "pins": [{"name": "Oil temp", "did": "2614", "offset": 0, "kind": "c40"}]}),
    );
    assert_eq!(st["found"], json!({"2614": "5A 01"}));
    assert!(st.get("junk").is_none());
    assert_eq!(st["pins"][0]["did"], "2614");
    send(&format!("{u}/api/hunt/samples"), "POST", json!({"samples": [{"t": 1, "did": "2614", "hex": "5A01", "ect": 80}]}));
    send(&format!("{u}/api/hunt/samples"), "POST", json!({"samples": [{"t": 2, "did": "2614", "hex": "5C01", "ect": 82}]}));
    let ts: Vec<Value> = get(&format!("{u}/api/hunt/samples")).as_array().unwrap().iter().map(|r| r["t"].clone()).collect();
    assert_eq!(ts, [json!(1), json!(2)]);
    assert!(get(&format!("{u}/api/hunt"))["sample_bytes"].as_u64().unwrap() > 0);
    send(&format!("{u}/api/hunt/samples"), "DELETE", json!({}));
    assert_eq!(get(&format!("{u}/api/hunt/samples")), json!([]));
}

#[test]
fn csv_blanks_and_gap_marker() {
    let s = start("");
    let u = &s.url;
    let t0: i64 = 1_760_000_000_000;
    let samples = json!([{"ts": t0, "rpm": 800, "map": 21, "baro": 101, "stft": 1.5},
                          {"ts": t0 + 1000, "rpm": 810, "map": 22},
                          {"ts": t0 + 61000, "rpm": 2500, "speed": 30, "gap": 60, "lambda": 1.0}]);
    send(&format!("{u}/api/telemetry"), "POST", json!({"trip": "gap12345", "samples": samples}));
    let tid = get(&format!("{u}/api/trips"))[0]["id"].clone();
    let csv = req(&format!("{u}/api/trips/{tid}/csv"), "GET", None, None, &[]).text();
    let rows: Vec<Vec<&str>> = csv.lines().map(|l| l.split(',').collect()).collect();
    assert_eq!(rows[0], ["time", "rpm", "speed_mph", "map_kpa", "baro_kpa", "stft_pct", "lambda", "gap_s"]);
    let col = |name: &str| rows[0].iter().position(|h| *h == name).unwrap();
    assert_eq!(rows[2][col("stft_pct")], ""); // not read that sample: blank, not carried forward
    assert_eq!(rows[3][col("gap_s")], "60");
}

#[test]
fn csv_keeps_misfire_and_pull_columns() {
    let s = start("");
    let u = &s.url;
    let t0: i64 = 1_760_000_000_000;
    let samples = json!([{"ts": t0, "rpm": 820, "pedal": 0, "lambda": 1.0, "lambda_cmd": 1.0},
                          {"ts": t0 + 500, "mis1": 0, "mis2": 2, "mis3": 0, "mis4": 1, "mis_total": 3, "mis_rate": 0.05, "mis_unit_ok": 1},
                          {"ts": t0 + 1000, "rpm": 5200, "map": 190, "pull": 1}]);
    send(&format!("{u}/api/telemetry"), "POST", json!({"trip": "mis12345", "samples": samples}));
    let tid = get(&format!("{u}/api/trips"))[0]["id"].clone();
    let csv = req(&format!("{u}/api/trips/{tid}/csv"), "GET", None, None, &[]).text();
    let rows: Vec<Vec<&str>> = csv.lines().map(|l| l.split(',').collect()).collect();
    let col = |name: &str| rows[0].iter().position(|h| *h == name).unwrap_or_else(|| panic!("{name} in {:?}", rows[0]));
    assert_eq!(rows[2][col("misfire_cyl2")], "2");
    assert_eq!(rows[2][col("misfire_total")], "3");
    assert_eq!(rows[2][col("misfire_units_ok")], "1");
    assert_eq!(rows[1][col("misfire_total")], ""); // only in the sample after a Mode 06 read
    assert_eq!(rows[3][col("pull")], "1");
    assert_eq!(rows[1][col("pedal_pct")], "0");
}

#[test]
fn opens_a_database_made_by_the_python_version() {
    // Same schema, same files: an existing /data folder keeps working.
    let dir = tempfile::tempdir().unwrap();
    {
        let conn = rusqlite::Connection::open(dir.path().join("0bidii.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings VALUES ('vehicle', '{\"year\": 2023, \"make\": \"Honda\", \"model\": \"Civic\", \"trim\": \"Si\", \"vin\": \"\", \"nickname\": \"Rio II\"}');",
        )
        .unwrap();
    }
    std::fs::write(dir.path().join("secret"), "abc123").unwrap();
    let app = App::new(Store::open(dir.path()).unwrap(), None, "pw");
    let mut h = zb_httpd::serve("127.0.0.1:0", app.handler(), Options::default()).unwrap();
    let url = format!("http://127.0.0.1:{}", h.port());
    let ok = req(&format!("{url}/api/login"), "POST", Some(json!({"password": "pw"})), None, &[]);
    // the login cookie is HMAC(secret, "login:" + password), same as before, so old sessions stay valid
    use hmac::Mac;
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(b"abc123").unwrap();
    mac.update(b"login:pw");
    let want: String = mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect();
    assert!(ok.header("Set-Cookie").unwrap().starts_with(&format!("obidii={want};")));
    let st = req(&format!("{url}/api/settings"), "GET", None, None, &[("Cookie", &format!("obidii={want}"))]).json();
    assert_eq!(st["vehicle"]["nickname"], "Rio II");
    h.shutdown();
    let _ = Arc::new(());
}
