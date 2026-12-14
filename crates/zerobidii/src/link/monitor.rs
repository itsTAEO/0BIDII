//! Keeps Link's status fresh while 0BIDII is talking to the car.
//!
//! In the laptop app, the dashboard's poller hands every live reading to `feed()` (that's
//! what weights oil wear) and this re-reads fuel/odometer/lights/battery about once a
//! minute. Headless (`0bidii link serve`, the car box), it does its own light sampling.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use super::did_hunt;
use super::reader::SessionReader;
use super::status::read_status;
use super::store::LinkStore;
use crate::error::{Error, Result};
use crate::session::{Session, Values};
use crate::util::{round_int, unix_now, Event};

pub const SAMPLE_KEYS: &[&str] = &["speed_mph", "rpm", "ect_f", "coolant_f", "load_pct"];

/// The JSON the phone gets: last car status + oil life worked out right now.
pub fn compose(store: &LinkStore, source: Option<&str>, now: Option<f64>) -> Value {
    let now = now.unwrap_or_else(unix_now);
    let st_lock = store.lock();
    let mut st: Map<String, Value> = st_lock.last_status.clone().unwrap_or_default();
    st.insert("oil".into(), st_lock.oil.estimate(Some(now)));
    let odo_set = st_lock.tracker.odo_anchor_mi.is_some() || st.get("odometer_source").and_then(Value::as_str) == Some("car");
    st.insert("odometer_set".into(), json!(odo_set));
    st.insert("oil_change_logged".into(), json!(st_lock.oil.changed_at.is_some()));
    st.insert("honda_oil_found".into(), json!(st_lock.recipe.is_some()));
    drop(st_lock);
    if let Some(t) = st.get("time").and_then(Value::as_f64) {
        if t != 0.0 {
            st.insert("age_s".into(), json!(round_int(now - t)));
        }
    }
    if let Some(s) = source {
        st.insert("source".into(), json!(s));
    }
    Value::Object(st)
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) if !s.trim().is_empty() => s.trim().parse().ok(),
        _ => None,
    }
}

/// Things you tell Link from the phone or the terminal. Never touches the car.
pub fn apply_calibration(store: &LinkStore, ev: &Value) -> Result<Value> {
    let kind = ev.get("type").and_then(Value::as_str).unwrap_or("");
    let when = ev.get("when").and_then(Value::as_f64);
    let mut st = store.lock();
    let mut odo = st.tracker.tracked_mi();
    if let Some(o) = st.last_status.as_ref().and_then(|s| s.get("odometer_mi")).and_then(Value::as_f64) {
        odo = Some(o);
    }
    match kind {
        "oil_change" => {
            let at = ev.get("odometer_mi").filter(|v| !v.is_null() && v.as_str() != Some("")).and_then(num);
            st.oil.record_oil_change(at.or(odo), when);
        }
        "dash_oil" => {
            let pct = ev.get("pct").and_then(num).ok_or_else(|| Error::value("The oil life % has to be a number."))?;
            st.oil.update_odometer(odo);
            st.oil.calibrate(pct, when)?;
        }
        "set_odometer" => {
            let mi = ev.get("mi").and_then(num).ok_or_else(|| Error::value("The odometer has to be a number."))?;
            st.tracker.set_odometer(mi)?;
            if let Some(ls) = st.last_status.as_mut() {
                ls.insert("odometer_mi".into(), json!(mi));
                ls.insert("odometer_source".into(), json!("tracked"));
            }
        }
        other => return Err(Error::value(format!("Unknown setting: {}", crate::util::py_repr(other)))),
    }
    store.save(&st);
    Ok(json!({"ok": true, "applied": kind}))
}

pub struct LinkMonitor {
    pub session: Arc<Session>,
    pub store: Arc<LinkStore>,
    pub interval: f64,
    pub sample: bool,
    pub sample_every: f64,
    pub source: String,
    pub halt: Event,
    pub kick: Event,
    last_feed: Mutex<Option<Instant>>,
    pub error: Mutex<Option<String>>,
    /// reads in a row that failed (headless serve reconnects after a few)
    pub fails: AtomicU32,
}

impl LinkMonitor {
    pub fn new(session: Arc<Session>, store: Arc<LinkStore>, source: &str) -> Arc<Self> {
        Self::with_options(session, store, source, 60.0, false, 2.0)
    }

    pub fn with_options(
        session: Arc<Session>,
        store: Arc<LinkStore>,
        source: &str,
        interval: f64,
        sample: bool,
        sample_every: f64,
    ) -> Arc<Self> {
        Arc::new(LinkMonitor {
            session,
            store,
            interval,
            sample,
            sample_every,
            source: source.to_string(),
            halt: Event::new(),
            kick: Event::new(),
            last_feed: Mutex::new(None),
            error: Mutex::new(None),
            fails: AtomicU32::new(0),
        })
    }

    /// Live readings from the dash poller (or our own sampling).
    pub fn feed(&self, values: &Values) {
        let now = Instant::now();
        let dt = {
            let mut lf = self.last_feed.lock().unwrap();
            let dt = lf.map(|t| (now - t).as_secs_f64()).unwrap_or(0.0);
            *lf = Some(now);
            dt
        };
        if values.is_empty() {
            return;
        }
        let get = |k: &str| values.get(k).copied().flatten();
        let coolant = get("ect_f").or_else(|| get("coolant_f"));
        let mut st = self.store.lock();
        st.oil.feed_sample(get("speed_mph"), get("rpm"), coolant, get("load_pct"), dt);
    }

    /// Read the car once (read-only) and update everything.
    pub fn refresh(&self) -> Result<Value> {
        let r = SessionReader::new(&self.session);
        {
            let mut st = self.store.lock();
            let mut status = read_status(&r, &mut st.tracker)?;
            if let Some(recipe) = st.recipe.clone() {
                if let Ok(Some(pct)) = did_hunt::read_with_recipe(&r, &recipe) {
                    st.oil.set_honda_value(pct, None);
                }
            }
            let odo = status.get("odometer_mi").and_then(Value::as_f64);
            st.oil.update_odometer(odo);
            status["vin"] = json!(self.session.vin());
            status["vehicle"] = self.session.vehicle().unwrap_or(Value::Null);
            st.last_status = status.as_object().cloned();
            self.store.save(&st);
        }
        *self.error.lock().unwrap() = None;
        Ok(compose(&self.store, Some(&self.source), None))
    }

    pub fn status(&self) -> Value {
        compose(&self.store, Some(&self.source), None)
    }

    pub fn error(&self) -> Option<String> {
        self.error.lock().unwrap().clone()
    }

    pub fn start(self: &Arc<Self>) -> JoinHandle<()> {
        let me = self.clone();
        thread::Builder::new().name("0bidii-link-monitor".into()).spawn(move || me.run()).expect("spawn link monitor")
    }

    fn run(&self) {
        let mut next_refresh = Instant::now();
        while !self.halt.is_set() {
            if self.session.connected() {
                let now = Instant::now();
                if now >= next_refresh || self.kick.is_set() {
                    self.kick.clear();
                    match self.refresh() {
                        Ok(_) => self.fails.store(0, Ordering::SeqCst),
                        Err(e) => {
                            *self.error.lock().unwrap() = Some(e.to_string());
                            self.fails.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                    next_refresh = Instant::now() + Duration::from_secs_f64(self.interval);
                }
                if self.sample {
                    match self.session.read_keys(SAMPLE_KEYS) {
                        Ok(v) => self.feed(&v),
                        Err(e) => {
                            *self.error.lock().unwrap() = Some(e.to_string());
                            self.fails.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                }
            } else {
                *self.last_feed.lock().unwrap() = None;
            }
            // wake early when kicked
            let wait = if self.sample { self.sample_every } else { 1.0 };
            let end = Instant::now() + Duration::from_secs_f64(wait);
            while Instant::now() < end && !self.halt.is_set() && !self.kick.is_set() {
                self.halt.wait(Duration::from_millis(100));
            }
        }
    }
}
