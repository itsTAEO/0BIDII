//! Graphical dashboard: a tiny local web server that streams live readings to a page.
//!
//! * Starts offline: the page opens right away and you connect (or pair) from it.
//! * Binds to 127.0.0.1 only and rejects requests whose Host header isn't local
//!   (blocks DNS-rebinding tricks from other websites). State-changing requests must
//!   be JSON, which browsers won't send cross-site without a CORS preflight we never allow.
//! * Still read-only toward the car unless you use Service (which has its own checks):
//!   the page can connect, disconnect, pair the adapter with this computer, and
//!   start/stop a CSV log.

use std::collections::VecDeque;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use zb_httpd::{Handler, Options, Request, Response, ServerHandle};

use crate::bluetooth::{self, likely_obd, normalize_mac, pairing_steps, sockets_supported, BluetoothCtl, Device, PairResult, PIN_RE};
use crate::config::{obj, truthy, Paths};
use crate::error::{Error, Result};
use crate::link::monitor::LinkMonitor;
use crate::link::server::{self as link_server, PhoneShare};
use crate::link::store::LinkStore;
use crate::pids::{self, name_of, unit_of};
use crate::serial::list_serial_ports;
use crate::service;
use crate::session::Session;
use crate::util::{round_to, unix_now, Event};
use crate::vin::MAKES;
use crate::{APP_NAME, VERSION};

pub static DASH_HTML: &[u8] = include_bytes!("../web/dash.html");

pub fn stream_keys() -> Vec<String> {
    let mut k: Vec<String> = pids::DEFAULT_KEYS.iter().map(|s| s.to_string()).collect();
    k.push("runtime_s".into());
    k.extend(pids::derived_keys().into_iter().map(str::to_string));
    k
}

const LOCAL_HOSTS: &[&str] = &["127.0.0.1", "localhost", "[::1]"];

// ---------------------------------------------------------------------- connection

#[derive(Clone)]
struct ConnState {
    state: &'static str, // offline | connecting | live | error
    error: Option<String>,
    target: Option<String>,
}

/// Owns the Session's connection state; connects in the background.
pub struct Connection {
    pub session: Arc<Session>,
    st: Mutex<ConnState>,
    busy: AtomicBool,
}

impl Connection {
    pub fn new(session: Arc<Session>) -> Arc<Self> {
        Arc::new(Connection {
            session,
            st: Mutex::new(ConnState { state: "offline", error: None, target: None }),
            busy: AtomicBool::new(false),
        })
    }

    pub fn state(&self) -> &'static str {
        self.st.lock().unwrap().state
    }

    pub fn snapshot(&self) -> Value {
        let st = self.st.lock().unwrap().clone();
        let s = &self.session;
        let connected = s.connected();
        json!({
            "state": st.state,
            "error": st.error,
            "target": st.target,
            "port": if connected { json!(s.port()) } else { Value::Null },
            "mock": connected && s.is_mock(),
            "vin": if connected { json!(s.vin()) } else { Value::Null },
            "vehicle": if connected { s.vehicle().unwrap_or(Value::Null) } else { Value::Null },
        })
    }

    pub fn connect_async(self: &Arc<Self>, port: Option<String>, mock: bool, remember: bool) -> Value {
        if self.busy.swap(true, Ordering::SeqCst) {
            let mut s = self.snapshot();
            s["note"] = json!("Already connecting.");
            return s;
        }
        {
            let mut st = self.st.lock().unwrap();
            st.state = "connecting";
            st.error = None;
            st.target = if mock { Some("Demo car".into()) } else { port.clone() };
        }
        let me = self.clone();
        thread::spawn(move || {
            match me.session.connect(port.as_deref(), mock) {
                Ok(_) => {
                    let mut st = me.st.lock().unwrap();
                    st.state = "live";
                    st.error = None;
                    drop(st);
                    if remember && !mock {
                        if let Some(p) = port {
                            me.session.paths.save_config(obj([("last_port", json!(p)), ("auto_connect", json!(true))]));
                        }
                    }
                }
                Err(e) => {
                    let mut st = me.st.lock().unwrap();
                    st.state = "error";
                    st.error = Some(e.to_string());
                }
            }
            me.busy.store(false, Ordering::SeqCst);
        });
        self.snapshot()
    }

    pub fn disconnect(&self, forget_auto: bool) -> Value {
        self.session.disconnect();
        {
            let mut st = self.st.lock().unwrap();
            st.state = "offline";
            st.error = None;
        }
        if forget_auto {
            self.session.paths.save_config(obj([("auto_connect", json!(false))]));
        }
        self.snapshot()
    }

    pub fn lost(&self, why: &str) {
        self.session.disconnect();
        let mut st = self.st.lock().unwrap();
        st.state = "error";
        st.error = Some(format!("Lost the adapter: {why}"));
    }
}

// ---------------------------------------------------------------------- pairing

#[derive(Default)]
struct PairState {
    job: Option<&'static str>, // "scan" | "pair"
    devices: Vec<Device>,
    messages: Vec<String>,
    result: Option<PairResult>,
}

/// Background scan/pair jobs for the page to poll.
pub struct Pairing {
    pub ctl: BluetoothCtl,
    st: Mutex<PairState>,
}

impl Pairing {
    pub fn new() -> Arc<Self> {
        Arc::new(Pairing { ctl: BluetoothCtl::default(), st: Mutex::new(PairState::default()) })
    }

    pub fn status(&self) -> Value {
        let st = self.st.lock().unwrap();
        let start = st.messages.len().saturating_sub(8);
        json!({"job": st.job, "devices": st.devices, "messages": &st.messages[start..], "result": st.result})
    }

    fn note(&self, msg: &str) {
        self.st.lock().unwrap().messages.push(msg.to_string());
    }

    pub fn start_scan(self: &Arc<Self>, seconds: u64) -> Value {
        {
            let mut st = self.st.lock().unwrap();
            if st.job.is_some() {
                return json!({"error": "Busy. Wait for the current step to finish."});
            }
            *st = PairState { job: Some("scan"), ..Default::default() };
        }
        let me = self.clone();
        thread::spawn(move || {
            me.note("Scanning for Bluetooth devices…");
            let me2 = me.clone();
            let found = move |mac: &str, name: &str| {
                let mut st = me2.st.lock().unwrap();
                if let Some(d) = st.devices.iter_mut().find(|d| d.mac == mac) {
                    if !name.is_empty() {
                        d.name = name.to_string();
                        d.likely_obd = likely_obd(name);
                    }
                } else {
                    st.devices.push(Device { mac: mac.into(), name: name.into(), paired: false, likely_obd: likely_obd(name) });
                }
            };
            match me.ctl.scan(seconds, found) {
                Ok(devices) => {
                    let n = devices.iter().filter(|d| d.likely_obd).count();
                    let total = devices.len();
                    me.st.lock().unwrap().devices = devices;
                    me.note(&format!("Found {total} devices{}", if n > 0 { format!(", {n} look like OBD adapters.") } else { ".".into() }));
                }
                Err(e) => me.note(&format!("Scan failed: {e}")),
            }
            me.st.lock().unwrap().job = None;
        });
        self.status()
    }

    pub fn start_pair(self: &Arc<Self>, mac: &str, pin: &str) -> Result<Value> {
        let mac = normalize_mac(mac)?;
        let pin = if pin.trim().is_empty() { "1234".to_string() } else { pin.trim().to_string() };
        if !PIN_RE.is_match(&pin) {
            // check up front so the page gets a clear error
            return Err(Error::Bluetooth("The PIN should be 4 to 16 digits (Veepeak's is usually 1234).".into()));
        }
        {
            let mut st = self.st.lock().unwrap();
            if st.job.is_some() {
                return Ok(json!({"error": "Busy. Wait for the current step to finish."}));
            }
            st.job = Some("pair");
            st.result = None;
        }
        let me = self.clone();
        thread::spawn(move || {
            let log = |m: &str| me.note(m);
            match me.ctl.pair(&mac, &pin, Duration::from_secs(45), &log) {
                Ok(res) => {
                    me.note(&res.message);
                    let mut st = me.st.lock().unwrap();
                    for d in st.devices.iter_mut().filter(|d| d.mac == mac) {
                        d.paired = res.paired;
                    }
                    st.result = Some(res);
                }
                Err(e) => {
                    me.note(&e.to_string());
                    me.st.lock().unwrap().result =
                        Some(PairResult { mac: mac.clone(), paired: false, trusted: false, message: e.to_string() });
                }
            }
            me.st.lock().unwrap().job = None;
        });
        Ok(self.status())
    }
}

/// Everything the page can offer to connect to.
pub fn list_adapters(pairing: &Pairing, paths: &Paths) -> Value {
    let cfg = paths.load_config();
    let mut items: Vec<Map<String, Value>> = Vec::new();
    if pairing.ctl.available() {
        if let Ok(paired) = pairing.ctl.paired() {
            for (mac, name) in paired {
                items.push(obj([
                    ("kind", json!("bluetooth")),
                    ("port", json!(format!("bt:{mac}"))),
                    ("name", json!(if name.is_empty() { "Bluetooth device".to_string() } else { name.clone() })),
                    ("detail", json!(mac)),
                    ("likely_obd", json!(likely_obd(&name))),
                    ("usable", json!(sockets_supported())),
                ]));
            }
        }
    }
    for p in list_serial_ports() {
        if p.device.starts_with("/dev/ttyS") && !p.likely_obd_adapter {
            continue; // built-in UARTs that are never the adapter
        }
        if p.description.trim().eq_ignore_ascii_case("n/a") && !p.likely_obd_adapter {
            continue;
        }
        items.push(obj([
            ("kind", json!("serial")),
            ("port", json!(p.device)),
            ("name", json!(if p.description.is_empty() { p.device.clone() } else { p.description.clone() })),
            ("detail", json!(p.device)),
            ("likely_obd", json!(p.likely_obd_adapter)),
            ("usable", json!(true)),
        ]));
    }
    let last = cfg.get("last_port").and_then(Value::as_str).map(str::to_string);
    for it in items.iter_mut() {
        let lu = last.is_some() && it.get("port").and_then(Value::as_str) == last.as_deref();
        it.insert("last_used".into(), json!(lu));
    }
    if let Some(l) = &last {
        if !items.iter().any(|it| it["last_used"] == true) {
            items.push(obj([
                ("kind", json!("remembered")),
                ("port", json!(l)),
                ("name", json!("Last used adapter")),
                ("detail", json!(l)),
                ("likely_obd", json!(true)),
                ("usable", json!(true)),
                ("last_used", json!(true)),
            ]));
        }
    }
    let b = |m: &Map<String, Value>, k: &str| m.get(k).and_then(Value::as_bool).unwrap_or(false);
    items.sort_by_key(|d| {
        (
            !b(d, "last_used"),
            !b(d, "likely_obd"),
            d.get("kind").and_then(Value::as_str) != Some("bluetooth"),
            d.get("name").and_then(Value::as_str).unwrap_or("").to_lowercase(),
        )
    });
    json!({"adapters": items, "auto_connect": cfg.get("auto_connect").map(truthy).unwrap_or(false), "last_port": last})
}

pub fn platform_info(pairing: &Pairing) -> Map<String, Value> {
    obj([
        ("platform", json!(bluetooth::platform())),
        ("flatpak", json!(std::env::var_os("FLATPAK_ID").is_some())),
        ("can_pair", json!(pairing.ctl.available())),
        ("bt_sockets", json!(sockets_supported())),
        ("pairing_steps", json!(pairing_steps())),
    ])
}

// ---------------------------------------------------------------------- live data

/// Reads the car while connected and keeps the newest snapshot for the page.
pub struct Poller {
    conn: Arc<Connection>,
    link_monitor: Option<Arc<LinkMonitor>>,
    interval: f64,
    latest: Mutex<Value>,
    seq: AtomicU64,
    cond: Condvar,
    pub halt: Event,
    times: Mutex<VecDeque<Instant>>,
    pub clients: AtomicUsize,
    pub last_client_seen: Mutex<Instant>,
}

impl Poller {
    pub fn new(conn: Arc<Connection>, interval: f64, link_monitor: Option<Arc<LinkMonitor>>) -> Arc<Self> {
        Arc::new(Poller {
            conn,
            link_monitor,
            interval,
            latest: Mutex::new(json!({"seq": 0, "values": {}})),
            seq: AtomicU64::new(0),
            cond: Condvar::new(),
            halt: Event::new(),
            times: Mutex::new(VecDeque::with_capacity(20)),
            clients: AtomicUsize::new(0),
            last_client_seen: Mutex::new(Instant::now()),
        })
    }

    pub fn start(self: &Arc<Self>) {
        let me = self.clone();
        thread::Builder::new().name("0bidii-poller".into()).spawn(move || me.run()).expect("spawn poller");
    }

    fn run(&self) {
        let keys = stream_keys();
        let mut failures = 0u32;
        while !self.halt.is_set() {
            let t0 = Instant::now();
            let session = &self.conn.session;
            let live = session.connected() && self.conn.state() == "live";
            let (mut values, mut error) = (json!({}), Value::Null);
            if live {
                // While a drive log runs, the logger owns the adapter; show its latest values.
                let read = if session.logging_active() { Ok(session.live_values(&keys, 3.0)) } else { session.read(Some(&keys)) };
                match read {
                    Ok(v) => {
                        failures = 0;
                        if let Some(m) = &self.link_monitor {
                            m.feed(&v);
                        }
                        let mut t = self.times.lock().unwrap();
                        if t.len() == 20 {
                            t.pop_front();
                        }
                        t.push_back(Instant::now());
                        values = json!(v);
                    }
                    Err(e) => {
                        failures += 1;
                        values = self.latest.lock().unwrap().get("values").cloned().unwrap_or(json!({}));
                        error = json!(e.to_string());
                        if failures >= 5 {
                            self.conn.lost(&e.to_string());
                            failures = 0;
                        }
                    }
                }
            } else {
                self.times.lock().unwrap().clear();
            }
            let rate = {
                let t = self.times.lock().unwrap();
                if t.len() > 1 {
                    (t.len() - 1) as f64 / (*t.back().unwrap() - *t.front().unwrap()).as_secs_f64().max(1e-6)
                } else {
                    0.0
                }
            };
            let status = session.logging_status().unwrap_or(json!({}));
            let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
            {
                let mut latest = self.latest.lock().unwrap();
                *latest = json!({
                    "seq": seq,
                    "t": unix_now(),
                    "values": values,
                    "error": error,
                    "rate": round_to(rate, 1),
                    "logging": status.get("logging").and_then(Value::as_bool).unwrap_or(false),
                    "log_rows": status.get("rows").cloned().unwrap_or(json!(0)),
                    "link": self.conn.snapshot(),
                });
                self.cond.notify_all();
            }
            let live = session.connected() && self.conn.state() == "live";
            let wait = (if live { self.interval } else { 0.5 }) - t0.elapsed().as_secs_f64();
            crate::util::wait_secs(&self.halt, wait);
        }
        self.cond.notify_all();
    }

    pub fn wait_newer(&self, seq: u64, timeout: Duration) -> Value {
        let g = self.latest.lock().unwrap();
        let cur = g.get("seq").and_then(Value::as_u64).unwrap_or(0);
        if cur <= seq {
            let (g, _) = self.cond.wait_timeout(g, timeout).unwrap();
            return g.clone();
        }
        g.clone()
    }

    pub fn latest(&self) -> Value {
        self.latest.lock().unwrap().clone()
    }
}

// ---------------------------------------------------------------------- car picture + logos

pub const CAR_TYPES: &[(&str, &str)] =
    &[("png", "image/png"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("webp", "image/webp"), ("svg", "image/svg+xml")];
pub const CAR_MAX_BYTES: u64 = 5 * 1024 * 1024;
/// need transparency
pub const LOGO_TYPES: &[(&str, &str)] = &[("svg", "image/svg+xml"), ("png", "image/png"), ("webp", "image/webp")];

/// (path, content type) of the user's car picture in the data folder.
pub fn car_image_path(paths: &Paths) -> Option<(PathBuf, &'static str)> {
    CAR_TYPES.iter().find_map(|(ext, ctype)| {
        let p = paths.root.join(format!("car.{ext}"));
        let m = fs::metadata(&p).ok()?;
        (m.is_file() && m.len() <= CAR_MAX_BYTES).then_some((p, *ctype))
    })
}

/// (path, content type) of the user's logo file for a make. Only known makes.
pub fn brand_logo_path(paths: &Paths, slug: &str) -> Option<(PathBuf, &'static str)> {
    if !MAKES.iter().any(|(s, _)| *s == slug) {
        return None;
    }
    LOGO_TYPES.iter().find_map(|(ext, ctype)| {
        let p = paths.logos().join(format!("{slug}.{ext}"));
        let m = fs::metadata(&p).ok()?;
        (m.is_file() && m.len() <= CAR_MAX_BYTES).then_some((p, *ctype))
    })
}

pub fn available_logos(paths: &Paths) -> Vec<&'static str> {
    MAKES.iter().map(|(s, _)| *s).filter(|s| brand_logo_path(paths, s).is_some()).collect()
}

// ---------------------------------------------------------------------- the dashboard

pub struct Dash {
    pub session: Arc<Session>,
    pub conn: Arc<Connection>,
    pub poller: Arc<Poller>,
    pub pairing: Arc<Pairing>,
    pub monitor: Arc<LinkMonitor>,
    pub phone: Arc<PhoneShare>,
    /// Set by the app when its own window couldn't open, so the dash can say why it's in a browser.
    pub window_note: Mutex<Option<String>>,
    /// Set when the dashboard should shut down (quit button, idle watchdog, Ctrl+C).
    pub stopping: Event,
}

impl Dash {
    pub fn stop(&self) {
        self.poller.halt.set();
        self.monitor.halt.set();
        self.phone.close();
        self.stopping.set();
    }
}

fn send(code: u16, body: impl Into<Vec<u8>>, ctype: &str) -> Response {
    Response::new(code, ctype, body).header("Cache-Control", "no-store").header("X-Content-Type-Options", "nosniff")
}

fn send_json(v: &Value, code: u16) -> Response {
    send(code, v.to_string(), "application/json")
}

fn send_file(path: &PathBuf, ctype: &str) -> Response {
    match fs::read(path) {
        Ok(body) => send(200, body, ctype).header("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; sandbox"),
        Err(_) => Response::error(404, ""),
    }
}

fn is_local(req: &Request) -> bool {
    let host = req.header("Host").unwrap_or("");
    let host = match host.rsplit_once(':') {
        Some((h, p)) if !p.contains(']') => h,
        _ => host,
    };
    LOCAL_HOSTS.contains(&host)
}

pub fn make_handler(dash: Arc<Dash>) -> Handler {
    Arc::new(move |req: Request| {
        if !is_local(&req) {
            return Response::error(403, "This dashboard only answers on localhost.");
        }
        match req.method.as_str() {
            "GET" | "HEAD" => get(&dash, &req),
            "POST" => post(&dash, &req),
            _ => Response::error(405, ""),
        }
    })
}

fn get(dash: &Arc<Dash>, req: &Request) -> Response {
    let s = &dash.session;
    let paths = &s.paths;
    match req.path() {
        "/" | "/index.html" => send(200, DASH_HTML, "text/html; charset=utf-8"),
        "/api/status" => {
            let mut m = obj([
                ("app", json!("0bidii")),
                ("name", json!(APP_NAME)),
                ("version", json!(VERSION)),
                ("link", dash.conn.snapshot()),
                ("car_image", json!(car_image_path(paths).is_some())),
                ("logos", json!(available_logos(paths))),
                ("window_note", json!(*dash.window_note.lock().unwrap())),
                ("theme", json!(paths.config_str("theme").unwrap_or_else(|| "system".into()))),
            ]);
            m.extend(platform_info(&dash.pairing));
            send_json(&Value::Object(m), 200)
        }
        "/api/codes" => {
            if !s.connected() {
                return send_json(&json!({"error": "Not connected to the car."}), 400);
            }
            match s.trouble_codes() {
                Ok(c) => send_json(&c, 200),
                Err(e) => err_response(&e),
            }
        }
        "/api/service" => {
            let mut v = service::info();
            v["history"] = json!(service::history(s, 30));
            v["demo_engine_off"] = json!(s.demo_engine_off());
            v["connected"] = json!(s.connected());
            send_json(&v, 200)
        }
        "/api/service/check" => {
            if !s.connected() {
                return send_json(&json!({"error": "Not connected to the car."}), 400);
            }
            match service::preflight(s) {
                Ok(checks) => send_json(&json!({"ok": checks.iter().all(|c| c.ok), "checks": checks}), 200),
                Err(e) => err_response(&e),
            }
        }
        "/api/meta" => {
            let labels: Map<String, Value> =
                stream_keys().iter().map(|k| (k.clone(), json!({"name": name_of(k), "unit": unit_of(k)}))).collect();
            send_json(
                &json!({"mock": s.is_mock(), "vin": s.vin(), "port": s.port(), "available": s.available_keys(), "labels": labels}),
                200,
            )
        }
        "/api/adapters" => send_json(&list_adapters(&dash.pairing, paths), 200),
        "/api/car-image" => match car_image_path(paths) {
            Some((p, ct)) => send_file(&p, ct),
            None => Response::error(404, "No car picture. Put car.png (or .jpg/.webp/.svg) in your 0BIDII folder."),
        },
        "/api/brand-logo" => {
            let slug = req.query().get("make").cloned().unwrap_or_default();
            match brand_logo_path(paths, &slug) {
                Some((p, ct)) => send_file(&p, ct),
                None => Response::error(404, &format!("No logo file for {} in your 0BIDII/logos folder.", crate::util::py_repr(&slug))),
            }
        }
        "/api/pair/status" => send_json(&dash.pairing.status(), 200),
        "/api/link" => send_json(&dash.phone.info(), 200),
        "/api/link/qr.svg" => match dash.phone.urls().first().and_then(|u| crate::qr::svg(u)) {
            Some(svg) => send(200, svg, "image/svg+xml"),
            None => Response::error(404, ""),
        },
        "/events" => events(dash.poller.clone()),
        _ => Response::error(404, ""),
    }
}

fn events(poller: Arc<Poller>) -> Response {
    Response::stream(
        200,
        "text/event-stream",
        Box::new(move |w: &mut dyn Write| {
            poller.clients.fetch_add(1, Ordering::SeqCst);
            let mut seq = 0u64;
            let result = (|| -> std::io::Result<()> {
                while !poller.halt.is_set() {
                    let snap = poller.wait_newer(seq, Duration::from_secs(2));
                    let s = snap.get("seq").and_then(Value::as_u64).unwrap_or(0);
                    if s == seq {
                        w.write_all(b": keepalive\n\n")?;
                    } else {
                        seq = s;
                        w.write_all(format!("data: {snap}\n\n").as_bytes())?;
                    }
                }
                Ok(())
            })();
            poller.clients.fetch_sub(1, Ordering::SeqCst);
            *poller.last_client_seen.lock().unwrap() = Instant::now();
            result
        }),
    )
    .header("Cache-Control", "no-store")
}

fn err_response(e: &Error) -> Response {
    let (code, body) = e.to_http();
    send_json(&body, code)
}

fn post(dash: &Arc<Dash>, req: &Request) -> Response {
    if req.content_type() != "application/json" {
        return Response::error(415, "");
    }
    let body: Value = match serde_json::from_slice(if req.body.is_empty() { b"{}" } else { &req.body }) {
        Ok(v) => v,
        Err(_) => return Response::error(400, ""),
    };
    match route(dash, req.path(), &body) {
        Ok(Some(v)) => send_json(&v, 200),
        Ok(None) => Response::error(404, ""),
        Err(e) => err_response(&e),
    }
}

fn s_field(body: &Value, k: &str, default: &str) -> String {
    match body.get(k) {
        None | Some(Value::Null) => default.to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

fn b_field(body: &Value, k: &str, default: bool) -> bool {
    body.get(k).map(truthy).unwrap_or(default)
}

fn confirm(body: &Value) -> Option<String> {
    body.get("confirm").and_then(|v| v.as_str().map(str::to_string))
}

fn route(dash: &Arc<Dash>, path: &str, body: &Value) -> Result<Option<Value>> {
    let s = &dash.session;
    Ok(Some(match path {
        "/api/connect" => {
            if b_field(body, "mock", false) {
                dash.conn.connect_async(None, true, true)
            } else {
                let mut port = s_field(body, "port", "").trim().to_string();
                if port.is_empty() {
                    return Err(Error::value("Pick an adapter or type a port first."));
                }
                if port.to_lowercase().starts_with("bt:") {
                    port = format!("bt:{}", normalize_mac(&port[3..])?);
                }
                dash.conn.connect_async(Some(port), false, b_field(body, "remember", true))
            }
        }
        "/api/disconnect" => dash.conn.disconnect(b_field(body, "forget_auto", false)),
        "/api/settings" => {
            let mut changes = Map::new();
            if let Some(v) = body.get("auto_connect") {
                changes.insert("auto_connect".into(), json!(truthy(v)));
            }
            if let Some(t) = body.get("theme") {
                match t.as_str() {
                    Some(x @ ("dark" | "light" | "system")) => changes.insert("theme".into(), json!(x)),
                    _ => return Err(Error::value("theme must be dark, light or system")),
                };
            }
            if changes.is_empty() {
                return Err(Error::value("Nothing to change."));
            }
            Value::Object(s.paths.save_config(changes))
        }
        // -- service: clear codes, resets, expert writes (safety checks live in service.rs)
        "/api/service/clear" => service::clear_codes(s, confirm(body).as_deref())?,
        "/api/service/reset" => {
            service::reset_module(s, &s_field(body, "module", "ecm"), &s_field(body, "kind", "soft"), confirm(body).as_deref())?
        }
        "/api/service/raw" => service::raw_request(s, &s_field(body, "header", ""), &s_field(body, "data", ""), confirm(body).as_deref())?,
        "/api/service/explain" => service::explain(&s_field(body, "data", ""))?,
        "/api/service/demo-engine" => {
            s.set_demo_engine(b_field(body, "off", false))?;
            json!({"demo_engine_off": s.demo_engine_off()})
        }
        "/api/pair/scan" | "/api/pair/pair" if !dash.pairing.ctl.available() => {
            return Err(Error::Bluetooth("Pairing from the app isn't available here. Use your system's Bluetooth settings.".into()));
        }
        "/api/pair/scan" => dash.pairing.start_scan(body.get("seconds").and_then(Value::as_u64).unwrap_or(12)),
        "/api/pair/pair" => dash.pairing.start_pair(&s_field(body, "mac", ""), &s_field(body, "pin", "1234"))?,
        "/api/log" => {
            if !s.connected() {
                return Err(Error::value("Connect to the car before starting a log."));
            }
            match body.get("action").and_then(Value::as_str) {
                Some("start") => s.start_logging(0.0, None, "dash")?,
                Some("stop") => s.stop_logging().unwrap_or(json!({"logging": false})),
                _ => return Err(Error::value("action must be start or stop")),
            }
        }
        "/api/link/share" => dash.phone.set(b_field(body, "on", false))?,
        "/api/link/refresh" => {
            dash.monitor.kick.set();
            json!({"ok": true})
        }
        "/api/quit" => {
            let d = dash.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(300));
                d.stop();
            });
            json!({"quitting": true})
        }
        _ => return Ok(None),
    }))
}

// ---------------------------------------------------------------------- serving

/// URL of a 0BIDII dashboard already running on this port, if any.
pub fn find_running(http_port: u16) -> Option<String> {
    let url = format!("http://127.0.0.1:{http_port}/");
    let resp = ureq::get(&format!("{url}api/status")).timeout(Duration::from_millis(1500)).call().ok()?;
    let v: Value = resp.into_json().ok()?;
    (v.get("app").and_then(Value::as_str) == Some("0bidii")).then_some(url)
}

pub struct ServeOptions {
    pub http_port: u16,
    pub interval: f64,
    pub open_browser: bool,
    pub connect_port: Option<String>,
    pub connect_mock: bool,
    pub auto_connect: bool,
    pub exit_when_idle: bool,
}

impl Default for ServeOptions {
    fn default() -> Self {
        ServeOptions {
            http_port: 8088,
            interval: 0.15,
            open_browser: true,
            connect_port: None,
            connect_mock: false,
            auto_connect: true,
            exit_when_idle: false,
        }
    }
}

pub struct Served {
    pub dash: Arc<Dash>,
    pub server: ServerHandle,
    pub url: String,
}

impl Served {
    /// Block until the dashboard is told to stop, then shut everything down.
    pub fn wait(mut self) {
        self.dash.stopping.wait_forever();
        self.shutdown();
    }

    pub fn shutdown(&mut self) {
        self.dash.stop();
        self.server.shutdown();
    }
}

pub fn serve(session: Arc<Session>, opts: ServeOptions) -> Result<Served> {
    let paths = session.paths.clone();
    let conn = Connection::new(session.clone());
    let pairing = Pairing::new();
    let store = Arc::new(LinkStore::new(paths.link()));
    let monitor = LinkMonitor::new(session.clone(), store, "laptop");
    monitor.start();
    let phone = Arc::new(PhoneShare::new(monitor.clone(), link_server::DEFAULT_PORT));
    let poller = Poller::new(conn.clone(), opts.interval, Some(monitor.clone()));
    poller.start();

    let dash = Arc::new(Dash {
        session: session.clone(),
        conn: conn.clone(),
        poller: poller.clone(),
        pairing,
        monitor,
        phone: phone.clone(),
        window_note: Mutex::new(None),
        stopping: Event::new(),
    });

    let mut server = None;
    for port in opts.http_port..opts.http_port.saturating_add(20) {
        // step past a busy port
        let o = Options { max_body: 64 * 1024, keep_alive: true, server_name: "0bidii".into(), ..Default::default() };
        if let Ok(h) = zb_httpd::serve(("127.0.0.1", port), make_handler(dash.clone()), o) {
            server = Some(h);
            break;
        }
    }
    let Some(server) = server else {
        dash.stop();
        return Err(Error::Io(std::io::Error::other(format!(
            "No free port between {} and {}.",
            opts.http_port,
            opts.http_port.saturating_add(19)
        ))));
    };

    if paths.config_bool("link_share") {
        // you left Phone sharing on last time
        if let Err(e) = phone.set(true) {
            eprintln!("0bidii: couldn't share Link to the phone: {e}");
        }
    }

    // Connect in the background so the page shows up immediately.
    if opts.connect_mock {
        conn.connect_async(None, true, true);
    } else if let Some(p) = opts.connect_port.clone() {
        conn.connect_async(Some(p), false, true);
    } else if opts.auto_connect {
        let cfg = paths.load_config();
        if cfg.get("auto_connect").map(truthy).unwrap_or(false) {
            if let Some(p) = cfg.get("last_port").and_then(Value::as_str) {
                conn.connect_async(Some(p.to_string()), false, true);
            }
        }
    }

    if opts.exit_when_idle {
        // launched from the app menu: quit a while after the last tab closes
        let d = dash.clone();
        thread::spawn(move || {
            let started = Instant::now();
            while !d.poller.halt.wait(Duration::from_secs(5)) {
                let seen = *d.poller.last_client_seen.lock().unwrap();
                let idle_for = seen.elapsed().as_secs_f64();
                let never = seen <= started + Duration::from_millis(10);
                if d.poller.clients.load(Ordering::SeqCst) == 0 && ((never && idle_for > 180.0) || (!never && idle_for > 45.0)) {
                    eprintln!("0bidii: no dashboard open for a while; quitting.");
                    d.stop();
                }
            }
        });
    }

    let url = format!("http://127.0.0.1:{}/", server.port());
    if opts.open_browser {
        let u = url.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(600));
            crate::appwindow::open_browser(&u);
        });
    }
    Ok(Served { dash, server, url })
}
