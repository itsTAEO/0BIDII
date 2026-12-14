//! High-level car session: connect, read values, trouble codes, logging, discovery.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use indexmap::IndexMap;
use serde_json::{json, Map, Value};

use crate::bluetooth::normalize_mac;
use crate::config::Paths;
use crate::elm327::{Elm327, Reply, Transport, WritePermit};
use crate::error::{Error, Result};
use crate::mock::{MockCar, MockTransport};
use crate::pids::{self, by_key, derived, name_of, unit_of, Reading, RequestKey, READINGS};
use crate::serial::{list_serial_ports, open_rfcomm, SerialTransport};
use crate::util::{self, hex_spaced, py_float, round_to, Event};

/// CAN allows up to 6 mode-01 PIDs per request.
pub const MAX_PIDS_PER_REQUEST: usize = 6;

/// Readings by key, in the order they were asked for. `None` = the car didn't answer.
pub type Values = IndexMap<String, Option<f64>>;

/// What's known about the car once connected.
pub struct Conn {
    pub elm: Elm327,
    pub port: String,
    pub mock: bool,
    pub supported: HashSet<u8>,
    pub vin: Option<String>,
    pub batching_ok: bool,
    /// Mode 06 misfire MIDs the car offers (asked once).
    pub misfire_mids: Option<Vec<u8>>,
    unanswered: HashSet<RequestKey>,
    misses: HashMap<RequestKey, u32>,
}

pub struct Session {
    pub paths: Paths,
    conn: Mutex<Option<Conn>>,
    logger: Mutex<Option<Logger>>,
    /// Latest value of every reading and when it arrived (unix seconds). Lets the dash show
    /// what the logger reads instead of asking the car a second time.
    live: Mutex<HashMap<String, (f64, f64)>>,
}

impl Default for Session {
    fn default() -> Self {
        Session::new(Paths::from_env())
    }
}

impl Session {
    pub fn new(paths: Paths) -> Self {
        Session { paths, conn: Mutex::new(None), logger: Mutex::new(None), live: Mutex::new(HashMap::new()) }
    }

    // ------------------------------------------------------------------ connect

    pub fn connected(&self) -> bool {
        self.conn.lock().unwrap().is_some()
    }

    pub fn connect(&self, port: Option<&str>, mock: bool) -> Result<Value> {
        self.disconnect();
        if mock {
            return self.attach_as(Box::new(MockTransport::default()), "mock", true);
        }
        let port = match port.map(str::to_string).filter(|p| !p.is_empty()).or_else(|| crate::env("PORT")) {
            Some(p) => p,
            None => guess_port()?,
        };
        let transport: Box<dyn Transport> = if port.to_lowercase().starts_with("bt:") {
            open_rfcomm(&normalize_mac(&port[3..])?)?
        } else {
            Box::new(SerialTransport::open(&port, 38400)?)
        };
        self.attach_as(transport, &port, false)
    }

    /// Initialize on an already-open transport (used by connect() and tests).
    pub fn attach(&self, transport: Box<dyn Transport>) -> Result<Value> {
        let mock = transport.as_any().is::<MockTransport>();
        let port = transport.port();
        self.attach_as(transport, &port, mock)
    }

    fn attach_as(&self, transport: Box<dyn Transport>, port: &str, mock: bool) -> Result<Value> {
        let mut elm = Elm327::new(transport);
        let init = match elm.initialize() {
            Ok(i) => i,
            Err(e) => {
                elm.close();
                return Err(e);
            }
        };
        // Set up outside the lock so the dash keeps updating while a slow adapter answers.
        let mut c = Conn {
            elm,
            port: port.to_string(),
            mock,
            supported: HashSet::new(),
            vin: None,
            batching_ok: true,
            misfire_mids: None,
            unanswered: HashSet::new(),
            misses: HashMap::new(),
        };
        c.supported = match c.read_supported() {
            Ok(s) => s,
            Err(e) => {
                c.elm.close();
                return Err(e);
            }
        };
        c.vin = c.read_vin();
        let mut info = c.info();
        *self.conn.lock().unwrap() = Some(c);
        let m = info.as_object_mut().unwrap();
        m.insert("adapter".into(), json!(init.adapter));
        m.insert("protocol".into(), json!(init.protocol));
        m.insert("can_id_bits".into(), json!(init.can_id_bits));
        Ok(info)
    }

    pub fn disconnect(&self) {
        self.stop_logging();
        self.live.lock().unwrap().clear();
        let c = self.conn.lock().unwrap().take();
        if let Some(mut c) = c {
            c.elm.close();
        }
    }

    /// Run `f` with the connection, or fail with NotConnected.
    pub fn with_conn<R>(&self, f: impl FnOnce(&mut Conn) -> Result<R>) -> Result<R> {
        let mut g = self.conn.lock().unwrap();
        match g.as_mut() {
            Some(c) => f(c),
            None => Err(Error::NotConnected("Not connected to the car. Connect first.".into())),
        }
    }

    fn peek<R>(&self, f: impl FnOnce(&Conn) -> R) -> Option<R> {
        self.conn.lock().unwrap().as_ref().map(f)
    }

    pub fn port(&self) -> Option<String> {
        self.peek(|c| c.port.clone())
    }
    pub fn is_mock(&self) -> bool {
        self.peek(|c| c.mock).unwrap_or(false)
    }
    pub fn vin(&self) -> Option<String> {
        self.peek(|c| c.vin.clone()).flatten()
    }
    pub fn id_bits(&self) -> Option<u8> {
        self.peek(|c| c.elm.id_bits).flatten()
    }
    pub fn batching_ok(&self) -> bool {
        self.peek(|c| c.batching_ok).unwrap_or(true)
    }

    /// Make / model year / country decoded from the VIN the car reported.
    pub fn vehicle(&self) -> Option<Value> {
        crate::vin::decode(self.vin().as_deref())
    }

    pub fn voltage(&self) -> Option<f64> {
        self.with_conn(|c| Ok(c.elm.voltage())).ok().flatten()
    }

    /// The demo car, when connected to it (tests and the pretend engine switch).
    pub fn mock_car(&self) -> Option<Arc<Mutex<MockCar>>> {
        self.peek(|c| c.elm.t.as_any().downcast_ref::<MockTransport>().map(|t| t.car.clone())).flatten()
    }

    /// Demo car only: switch the pretend engine off (ignition on) or back on.
    pub fn set_demo_engine(&self, off: bool) -> Result<()> {
        match self.mock_car() {
            Some(car) => {
                car.lock().unwrap().engine_off = off;
                Ok(())
            }
            None => Err(Error::NotConnected("Only the demo car has a pretend engine switch.".into())),
        }
    }

    pub fn demo_engine_off(&self) -> Option<bool> {
        self.mock_car().map(|c| c.lock().unwrap().engine_off)
    }

    pub fn info(&self) -> Result<Value> {
        self.with_conn(|c| Ok(c.info()))
    }

    // ------------------------------------------------------------------ requests

    pub fn query(&self, service: u8, data: &[u8], target: &str, timeout: Option<Duration>) -> Result<Vec<Reply>> {
        self.with_conn(|c| c.elm.query(service, data, target, timeout))
    }

    pub fn write(
        &self,
        service: u8,
        data: &[u8],
        target: &str,
        permit: Option<WritePermit>,
        timeout: Option<Duration>,
    ) -> Result<Vec<Reply>> {
        self.with_conn(|c| c.elm.write(service, data, target, permit, timeout))
    }

    // ------------------------------------------------------------------ reading

    pub fn available_keys(&self) -> Vec<String> {
        self.peek(|c| c.available_keys()).unwrap_or_default()
    }

    /// Read a set of values right now. Unknown keys are ignored. None/empty = the defaults.
    pub fn read(&self, keys: Option<&[String]>) -> Result<Values> {
        let v = self.with_conn(|c| c.read(keys))?;
        let fresh: HashMap<String, f64> = v.iter().filter_map(|(k, x)| x.map(|x| (k.clone(), x))).collect();
        self.remember(&fresh);
        Ok(v)
    }

    /// Store values in the live cache.
    pub fn remember(&self, values: &HashMap<String, f64>) {
        let now = util::unix_now();
        let mut live = self.live.lock().unwrap();
        for (k, v) in values {
            live.insert(k.clone(), (*v, now));
        }
    }

    /// Latest cached values no older than `max_age_s` (None = too old or never read).
    pub fn live_values(&self, keys: &[String], max_age_s: f64) -> Values {
        let now = util::unix_now();
        let live = self.live.lock().unwrap();
        keys.iter().map(|k| (k.clone(), live.get(k).filter(|(_, t)| now - t <= max_age_s).map(|(v, _)| *v))).collect()
    }

    /// Is a drive log running right now?
    pub fn logging_active(&self) -> bool {
        self.logger.lock().unwrap().as_ref().is_some_and(|l| l.alive())
    }

    /// Codes, readiness, misfire counters and ECU calibration, read right now.
    pub fn diagnostics(&self) -> Result<Value> {
        self.with_conn(|c| c.diagnostics())
    }

    /// Misfire counters with the rate/threshold assessment. `revs` = engine revolutions this drive, when known.
    pub fn misfires(&self, revs: Option<f64>) -> Result<Value> {
        let cyls = self.with_conn(|c| Ok(c.misfires()))?;
        let Some(cyls) = cyls else { return Ok(json!({"supported": false})) };
        let th = crate::misfire::Thresholds::from_config(&self.paths.load_config());
        let a = crate::misfire::assess(&cyls, revs.unwrap_or(0.0), &th);
        let mut v = crate::misfire::to_json(&cyls, &a);
        v["supported"] = json!(true);
        v["thresholds"] = json!(th);
        Ok(v)
    }

    pub fn read_keys(&self, keys: &[&str]) -> Result<Values> {
        let owned: Vec<String> = keys.iter().map(|s| s.to_string()).collect();
        self.read(Some(&owned))
    }

    pub fn snapshot(&self) -> Result<Value> {
        let values = self.read(None)?;
        let readings: Vec<Value> =
            values.iter().map(|(k, v)| json!({"key": k, "name": name_of(k), "value": v, "unit": unit_of(k)})).collect();
        Ok(json!({"time": util::now_iso_seconds(), "readings": readings}))
    }

    // ------------------------------------------------------------------ codes

    pub fn trouble_codes(&self) -> Result<Value> {
        self.with_conn(|c| c.trouble_codes())
    }

    // ------------------------------------------------------------------ logging

    pub fn start_logging(self: &Arc<Self>, interval_s: f64, keys: Option<Vec<String>>, label: &str) -> Result<Value> {
        if !self.connected() {
            return Err(Error::NotConnected("Not connected to the car. Connect first.".into()));
        }
        let mut g = self.logger.lock().unwrap();
        if let Some(l) = g.as_ref() {
            if l.alive() {
                let st = l.status();
                let mut m = Map::new();
                m.insert("already_logging".into(), json!(true));
                m.extend(st.as_object().unwrap().clone());
                return Ok(Value::Object(m));
            }
        }
        let logger = Logger::start(self.clone(), interval_s.max(0.1), keys, label)?;
        thread::sleep(Duration::from_millis(50));
        let st = logger.status();
        *g = Some(logger);
        Ok(st)
    }

    pub fn stop_logging(&self) -> Option<Value> {
        let mut g = self.logger.lock().unwrap();
        let l = g.as_mut()?;
        l.stop();
        Some(l.status())
    }

    pub fn logging_status(&self) -> Option<Value> {
        self.logger.lock().unwrap().as_ref().map(|l| l.status())
    }

    // ------------------------------------------------------------------ discovery

    /// Probe the forum readings and scan a range of mode-22 IDs. Read-only.
    pub fn discover(&self, did_start: u16, did_end: u16) -> Result<Value> {
        let dir = self.paths.discovery();
        self.with_conn(|c| c.discover(did_start, did_end, &dir))
    }
}

fn guess_port() -> Result<String> {
    let ports = list_serial_ports();
    if let Some(p) = ports.iter().find(|p| p.likely_obd_adapter) {
        return Ok(p.device.clone());
    }
    let names =
        if ports.is_empty() { "none found".to_string() } else { ports.iter().map(|p| p.device.as_str()).collect::<Vec<_>>().join(", ") };
    Err(Error::adapter(format!(
        "Couldn't figure out which port is the adapter. Pair the Veepeak in your computer's Bluetooth settings, then pass the port explicitly. Ports seen: {names}"
    )))
}

/// Walk a mode-01 multi-PID reply ("41 0C xx xx 0D xx ..."), already ISO-TP reassembled.
/// Each PID's length comes from the table. Stops at padding or a PID it didn't ask for and
/// keeps what it parsed so far. None if the payload isn't a mode-01 reply at all.
pub fn parse_multi_pid(payload: &[u8], chunk: &[&'static Reading]) -> Option<HashMap<RequestKey, Vec<u8>>> {
    if payload.first() != Some(&0x41) {
        return None;
    }
    let mut out = HashMap::new();
    let mut i = 1;
    while i < payload.len() {
        let pid = payload[i];
        let Some(r) = chunk.iter().find(|x| x.pid[0] == pid) else { break };
        let n = r.length.unwrap_or(0);
        if n == 0 || i + 1 + n > payload.len() {
            break; // unsized or cut short: don't guess
        }
        out.insert(r.request(), payload[i + 1..i + 1 + n].to_vec());
        i += 1 + n;
    }
    Some(out)
}

impl Conn {
    pub fn info(&mut self) -> Value {
        let battery = self.elm.voltage();
        let mut sup: Vec<u8> = self.supported.iter().copied().collect();
        sup.sort();
        json!({
            "port": self.port,
            "mock": self.mock,
            "adapter": self.elm.version,
            "protocol": self.elm.protocol,
            "vin": self.vin,
            "vehicle": crate::vin::decode(self.vin.as_deref()),
            "battery_v": battery,
            "supported_standard_pids": sup.iter().map(|p| format!("01{p:02X}")).collect::<Vec<_>>(),
            "available_readings": self.available_keys(),
        })
    }

    fn read_supported(&mut self) -> Result<HashSet<u8>> {
        let mut found = HashSet::new();
        let mut base: u32 = 0x00;
        while base <= 0xA0 {
            let replies: Vec<Reply> = self.elm.query(0x01, &[base as u8], "ecm", None)?.into_iter().filter(|r| r.positive()).collect();
            let Some(first) = replies.first() else { break };
            if first.payload.len() < 6 {
                break;
            }
            let bits = u32::from_be_bytes([first.payload[2], first.payload[3], first.payload[4], first.payload[5]]);
            for i in 0..32 {
                if bits & (1 << (31 - i)) != 0 && base + i < 0xFF {
                    found.insert((base + i + 1) as u8);
                }
            }
            if bits & 1 == 0 {
                break; // "next range supported" bit
            }
            base += 0x20;
        }
        Ok(found)
    }

    fn read_vin(&mut self) -> Option<String> {
        let replies = self.elm.query(0x09, &[0x02], "ecm", Some(Duration::from_secs(3))).ok()?;
        for r in replies {
            if r.positive() && r.payload.len() >= 20 {
                let text: String = r.payload[3..].iter().filter(|b| b.is_ascii()).map(|&b| b as char).collect();
                return Some(text.trim_matches(|c| c == '\0' || c == ' ').to_string());
            }
        }
        None
    }

    pub fn available_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = Vec::new();
        for r in READINGS {
            if r.service == 0x01 && !self.supported.contains(&r.pid[0]) && r.is_standard() {
                continue; // standard PID the car says it doesn't support
            }
            if self.unanswered.contains(&r.request()) {
                continue;
            }
            keys.push(r.key.to_string());
        }
        for d in pids::DERIVED {
            if d.needs.iter().all(|n| keys.iter().any(|k| k == n)) {
                keys.push(d.key.to_string());
            }
        }
        keys
    }

    pub fn read(&mut self, keys: Option<&[String]>) -> Result<Values> {
        let avail: HashSet<String> = self.available_keys().into_iter().collect();
        let wanted: Vec<String> = match keys {
            Some(k) if !k.is_empty() => k.to_vec(),
            _ => pids::default_with_derived(),
        };
        let requested: Vec<String> = wanted.into_iter().filter(|k| avail.contains(k)).collect();
        let mut needed: Vec<String> = requested.iter().filter(|k| by_key(k).is_some()).cloned().collect();
        for k in &requested {
            if let Some(d) = derived(k) {
                for n in d.needs {
                    if !needed.iter().any(|x| x == n) {
                        needed.push(n.to_string());
                    }
                }
            }
        }
        let readings: Vec<&'static Reading> = needed.iter().filter_map(|k| by_key(k)).collect();
        let raw = self.fetch(&readings)?;
        let mut values: HashMap<String, Option<f64>> = HashMap::new();
        for r in &readings {
            let v = raw.get(&r.request()).and_then(|d| d.as_ref()).and_then(|d| (r.decode)(d));
            values.insert(r.key.to_string(), v);
        }
        for k in &requested {
            if let Some(d) = derived(k) {
                let ok = d.needs.iter().all(|n| values.get(*n).copied().flatten().is_some());
                let v = if ok { Some((d.calc)(&|n: &str| values[n].unwrap())) } else { None };
                values.insert(k.clone(), v);
            }
        }
        Ok(requested.iter().map(|k| (k.clone(), values.get(k).copied().flatten())).collect())
    }

    /// Request each distinct PID once, batching mode-01 PIDs where possible.
    fn fetch(&mut self, readings: &[&'static Reading]) -> Result<HashMap<RequestKey, Option<Vec<u8>>>> {
        let mut unique: Vec<&'static Reading> = Vec::new();
        for r in readings {
            if !unique.iter().any(|u| u.request() == r.request()) {
                unique.push(r);
            }
        }
        let mut out: HashMap<RequestKey, Option<Vec<u8>>> = HashMap::new();
        let mut batchable: Vec<&'static Reading> =
            unique.iter().copied().filter(|r| r.service == 0x01 && r.length.is_some() && r.target == "ecm").collect();
        // Forum PIDs (67/68) go last in a request: if a car sizes one differently, only it is lost.
        batchable.sort_by_key(|r| !r.is_standard());
        let mut singles: Vec<&'static Reading> = unique.iter().copied().filter(|r| !batchable.iter().any(|b| b.key == r.key)).collect();

        if self.batching_ok && !batchable.is_empty() {
            let mut i = 0;
            while i < batchable.len() {
                let chunk = &batchable[i..(i + MAX_PIDS_PER_REQUEST).min(batchable.len())];
                let parsed = self.batch(chunk)?;
                // Only PIDs the car lists as supported count as proof: a forum PID it simply
                // doesn't have must not switch batching off for good.
                let listed: Vec<RequestKey> =
                    chunk.iter().filter(|r| r.is_standard() && self.supported.contains(&r.pid[0])).map(|r| r.request()).collect();
                let bad = match &parsed {
                    None => true,
                    Some(p) => listed.len() > 1 && listed.iter().filter(|k| p.contains_key(*k)).count() <= 1,
                };
                if bad {
                    // Car doesn't like several PIDs per request: go one at a time from now on.
                    self.batching_ok = false;
                    let got = parsed.unwrap_or_default();
                    for r in &batchable[i..] {
                        if !got.contains_key(&r.request()) {
                            singles.push(r);
                        }
                    }
                    for (k, v) in got {
                        out.insert(k, Some(v));
                    }
                    break;
                }
                let parsed = parsed.unwrap();
                for r in chunk {
                    if !parsed.contains_key(&r.request()) {
                        singles.push(r);
                    }
                }
                for (k, v) in parsed {
                    out.insert(k, Some(v));
                }
                i += MAX_PIDS_PER_REQUEST;
            }
        } else {
            singles.extend(batchable);
        }
        for r in singles {
            let v = self.single(r);
            out.insert(r.request(), v);
        }
        Ok(out)
    }

    fn batch(&mut self, chunk: &[&'static Reading]) -> Result<Option<HashMap<RequestKey, Vec<u8>>>> {
        let pids: Vec<u8> = chunk.iter().map(|x| x.pid[0]).collect();
        let replies: Vec<Reply> = self.elm.query(0x01, &pids, "ecm", None)?.into_iter().filter(|r| r.positive()).collect();
        if replies.is_empty() {
            return Ok(None);
        }
        let mut out = HashMap::new();
        let mut any_mode01 = false;
        // On the functional address several modules can answer; each sends the PIDs it has.
        // The engine computer is asked first, so its values win.
        for rep in &replies {
            match parse_multi_pid(&rep.payload, chunk) {
                Some(got) => {
                    any_mode01 = true;
                    for (k, v) in got {
                        out.entry(k).or_insert(v);
                    }
                }
                None => continue,
            }
        }
        Ok(if any_mode01 { Some(out) } else { None })
    }

    fn single(&mut self, r: &Reading) -> Option<Vec<u8>> {
        let replies = match self.elm.query(r.service, r.pid, r.target, Some(Duration::from_millis(1500))) {
            Ok(x) => x,
            Err(Error::Adapter(_)) => return None,
            Err(_) => return None,
        };
        for rep in &replies {
            let p = &rep.payload;
            let n = r.pid.len();
            if rep.positive() && p[0] == r.service + 0x40 && p.len() > n && &p[1..1 + n] == r.pid {
                self.misses.remove(&r.request());
                return Some(p[1 + n..].to_vec());
            }
        }
        // Stop asking for things the car keeps ignoring (saves time when logging).
        let m = self.misses.entry(r.request()).or_insert(0);
        *m += 1;
        if *m >= 3 {
            self.unanswered.insert(r.request());
        }
        None
    }

    pub fn trouble_codes(&mut self) -> Result<Value> {
        let mut result = Map::new();
        for (label, service) in [("stored", 0x03u8), ("pending", 0x07), ("permanent", 0x0A)] {
            let mut codes = Vec::new();
            for rep in self.elm.query(service, &[], "functional", Some(Duration::from_secs(3)))? {
                if !rep.positive() {
                    continue;
                }
                let body = if rep.payload.len() > 2 { &rep.payload[2..] } else { &[][..] }; // skip SID + count (CAN)
                let mut j = 0;
                while j + 1 < body.len() {
                    if !(body[j] == 0 && body[j + 1] == 0) {
                        codes.push(json!({"code": pids::decode_dtc(body[j], body[j + 1]), "module": rep.module}));
                    }
                    j += 2;
                }
            }
            result.insert(label.into(), Value::Array(codes));
        }
        result.insert(
            "mil_note".into(),
            json!("To clear codes, use Service in the 0BIDII window or `0bidii clear-codes` in a terminal (engine off, ignition on). Claude can read codes but can't clear them."),
        );
        Ok(Value::Object(result))
    }

    fn discover(&mut self, mut did_start: u16, mut did_end: u16, dir: &Path) -> Result<Value> {
        if did_end < did_start {
            std::mem::swap(&mut did_start, &mut did_end);
        }
        let did_end = did_end.min(did_start.saturating_add(511)); // keep each scan short

        let mut forum = Vec::new();
        for r in READINGS.iter().filter(|r| !r.is_standard()) {
            self.unanswered.remove(&r.request());
            let data = self.single(r);
            let decoded = data.as_ref().and_then(|d| (r.decode)(d));
            forum.push(json!({
                "key": r.key,
                "request": r.request_hex(),
                "answered": data.is_some(),
                "raw": data.as_ref().map(|d| hex_spaced(d)),
                "value": decoded,
                "unit": r.unit,
                "confirmed_on_11th_gen": r.confirmed,
            }));
        }

        let mut found = Vec::new();
        for did in did_start..=did_end {
            let req = did.to_be_bytes();
            let Ok(replies) = self.elm.query(0x22, &req, "ecm", Some(Duration::from_millis(600))) else { continue };
            for rep in replies {
                if rep.positive() && rep.payload.len() >= 3 && rep.payload[..3] == [0x62, req[0], req[1]] {
                    found.push(json!({"did": format!("{did:04X}"), "raw": hex_spaced(&rep.payload[3..])}));
                }
            }
        }

        let mut result = json!({
            "time": util::now_iso_seconds(),
            "vin": self.vin,
            "forum_readings": forum,
            "mode22_scan": {"range": format!("{did_start:04X}-{did_end:04X}"), "answered": found},
            "battery_v": self.elm.voltage(),
        });
        fs::create_dir_all(dir)?;
        let path = dir.join(format!("discovery_{}.json", util::file_stamp()));
        fs::write(&path, serde_json::to_string_pretty(&result)?)?;
        result["saved_to"] = json!(path.to_string_lossy());
        Ok(result)
    }
}

// ---------------------------------------------------------------------- logger
//
// Log format (one row per request, see docs/data-collection.md):
//
//   timestamp, elapsed_s, tier, pull, <every reading>, <derived>, events, <misfire columns>
//
// Each row is ONE request to the car. Only the values that request returned are filled in;
// everything else in the row is blank. Nothing is carried forward, so there is no stale value
// to misread and every value in a row is from the same moment (lambda with its target, timing
// with MAP and RPM). Derived columns are only filled when all their inputs are in the row,
// with two documented exceptions: boost uses the latest barometer reading (read once before
// the first row, then every slow cycle), and MPG uses the speed from the same polling cycle
// (under a second old). Misfire rows (tier "misfire") carry per-cylinder counts at each
// Mode 06 read.

#[derive(Default)]
struct LogCounters {
    rows: u64,
    errors: u64,
    last_error: Option<String>,
    requests: IndexMap<String, u64>,
    pulls: u32,
    summary_file: Option<String>,
    summary: Option<Value>,
}

/// Derived columns written after the readings.
pub const LOG_DERIVED: &[(&str, &str)] = &[
    ("boost_psi", "psi"),
    ("total_trim_pct", "%"),
    ("lambda_err", "lambda"),
    ("gear", "-"),
    ("mpg", "mpg"),
    ("fuel_level_smooth_pct", "%"),
];

/// Misfire cylinders logged (the Civic has 4).
pub const LOG_CYLINDERS: usize = 4;

/// Column names of a tiered drive log for the given readings.
pub fn log_columns(readings: &[String]) -> Vec<String> {
    let mut cols: Vec<String> = ["timestamp", "elapsed_s", "tier", "pull"].iter().map(|s| s.to_string()).collect();
    cols.extend(readings.iter().map(|k| format!("{k} ({})", unit_of(k))));
    cols.extend(LOG_DERIVED.iter().map(|(k, u)| format!("{k} ({u})")));
    cols.push("events".into());
    for i in 1..=LOG_CYLINDERS {
        cols.push(format!("misfire_cyl{i}"));
    }
    cols.extend(["misfire_total", "misfire_per_1k_revs", "misfire_units"].iter().map(|s| s.to_string()));
    cols
}

pub struct Logger {
    /// Where the log is: named for when recording started, renamed to when it finished.
    path: Arc<Mutex<PathBuf>>,
    started: f64,
    mode: &'static str,
    counters: Arc<Mutex<LogCounters>>,
    alive: Arc<AtomicBool>,
    halt: Arc<Event>,
    handle: Option<JoinHandle<()>>,
}

/// Everything one logging thread keeps between requests.
struct Run {
    session: Arc<Session>,
    started: f64,
    fh: fs::File,
    index: HashMap<String, usize>,
    width: usize,
    counters: Arc<Mutex<LogCounters>>,
    stats: crate::trip::TripStats,
    dcfg: crate::derive::DeriveConfig,
    mth: crate::misfire::Thresholds,
    revs: crate::misfire::RevCounter,
    fuel: crate::derive::RollingMedian,
    baro: Option<f64>,
    cold: Option<bool>,
    warm: bool,
    last_speed: Option<(f64, f64)>,
    last_lambda_cmd: Option<(f64, f64)>,
}

impl Run {
    fn t(&self) -> f64 {
        util::unix_now() - self.started
    }

    fn write(&mut self, t: f64, tier: crate::poller::Tier, pull: bool, cells: &[(String, String)]) {
        let mut row = vec![String::new(); self.width];
        row[0] = util::now_iso_millis();
        row[1] = py_float(round_to(t, 3));
        row[2] = tier.name().into();
        row[3] = if pull { "1".into() } else { "0".into() };
        for (k, v) in cells {
            if let Some(&i) = self.index.get(k) {
                row[i] = v.clone();
            }
        }
        let _ = writeln!(self.fh, "{}", csv_row(&row));
        let _ = self.fh.flush();
        let mut c = self.counters.lock().unwrap();
        c.rows += 1;
        *c.requests.entry(tier.name().into()).or_default() += 1;
    }

    fn fail(&self, e: &Error) {
        let mut c = self.counters.lock().unwrap();
        c.errors += 1;
        c.last_error = Some(e.to_string());
    }

    /// One request's values -> derived values, events, a log row and the trip stats.
    fn record(&mut self, tier: crate::poller::Tier, vals: &Values, t: f64) -> HashMap<String, f64> {
        use crate::derive;
        let v: HashMap<String, f64> = vals.iter().filter_map(|(k, x)| x.map(|x| (k.clone(), x))).collect();
        let g = |v: &HashMap<String, f64>, k: &str| v.get(k).copied();
        if let Some(b) = g(&v, "baro_kpa") {
            self.baro = Some(b);
            self.stats.baro_kpa = Some(b);
        }
        if let Some(r) = g(&v, "rpm") {
            self.revs.add(t, r);
        }
        if let Some(c) = g(&v, "ect_f").or(g(&v, "coolant_f")) {
            if self.cold.is_none() {
                self.cold = Some(c < self.dcfg.cold_start_f);
                self.stats.cold_start = self.cold;
            }
            if c >= self.dcfg.cold_start_f {
                self.warm = true;
            }
        }
        if let Some(s) = g(&v, "speed_mph") {
            self.last_speed = Some((t, s));
        }
        if let Some(l) = g(&v, "lambda_cmd") {
            self.last_lambda_cmd = Some((t, l));
        }
        let mut d: HashMap<String, f64> = HashMap::new();
        if let (Some(m), Some(b)) = (g(&v, "map_kpa"), self.baro) {
            d.insert("boost_psi".into(), round_to((m - b) * pids::KPA_TO_PSI, 1));
        }
        if let (Some(a), Some(b)) = (g(&v, "stft_pct"), g(&v, "ltft_pct")) {
            d.insert("total_trim_pct".into(), round_to(a + b, 1));
        }
        if let (Some(o), Some(c)) = (g(&v, "o2_lambda").or(g(&v, "o2_lambda_wb")), g(&v, "lambda_cmd")) {
            d.insert("lambda_err".into(), round_to(o - c, 3));
        }
        if let (Some(r), Some(s)) = (g(&v, "rpm"), g(&v, "speed_mph")) {
            if let Some(gear) = derive::gear(r, s, &self.dcfg) {
                d.insert("gear".into(), gear as f64);
            }
        }
        let fresh = |x: Option<(f64, f64)>| x.filter(|(t0, _)| t - t0 <= 1.0).map(|(_, v)| v);
        if g(&v, "fuel_rate_lph").is_some() || g(&v, "maf_gs").is_some() {
            let lph = derive::fuel_lph(g(&v, "fuel_rate_lph"), g(&v, "maf_gs"), fresh(self.last_lambda_cmd));
            if let Some(mpg) = fresh(self.last_speed).and_then(|s| derive::mpg(s, lph)) {
                d.insert("mpg".into(), mpg);
            }
        }
        if let Some(f) = g(&v, "fuel_level_pct") {
            d.insert("fuel_level_smooth_pct".into(), self.fuel.push(f));
        }
        let mut ev = derive::events(&v, &self.dcfg);
        let mut watched: Vec<&str> = Vec::new();
        if v.contains_key("rpm") && (v.contains_key("lambda_cmd") || v.contains_key("o2_lambda") || v.contains_key("o2_lambda_wb")) {
            watched.push("fuel_cut");
        }
        if v.contains_key("pedal_pct") || v.contains_key("throttle_pct") {
            watched.push("wot");
        }
        if self.cold == Some(true) && !self.warm {
            ev.push("cold_start");
        }
        self.stats.events_at(t, &ev, &watched);
        let pull = tier == crate::poller::Tier::Pull;
        let mut cells: Vec<(String, String)> = Vec::new();
        for (k, x) in v.iter().chain(d.iter()) {
            let unit = LOG_DERIVED.iter().find(|(dk, _)| dk == k).map(|(_, u)| *u).unwrap_or_else(|| unit_of(k));
            cells.push((format!("{k} ({unit})"), py_float(*x)));
        }
        cells.push(("events".into(), ev.join(";")));
        self.write(t, tier, pull, &cells);
        let mut all = v.clone();
        all.extend(d);
        self.stats.add(t, tier, &all);
        self.session.remember(&all);
        v
    }

    fn misfire_read(&mut self) {
        let cyls = match self.session.with_conn(|c| Ok(c.misfires())) {
            Ok(Some(c)) => c,
            Ok(None) => return,
            Err(e) => return self.fail(&e),
        };
        let a = crate::misfire::assess(&cyls, self.revs.revs, &self.mth);
        let t = self.t();
        let cells = crate::misfire::csv_cells(&cyls, &a, LOG_CYLINDERS);
        self.write(t, crate::poller::Tier::Misfire, false, &cells);
        self.stats.misfire = Some((cyls, a));
    }
}

impl Logger {
    fn start(session: Arc<Session>, interval: f64, keys: Option<Vec<String>>, label: &str) -> Result<Logger> {
        use crate::poller::{PollConfig, Scheduler, Step, Tier};
        let mut safe: String = label.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).take(40).collect();
        if safe.is_empty() {
            safe = "drive".into();
        }
        let dir = session.paths.logs();
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{}_{safe}.csv", util::file_stamp()));
        let mut fh = fs::File::create(&path)?;
        let cfg = session.paths.load_config();
        let available = session.available_keys();
        let custom = keys.as_ref().is_some_and(|k| !k.is_empty());
        let poll = match &keys {
            Some(k) if !k.is_empty() => PollConfig::custom(k, interval),
            _ => PollConfig::from_config(&cfg),
        }
        .resolve(&available);
        let readings: Vec<String> = poll.all_keys().into_iter().filter(|k| by_key(k).is_some()).collect();
        let cols = log_columns(&readings);
        writeln!(fh, "{}", csv_row(&cols))?;
        let index: HashMap<String, usize> = cols.iter().enumerate().map(|(i, c)| (c.clone(), i)).collect();
        let counters = Arc::new(Mutex::new(LogCounters::default()));
        let alive = Arc::new(AtomicBool::new(true));
        let halt = Arc::new(Event::new());
        let started = util::unix_now();
        let dcfg = crate::derive::DeriveConfig::from_config(&cfg);
        let mut run = Run {
            session: session.clone(),
            started,
            fh,
            width: cols.len(),
            index,
            counters: counters.clone(),
            stats: crate::trip::TripStats::new(&safe, &util::now_iso_seconds()),
            mth: crate::misfire::Thresholds::from_config(&cfg),
            revs: Default::default(),
            fuel: crate::derive::RollingMedian::new(dcfg.fuel_median_window),
            dcfg,
            baro: None,
            cold: None,
            warm: false,
            last_speed: None,
            last_lambda_cmd: None,
        };
        let (a2, h2) = (alive.clone(), halt.clone());
        let log_path = path.clone();
        let shared_path = Arc::new(Mutex::new(path));
        let path2 = shared_path.clone();
        let label = safe.clone();
        let tiered = !custom;
        let handle = thread::Builder::new().name("0bidii-logger".into()).spawn(move || {
            let mut sched = Scheduler::new(poll);
            if tiered {
                // Trip start: codes, readiness, misfire counters, ECU calibration.
                run.stats.diag_start = run.session.with_conn(|c| c.diagnostics()).ok();
                // Barometer first, so boost is right from the very first row.
                if available.iter().any(|k| k == "baro_kpa") {
                    if let Ok(v) = run.session.read_keys(&["baro_kpa"]) {
                        let t = run.t();
                        run.record(Tier::Startup, &v, t);
                    }
                }
            }
            while !h2.is_set() {
                let now = run.t();
                let wait = sched.wait_s(now);
                if wait > 0.0 {
                    util::wait_secs(&h2, wait);
                    continue;
                }
                let mut did_any = false;
                for step in sched.plan(now) {
                    if h2.is_set() {
                        break;
                    }
                    match step {
                        Step::Read { tier, keys } => {
                            match run.session.read(Some(&keys)) {
                                Ok(v) => {
                                    did_any = true;
                                    let t = run.t();
                                    let fresh = run.record(tier, &v, t);
                                    if sched.observe(&fresh, t) {
                                        run.counters.lock().unwrap().pulls = sched.pulls;
                                        break; // pull starts now: re-plan
                                    }
                                }
                                Err(e) => run.fail(&e),
                            }
                        }
                        Step::Misfire => run.misfire_read(),
                    }
                }
                if !did_any {
                    let give_up = {
                        let c = run.counters.lock().unwrap();
                        c.errors > 20 && c.rows == 0
                    };
                    if give_up {
                        break;
                    }
                    if run.counters.lock().unwrap().errors > 0 {
                        h2.wait(Duration::from_millis(500));
                    }
                }
            }
            if tiered && run.session.connected() {
                run.misfire_read();
                run.stats.diag_end = run.session.with_conn(|c| c.diagnostics()).ok();
            }
            run.stats.duration_s = run.t();
            let summary = run.stats.summary();
            // Name the finished log for when the drive ended (close it first so the rename is
            // clean everywhere). If the rename fails the log keeps its start-time name.
            drop(run.fh);
            let finished = finished_log_path(&log_path, &label);
            let log_path = if finished != log_path && fs::rename(&log_path, &finished).is_ok() { finished } else { log_path };
            *path2.lock().unwrap() = log_path.clone();
            let saved = crate::trip::save(&crate::trip::trips_dir(&run.session.paths.root), &log_path, &summary);
            {
                let mut c = run.counters.lock().unwrap();
                c.summary_file = saved.ok().map(|p| p.to_string_lossy().to_string());
                c.summary = Some(summary);
            }
            a2.store(false, Ordering::SeqCst);
        })?;
        Ok(Logger {
            path: shared_path,
            started,
            mode: if custom { "custom" } else { "tiered" },
            counters,
            alive,
            halt,
            handle: Some(handle),
        })
    }

    pub fn alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    fn stop(&mut self) {
        self.halt.set();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }

    pub fn status(&self) -> Value {
        let c = self.counters.lock().unwrap();
        json!({
            "logging": self.alive(),
            "file": self.path.lock().unwrap().to_string_lossy(),
            "mode": self.mode,
            "rows": c.rows,
            "requests_by_tier": c.requests,
            "pulls": c.pulls,
            "seconds": round_to(util::unix_now() - self.started, 1),
            "errors": c.errors,
            "last_error": c.last_error,
            "summary_file": c.summary_file,
        })
    }
}

/// `<finish stamp>_<label>.csv` next to the running log, with `-2`, `-3`… if that name is taken.
/// Same stamp format as the start-time name, so logs still sort by name.
fn finished_log_path(running: &Path, label: &str) -> PathBuf {
    let dir = running.parent().map(Path::to_path_buf).unwrap_or_default();
    let stamp = util::file_stamp();
    let mut p = dir.join(format!("{stamp}_{label}.csv"));
    let mut n = 2;
    while p.exists() && p != running {
        p = dir.join(format!("{stamp}_{label}-{n}.csv"));
        n += 1;
    }
    p
}

fn csv_row(cells: &[String]) -> String {
    cells
        .iter()
        .map(|c| if c.contains([',', '"', '\n', '\r']) { format!("\"{}\"", c.replace('"', "\"\"")) } else { c.clone() })
        .collect::<Vec<_>>()
        .join(",")
}

// ---------------------------------------------------------------------- analysis

pub fn latest_log(logs: &Path) -> Option<PathBuf> {
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(logs)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "csv"))
        .filter_map(|p| Some((fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    files.sort();
    files.pop().map(|(_, p)| p)
}

/// Min/avg/max per column plus a few plain-English flags.
pub fn summarize_log(path: Option<&Path>, logs_dir: &Path) -> Result<Value> {
    let p = match path {
        Some(p) => p.to_path_buf(),
        None => latest_log(logs_dir).ok_or_else(|| Error::NotFound("No log file found. Record a drive first.".into()))?,
    };
    if !p.exists() {
        return Err(Error::NotFound("No log file found. Record a drive first.".into()));
    }
    let mut rdr = csv::ReaderBuilder::new().flexible(true).from_path(&p).map_err(|e| Error::value(e.to_string()))?;
    let headers: Vec<String> = rdr.headers().map_err(|e| Error::value(e.to_string()))?.iter().map(str::to_string).collect();
    let rows: Vec<csv::StringRecord> = rdr.records().filter_map(|r| r.ok()).collect();
    if rows.is_empty() {
        return Ok(json!({"file": p.to_string_lossy(), "rows": 0}));
    }
    let mut stats: IndexMap<String, Value> = IndexMap::new();
    let mut numbers: IndexMap<String, (f64, f64, f64, f64, usize)> = IndexMap::new();
    for (ci, col) in headers.iter().enumerate() {
        if col == "timestamp" {
            continue;
        }
        let nums: Vec<f64> = rows.iter().filter_map(|r| r.get(ci)?.trim().parse::<f64>().ok()).filter(|v| v.is_finite()).collect();
        if nums.is_empty() {
            continue;
        }
        let min = nums.iter().cloned().fold(f64::INFINITY, f64::min);
        let max = nums.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        let avg = nums.iter().sum::<f64>() / nums.len() as f64;
        let last = *nums.last().unwrap();
        numbers.insert(col.clone(), (round_to(min, 2), round_to(avg, 2), round_to(max, 2), round_to(last, 2), nums.len()));
        stats.insert(col.clone(), json!({"min": round_to(min, 2), "avg": round_to(avg, 2), "max": round_to(max, 2), "last": round_to(last, 2), "samples": nums.len()}));
    }
    let col = |prefix: &str| numbers.iter().find(|(k, _)| k.starts_with(&format!("{prefix} "))).map(|(_, v)| *v);
    let elapsed_idx = headers.iter().position(|h| h == "elapsed_s");
    let last_elapsed = elapsed_idx.and_then(|i| rows.last()?.get(i)?.parse::<f64>().ok()).unwrap_or(0.0);

    let mut flags: Vec<String> = Vec::new();
    if let Some((_, avg, ..)) = col("ltft_pct") {
        if avg.abs() > 8.0 {
            flags.push(format!("Long-term fuel trim averages {}% (beyond ±8% is worth a look: vacuum leak or fueling).", py_float(avg)));
        }
    }
    if let Some((min, _, max, ..)) = col("stft_pct") {
        if max > 20.0 || min < -20.0 {
            flags.push("Short-term fuel trim swung past ±20% at some point.".into());
        }
    }
    let ect = col("ect_f").or_else(|| col("coolant_f"));
    if let Some((_, _, max, ..)) = ect {
        if max > 230.0 {
            flags.push(format!("Coolant peaked at {}F (running hot).", py_float(max)));
        }
        if max < 160.0 && last_elapsed > 900.0 {
            flags.push("Coolant never got past 160F in 15+ minutes (thermostat?).".into());
        }
    }
    if let Some((min, ..)) = col("module_v") {
        if min < 12.0 {
            flags.push(format!("System voltage dipped to {}V while running (charging/battery).", py_float(min)));
        }
    }
    if let Some((_, _, max, ..)) = col("knock_control") {
        if max >= 2.9 {
            flags.push("Knock control pinned near max – that PID is probably wrong for this car, ignore it.".into());
        }
    }
    let boost = col("boost_psi").map(|v| v.2);
    if flags.is_empty() {
        flags.push("Nothing obviously off in the basics.".into());
    }
    Ok(json!({
        "file": p.to_string_lossy(),
        "rows": rows.len(),
        "duration_s": last_elapsed,
        "peak_boost_psi": boost,
        "stats": stats,
        "flags": flags,
    }))
}
