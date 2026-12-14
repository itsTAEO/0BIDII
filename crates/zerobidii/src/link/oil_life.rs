//! Oil-life estimate, Maintenance Minder style.
//!
//! Honda's real oil-life number is computed by the engine computer from how the car is
//! driven (revs, temperatures, short trips) and isn't a standard OBD value. Until
//! did_hunt finds where it lives, this estimates it:
//!
//! ```text
//! oil life = 100 % - the larger of
//!     effective miles x learned wear rate      (driving)
//!     days since change / 365 x 100 %          (Honda's one-year limit)
//! ```
//!
//! "Effective miles" are odometer miles weighted by how hard they were on the oil:
//!
//! - Miles driven while 0BIDII was reading the car get a weight from live data: cold
//!   engine (short trips, fuel dilution on turbo engines), very hot, high load, idling.
//! - Miles driven with nothing connected get the average weight seen so far.
//!
//! The wear rate starts at 100 % per 7,500 miles and is learned from your dash: each
//! time you type in what the Maintenance Minder shows, the rate is refit to all your
//! readings since the last change. What it learns carries over to the next change.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::error::{Error, Result};
use crate::util::{round_int, round_to, unix_now};

pub const DAY: f64 = 86400.0;
/// % per effective mile
pub const DEFAULT_RATE: f64 = 100.0 / 7500.0;
pub const RATE_MIN: f64 = 100.0 / 15000.0;
pub const RATE_MAX: f64 = 100.0 / 3000.0;
/// too early after a change to learn much
pub const MIN_CAL_MILES: f64 = 250.0;
/// an hour of idling wears oil about like 30 easy miles
pub const IDLE_MILES_PER_HOUR: f64 = 30.0;

/// Honda's Maintenance Minder thresholds
pub const DUE_SOON: f64 = 15.0;
pub const DUE_NOW: f64 = 5.0;

/// How hard a stretch of driving is on the oil. 1.0 = easy, warm cruising.
pub fn severity(_speed_mph: f64, rpm: f64, coolant_f: Option<f64>, load_pct: Option<f64>) -> f64 {
    let mut w: f64 = 1.0;
    if let Some(c) = coolant_f {
        if c < 140.0 {
            w = w.max(1.8); // cold: condensation and fuel dilution
        } else if c < 175.0 {
            w = w.max(1.3);
        } else if c > 230.0 {
            w = w.max(1.4);
        }
    }
    if rpm > 4500.0 || load_pct.is_some_and(|l| l > 80.0) {
        w = w.max(1.5);
    }
    w
}

pub fn status_for(pct: Option<f64>) -> (&'static str, &'static str) {
    match pct {
        None => ("unknown", "Log your last oil change to start tracking"),
        Some(p) if p <= 0.0 => ("past_due", "Oil change past due"),
        Some(p) if p <= DUE_NOW => ("due_now", "Oil change due now"),
        Some(p) if p <= DUE_SOON => ("due_soon", "Oil change due soon"),
        Some(_) => ("ok", "Oil life OK"),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Calibration {
    pub t: f64,
    pub dash_pct: f64,
    pub eff_mi: f64,
}

/// Field names match state.json from the Python version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OilLife {
    /// unix time of the last change
    pub changed_at: Option<f64>,
    pub changed_odo_mi: Option<f64>,
    /// learned; survives oil changes
    pub rate: f64,
    /// effective miles since the change
    pub eff_mi: f64,
    pub last_odo_mi: Option<f64>,
    /// miles seen live since the last odometer update
    pub live_mi_pending: f64,
    pub live_eff_pending: f64,
    /// for the average weight of live driving
    pub weight_sum: f64,
    pub weight_mi: f64,
    pub readings: Vec<Calibration>,
    /// Honda's own number, once did_hunt finds it
    pub honda_pct: Option<f64>,
    pub honda_at: Option<f64>,
}

impl Default for OilLife {
    fn default() -> Self {
        OilLife {
            changed_at: None,
            changed_odo_mi: None,
            rate: DEFAULT_RATE,
            eff_mi: 0.0,
            last_odo_mi: None,
            live_mi_pending: 0.0,
            live_eff_pending: 0.0,
            weight_sum: 0.0,
            weight_mi: 0.0,
            readings: Vec::new(),
            honda_pct: None,
            honda_at: None,
        }
    }
}

impl OilLife {
    // -- events

    pub fn record_oil_change(&mut self, odometer_mi: Option<f64>, when: Option<f64>) {
        self.changed_at = Some(when.unwrap_or_else(unix_now));
        self.changed_odo_mi = odometer_mi;
        self.last_odo_mi = odometer_mi;
        self.eff_mi = 0.0;
        self.live_mi_pending = 0.0;
        self.live_eff_pending = 0.0;
        self.readings.clear();
        self.honda_pct = None;
        self.honda_at = None;
    }

    pub fn avg_weight(&self) -> f64 {
        if self.weight_mi > 1.0 {
            self.weight_sum / self.weight_mi
        } else {
            1.15
        }
    }

    /// One live reading covering dt_s seconds of driving.
    pub fn feed_sample(&mut self, speed_mph: Option<f64>, rpm: Option<f64>, coolant_f: Option<f64>, load_pct: Option<f64>, dt_s: f64) {
        let Some(rpm) = rpm.filter(|r| *r != 0.0) else { return };
        if self.changed_at.is_none() || dt_s <= 0.0 || dt_s > 30.0 {
            return;
        }
        let speed = speed_mph.unwrap_or(0.0);
        let w = severity(speed, rpm, coolant_f, load_pct);
        if speed < 2.0 {
            // idling: counts as wear without miles
            self.live_eff_pending += IDLE_MILES_PER_HOUR * dt_s / 3600.0 * w;
            return;
        }
        let mi = speed * dt_s / 3600.0;
        self.live_mi_pending += mi;
        self.live_eff_pending += mi * w;
        self.weight_sum += mi * w;
        self.weight_mi += mi;
    }

    /// Fold odometer miles into effective miles. Miles not seen live get the average weight.
    pub fn update_odometer(&mut self, odometer_mi: Option<f64>) {
        let Some(odo) = odometer_mi else { return };
        if self.changed_at.is_none() {
            return;
        }
        let Some(last) = self.last_odo_mi else {
            self.last_odo_mi = Some(odo);
            if self.changed_odo_mi.is_none() {
                self.changed_odo_mi = Some(odo);
            }
            return;
        };
        let delta = odo - last;
        if !(0.0..=5000.0).contains(&delta) {
            // odometer re-set by hand, or nonsense: re-anchor
            self.last_odo_mi = Some(odo);
            return;
        }
        if self.live_mi_pending <= 0.0 {
            // nothing seen live (or only idling)
            self.eff_mi += self.live_eff_pending + delta * self.avg_weight();
            self.live_eff_pending = 0.0;
        } else {
            // Live miles the odometer has caught up with move over; any extra stay pending
            // (the odometer can lag: PID 31 only counts whole km).
            let seen = self.live_mi_pending.min(delta);
            let frac = seen / self.live_mi_pending;
            self.eff_mi += self.live_eff_pending * frac + (delta - seen) * self.avg_weight();
            self.live_mi_pending -= seen;
            self.live_eff_pending *= 1.0 - frac;
        }
        self.last_odo_mi = Some(odo);
    }

    /// You typed in what the dash shows. Refit the wear rate to every reading.
    pub fn calibrate(&mut self, dash_pct: f64, when: Option<f64>) -> Result<()> {
        if !(0.0..=100.0).contains(&dash_pct) {
            return Err(Error::value("Oil life on the dash is between 0 and 100 %."));
        }
        if self.changed_at.is_none() {
            return Err(Error::value("Log your last oil change first, then the dash readings."));
        }
        let eff = self.eff_mi + self.live_eff_pending;
        self.readings.push(Calibration { t: when.unwrap_or_else(unix_now), dash_pct, eff_mi: round_to(eff, 1) });
        self.refit();
        Ok(())
    }

    fn refit(&mut self) {
        let changed = self.changed_at.unwrap_or(0.0);
        let (mut num, mut den) = (0.0, 0.0);
        for r in &self.readings {
            let used = 100.0 - r.dash_pct;
            let days = (r.t - changed) / DAY;
            if r.eff_mi < MIN_CAL_MILES || days / 365.0 * 100.0 >= used - 2.0 {
                continue; // too early, or the one-year limit is what the dash is showing
            }
            num += r.eff_mi * used;
            den += r.eff_mi * r.eff_mi;
        }
        if den != 0.0 {
            self.rate = (num / den).clamp(RATE_MIN, RATE_MAX);
        }
    }

    pub fn set_honda_value(&mut self, pct: f64, when: Option<f64>) {
        self.honda_pct = Some(pct);
        self.honda_at = Some(when.unwrap_or_else(unix_now));
    }

    // -- answer

    pub fn estimate(&self, now: Option<f64>) -> Value {
        let now = now.unwrap_or_else(unix_now);
        let Some(changed) = self.changed_at else {
            let (level, text) = status_for(None);
            return json!({"pct": null, "source": null, "level": level, "text": text});
        };
        let days = (now - changed) / DAY;
        let eff = self.eff_mi + self.live_eff_pending;
        let by_miles = eff * self.rate;
        let by_time = days / 365.0 * 100.0;
        let pct = (100.0 - by_miles.max(by_time)).max(0.0);
        let mut out = Map::new();
        out.insert("pct".into(), json!(round_int(pct)));
        out.insert("source".into(), json!("estimate"));
        out.insert("limited_by".into(), json!(if by_time > by_miles { "time" } else { "miles" }));
        let since = match (self.last_odo_mi, self.changed_odo_mi) {
            (Some(l), Some(c)) => json!(round_int(l - c)),
            _ => Value::Null,
        };
        out.insert("miles_since_change".into(), since);
        out.insert("days_since_change".into(), json!(round_int(days)));
        out.insert("miles_per_pct".into(), json!(round_to(1.0 / self.rate, 1)));
        out.insert("calibrations".into(), json!(self.readings.len()));
        let mut shown = round_int(pct) as f64;
        if let (Some(h), Some(at)) = (self.honda_pct, self.honda_at) {
            if at != 0.0 && now - at < 7.0 * DAY {
                out.insert("pct".into(), json!(round_int(h)));
                out.insert("source".into(), json!("honda"));
                out.insert("estimate_pct".into(), json!(round_int(pct)));
                shown = round_int(h) as f64;
            }
        }
        let (level, text) = status_for(Some(shown));
        out.insert("level".into(), json!(level));
        out.insert("text".into(), json!(text));
        Value::Object(out)
    }
}
