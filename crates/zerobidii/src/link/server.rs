//! The phone side of 0BIDII Link: a small web server your iPhone opens.
//!
//! Three ways to run it, same phone app every time:
//!
//! - **laptop**  0BIDII on the laptop shares Link on your Wi-Fi/hotspot (the dashboard's
//!   Phone button, or `0bidii link serve`).
//! - **car box** a Pi in the car runs `0bidii link serve --push https://<relay>` and sends
//!   status to the relay every minute. That's the HondaLink part: you check from
//!   anywhere, the box does the talking.
//! - **relay**   `0bidii link relay` on XNAS2 (or any always-on box). Holds the latest
//!   status from the car box and serves the phone app, so the phone never needs
//!   to be near the car. Settings you change on the phone (oil change, dash %,
//!   odometer) wait here until the car box checks in.
//!
//! Safety: this server has no route into `service` and no way to send anything to the
//! car. Every API call needs the Link key (shown when you start it, saved in
//! ~/0BIDII/config.json). Car data only ever flows out; settings only change Link's own
//! notes file.

use std::fs;
use std::net::UdpSocket;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{json, Map, Value};
use zb_httpd::{Handler, Options, Request, Response, ServerHandle};

use super::monitor::{apply_calibration, LinkMonitor};
use crate::config::{obj, Paths};
use crate::error::{Error, Result};
use crate::util::{self, ct_eq, round_int, unix_now, Event};
use crate::VERSION;

pub const DEFAULT_PORT: u16 = 8099;
pub const MAX_BODY: usize = 32 * 1024;
pub const PUSH_EVERY_S: f64 = 60.0;
pub const MAX_QUEUE: usize = 50;

pub static LINK_HTML: &[u8] = include_bytes!("../../web/link.html");
pub static ICON_180: &[u8] = include_bytes!("../../web/icon-180.png");
pub static ICON_512: &[u8] = include_bytes!("../../web/icon-512.png");

/// The phone key, made on first use and kept in config.json.
pub fn link_key(paths: &Paths) -> String {
    if let Some(k) = paths.config_str("link_key").filter(|k| !k.is_empty()) {
        return k;
    }
    let key = util::token_urlsafe(18);
    paths.save_config(obj([("link_key", json!(key))]));
    key
}

/// This computer's addresses on the local network, best guess first.
pub fn lan_addresses() -> Vec<String> {
    let mut found = Vec::new();
    if let Ok(s) = UdpSocket::bind("0.0.0.0:0") {
        // no packet is sent; just picks the outgoing interface
        if s.connect("10.255.255.255:1").is_ok() {
            if let Ok(a) = s.local_addr() {
                found.push(a.ip().to_string());
            }
        }
    }
    if found.is_empty() || found[0] == "0.0.0.0" {
        return vec!["127.0.0.1".into()];
    }
    found
}

pub const SW_JS: &str = "// 0BIDII Link: keeps the app shell available offline; status always comes from the network.
const SHELL = 'link-shell-v1';
self.addEventListener('install', e => e.waitUntil(caches.open(SHELL).then(c => c.addAll(['./', './icon-180.png']))));
self.addEventListener('activate', e => e.waitUntil(self.clients.claim()));
self.addEventListener('fetch', e => {
  const u = new URL(e.request.url);
  if (e.request.method !== 'GET' || u.pathname.includes('/api/')) return;
  e.respondWith(fetch(e.request).then(r => { const c = r.clone(); caches.open(SHELL).then(s => s.put(e.request, c)); return r; })
    .catch(() => caches.match(e.request)));
});
";

pub fn manifest() -> String {
    json!({
        "name": "0BIDII Link",
        "short_name": "Link",
        "start_url": "./",
        "scope": "./",
        "display": "standalone",
        "background_color": "#010208",
        "theme_color": "#010208",
        "icons": [{"src": "icon-180.png", "sizes": "180x180", "type": "image/png"},
                  {"src": "icon-512.png", "sizes": "512x512", "type": "image/png"}],
    })
    .to_string()
}

// ---------------------------------------------------------------------- relay

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct RelayState {
    status: Option<Map<String, Value>>,
    box_seen: Option<f64>,
    queue: Vec<Value>,
}

/// Holds what the car box last sent, and settings waiting for it.
pub struct Relay {
    state: Mutex<RelayState>,
    pub path: Option<PathBuf>,
}

impl Relay {
    pub fn new(path: Option<PathBuf>) -> Self {
        let state = path.as_ref().and_then(|p| fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Relay { state: Mutex::new(state), path }
    }

    fn save(&self, st: &RelayState) {
        let Some(p) = &self.path else { return };
        if let Some(d) = p.parent() {
            let _ = fs::create_dir_all(d);
        }
        let _ = fs::write(p, serde_json::to_string(st).unwrap_or_default());
    }

    /// The car box checked in: keep its status, hand over waiting settings.
    pub fn push(&self, status: Map<String, Value>) -> Vec<Value> {
        let mut st = self.state.lock().unwrap();
        st.status = Some(status);
        st.box_seen = Some(unix_now());
        let events = std::mem::take(&mut st.queue);
        self.save(&st);
        events
    }

    pub fn enqueue(&self, ev: Value) -> usize {
        let mut st = self.state.lock().unwrap();
        st.queue.push(ev);
        let n = st.queue.len();
        if n > MAX_QUEUE {
            st.queue.drain(..n - MAX_QUEUE);
        }
        self.save(&st);
        st.queue.len()
    }

    pub fn snapshot(&self) -> Value {
        let now = unix_now();
        let st = self.state.lock().unwrap();
        let mut out = st.status.clone().unwrap_or_default();
        if let Some(t) = out.get("time").and_then(Value::as_f64) {
            if t != 0.0 {
                out.insert("age_s".into(), json!(round_int(now - t)));
            }
        }
        out.insert("box_seen_s".into(), st.box_seen.map(|b| json!(round_int(now - b))).unwrap_or(Value::Null));
        out.insert("pending".into(), json!(st.queue.len()));
        out.entry("source").or_insert(json!("car box"));
        Value::Object(out)
    }
}

// ---------------------------------------------------------------------- HTTP

fn send(code: u16, body: impl Into<Vec<u8>>, ctype: &str, cache: &str) -> Response {
    Response::new(code, ctype, body)
        .header("Cache-Control", cache)
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer")
}

fn send_json(obj: &Value, code: u16) -> Response {
    send(code, obj.to_string(), "application/json", "no-store")
}

pub fn make_handler(key: String, monitor: Option<Arc<LinkMonitor>>, relay: Option<Arc<Relay>>) -> Handler {
    Arc::new(move |req: Request| handle(&req, &key, monitor.as_ref(), relay.as_ref()))
}

fn status(monitor: Option<&Arc<LinkMonitor>>, relay: Option<&Arc<Relay>>) -> Value {
    let mut st = if let Some(r) = relay {
        let mut s = r.snapshot();
        s["mode"] = json!("relay");
        s
    } else if let Some(m) = monitor {
        let mut s = m.status();
        s["mode"] = json!("local");
        s["connected"] = json!(m.session.connected());
        s["error"] = json!(m.error());
        s
    } else {
        json!({})
    };
    st["server_version"] = json!(VERSION);
    st
}

fn handle(req: &Request, key: &str, monitor: Option<&Arc<LinkMonitor>>, relay: Option<&Arc<Relay>>) -> Response {
    let path = req.path().trim_end_matches('/');
    let path = if path.is_empty() { "/" } else { path };
    let authed = || ct_eq(req.header("X-Link-Key").unwrap_or("").as_bytes(), key.as_bytes());
    let unauthorized = || send_json(&json!({"error": "Wrong or missing Link key. Open the link from 0BIDII again."}), 401);

    if req.method == "GET" || req.method == "HEAD" {
        return match path {
            "/" | "/index.html" => send(200, LINK_HTML, "text/html; charset=utf-8", "no-store"),
            "/manifest.webmanifest" => send(200, manifest(), "application/manifest+json", "max-age=3600"),
            "/sw.js" => send(200, SW_JS, "text/javascript", "no-store"),
            "/favicon.ico" | "/apple-touch-icon.png" | "/apple-touch-icon-precomposed.png" | "/icon-180.png" => {
                send(200, ICON_180, "image/png", "max-age=86400")
            }
            "/icon-512.png" => send(200, ICON_512, "image/png", "max-age=86400"),
            "/api/status" => {
                if authed() {
                    send_json(&status(monitor, relay), 200)
                } else {
                    unauthorized()
                }
            }
            "/api/ping" => {
                send_json(&json!({"app": "0bidii-link", "version": VERSION, "mode": if relay.is_some() { "relay" } else { "local" }}), 200)
            }
            _ => Response::error(404, ""),
        };
    }
    if req.method != "POST" {
        return Response::error(405, "");
    }
    if !authed() {
        return unauthorized();
    }
    if req.content_type() != "application/json" {
        return Response::error(415, "");
    }
    let body: Value = match serde_json::from_slice::<Value>(if req.body.is_empty() { b"{}" } else { &req.body }) {
        Ok(v @ Value::Object(_)) => v,
        _ => return send_json(&json!({"error": "Bad request."}), 400),
    };
    let result: Result<Response> = (|| match path {
        "/api/calibrate" => {
            let ev = clean_event(&body)?;
            if let Some(r) = relay {
                let n = r.enqueue(ev);
                Ok(send_json(&json!({"ok": true, "queued": n, "note": "Saved. It reaches the car box next time it checks in."}), 200))
            } else if let Some(m) = monitor {
                let mut res = apply_calibration(&m.store, &ev)?;
                m.kick.set();
                res["status"] = status(monitor, relay);
                Ok(send_json(&res, 200))
            } else {
                Ok(Response::error(404, ""))
            }
        }
        "/api/refresh" => {
            if let Some(m) = monitor {
                m.kick.set();
            }
            Ok(send_json(&json!({"ok": true}), 200))
        }
        "/api/push" if relay.is_some() => {
            let Some(st) = body.get("status").and_then(Value::as_object) else {
                return Err(Error::value("Push needs a status object."));
            };
            let events = relay.unwrap().push(st.clone());
            Ok(send_json(&json!({"ok": true, "events": events}), 200))
        }
        _ => Ok(Response::error(404, "")),
    })();
    match result {
        Ok(r) => r,
        Err(e) => {
            let msg = e.to_string();
            send_json(&json!({"error": if msg.is_empty() { "Bad value.".to_string() } else { msg }}), 400)
        }
    }
}

/// Only the three settings the phone can change, with numbers checked.
pub fn clean_event(body: &Value) -> Result<Value> {
    let kind = body.get("type").and_then(Value::as_str).unwrap_or("");
    let mut ev = json!({"type": kind, "when": unix_now()});
    match kind {
        "oil_change" => {
            let v = body.get("odometer_mi").unwrap_or(&Value::Null);
            if !v.is_null() && v.as_str() != Some("") {
                ev["odometer_mi"] = json!(num(v, 0.0, 1_000_000.0, "odometer")?);
            }
        }
        "dash_oil" => ev["pct"] = json!(num(body.get("pct").unwrap_or(&Value::Null), 0.0, 100.0, "oil life %")?),
        "set_odometer" => ev["mi"] = json!(num(body.get("mi").unwrap_or(&Value::Null), 0.0, 1_000_000.0, "odometer")?),
        _ => return Err(Error::value("Unknown setting.")),
    }
    Ok(ev)
}

fn num(v: &Value, lo: f64, hi: f64, what: &str) -> Result<f64> {
    let x = match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
    .filter(|x| x.is_finite())
    .ok_or_else(|| Error::value(format!("The {what} has to be a number.")))?;
    if !(lo..=hi).contains(&x) {
        return Err(Error::value(format!("The {what} should be between {} and {}.", util::fmt_g(lo), util::fmt_g(hi))));
    }
    Ok(x)
}

/// Serve `handler` on the first free port from `port` up.
pub fn start(handler: Handler, bind: &str, port: u16) -> Result<ServerHandle> {
    let mut last = None;
    for p in port..port.saturating_add(10) {
        match zb_httpd::serve(
            (bind, p),
            handler.clone(),
            Options { max_body: MAX_BODY, keep_alive: false, server_name: "0bidii-link".into(), ..Default::default() },
        ) {
            Ok(h) => return Ok(h),
            Err(e) => last = Some(e),
        }
    }
    Err(Error::Io(std::io::Error::other(format!(
        "No free port for Link between {port} and {}: {}",
        port.saturating_add(9),
        last.map(|e| e.to_string()).unwrap_or_default()
    ))))
}

pub fn phone_urls(port: u16, key: &str) -> Vec<String> {
    lan_addresses().into_iter().map(|ip| format!("http://{ip}:{port}/?k={key}")).collect()
}

// ---------------------------------------------------------------------- car box -> relay

/// Car box -> relay. Sends status every minute, picks up settings you changed.
pub struct Pusher {
    pub monitor: Arc<LinkMonitor>,
    pub url: String,
    pub key: String,
    pub every: f64,
    pub halt: Event,
    pub last_ok: Mutex<Option<f64>>,
    pub last_error: Mutex<Option<String>>,
}

impl Pusher {
    pub fn new(monitor: Arc<LinkMonitor>, url: &str, key: &str, every: f64) -> Arc<Self> {
        Arc::new(Pusher {
            monitor,
            url: format!("{}/api/push", url.trim_end_matches('/')),
            key: key.to_string(),
            every,
            halt: Event::new(),
            last_ok: Mutex::new(None),
            last_error: Mutex::new(None),
        })
    }

    pub fn push_once(&self) -> Result<Vec<Value>> {
        let mut status = self.monitor.status();
        status["source"] = json!("car box");
        let resp = ureq::post(&self.url)
            .timeout(Duration::from_secs(15))
            .set("Content-Type", "application/json")
            .set("X-Link-Key", &self.key)
            .send_string(&json!({"status": status}).to_string())
            .map_err(|e| Error::Io(std::io::Error::other(e.to_string())))?;
        let body: Value = resp.into_json().map_err(|e| Error::value(e.to_string()))?;
        let events = body.get("events").and_then(Value::as_array).cloned().unwrap_or_default();
        for ev in &events {
            if let Err(e) = apply_calibration(&self.monitor.store, ev) {
                eprintln!("0bidii: skipped a setting from the relay: {e}");
            }
        }
        if !events.is_empty() {
            self.monitor.kick.set();
        }
        *self.last_ok.lock().unwrap() = Some(unix_now());
        *self.last_error.lock().unwrap() = None;
        Ok(events)
    }

    pub fn start(self: &Arc<Self>) -> JoinHandle<()> {
        let me = self.clone();
        thread::spawn(move || {
            while !me.halt.is_set() {
                if let Err(e) = me.push_once() {
                    eprintln!("0bidii: couldn't reach the relay: {e}");
                    *me.last_error.lock().unwrap() = Some(e.to_string());
                }
                util::wait_secs(&me.halt, me.every);
            }
        })
    }
}

// ---------------------------------------------------------------------- laptop Phone button

/// The laptop app's Phone button: shares Link on this Wi-Fi while it's switched on.
pub struct PhoneShare {
    pub monitor: Arc<LinkMonitor>,
    pub port: u16,
    srv: Mutex<Option<ServerHandle>>,
    error: Mutex<Option<String>>,
}

impl PhoneShare {
    pub fn new(monitor: Arc<LinkMonitor>, port: u16) -> Self {
        PhoneShare { monitor, port, srv: Mutex::new(None), error: Mutex::new(None) }
    }

    fn paths(&self) -> &Paths {
        &self.monitor.session.paths
    }

    pub fn set(&self, on: bool) -> Result<Value> {
        {
            let mut srv = self.srv.lock().unwrap();
            if on && srv.is_none() {
                let key = link_key(self.paths());
                match start(make_handler(key, Some(self.monitor.clone()), None), "0.0.0.0", self.port) {
                    Ok(h) => {
                        *srv = Some(h);
                        *self.error.lock().unwrap() = None;
                    }
                    Err(e) => {
                        *self.error.lock().unwrap() = Some(e.to_string());
                        return Err(e);
                    }
                }
            } else if !on {
                if let Some(mut h) = srv.take() {
                    h.shutdown();
                }
            }
        }
        self.paths().save_config(obj([("link_share", json!(on))]));
        Ok(self.info())
    }

    /// App is quitting: stop serving, but remember the setting for next time.
    pub fn close(&self) {
        if let Some(mut h) = self.srv.lock().unwrap().take() {
            h.shutdown();
        }
    }

    pub fn sharing(&self) -> bool {
        self.srv.lock().unwrap().is_some()
    }

    fn port_now(&self) -> Option<u16> {
        self.srv.lock().unwrap().as_ref().map(|h| h.port())
    }

    pub fn urls(&self) -> Vec<String> {
        match self.port_now() {
            Some(p) => phone_urls(p, &link_key(self.paths())),
            None => vec![],
        }
    }

    pub fn info(&self) -> Value {
        let port = self.port_now();
        json!({
            "sharing": port.is_some(),
            "urls": self.urls(),
            "error": *self.error.lock().unwrap(),
            "local_url": port.map(|p| format!("http://127.0.0.1:{p}/?k={}", link_key(self.paths()))),
            "status": self.monitor.status(),
        })
    }
}
