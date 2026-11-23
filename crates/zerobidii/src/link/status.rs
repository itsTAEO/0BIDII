//! Vehicle status, HondaLink "Virtual Dashboard" style: fuel, range, mileage,
//! warning lights, 12 V battery. Standard OBD-II reads only.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::reader::Reader;
use crate::error::{Error, Result};
use crate::util::{round_int, round_to, unix_now};

pub const KM_PER_MI: f64 = 1.609344;
/// 2023 Civic Si
pub const TANK_GAL: f64 = 12.4;
/// EPA combined for the Si; learned from your driving after that
pub const DEFAULT_MPG: f64 = 31.0;
pub const MPG_MIN: f64 = 12.0;
pub const MPG_MAX: f64 = 55.0;
/// need this many miles between reads to learn MPG
pub const MIN_MPG_MILES: f64 = 25.0;
/// fuel % going up by more than this = you filled up
pub const FILL_UP_JUMP: f64 = 5.0;

/// Odometer and MPG bookkeeping that survives restarts. Field names match state.json.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tracker {
    /// odometer you typed in (or the car reported)
    pub odo_anchor_mi: Option<f64>,
    /// km counted since that anchor
    pub odo_extra_km: f64,
    /// PID 31: km since codes were cleared
    pub last_dsc_km: Option<i64>,
    pub odo_from_car: bool,
    pub mpg: f64,
    /// how many legs went into the average
    pub mpg_learned: u32,
    pub leg_odo_mi: Option<f64>,
    pub leg_fuel_pct: Option<f64>,
}

impl Default for Tracker {
    fn default() -> Self {
        Tracker {
            odo_anchor_mi: None,
            odo_extra_km: 0.0,
            last_dsc_km: None,
            odo_from_car: false,
            mpg: DEFAULT_MPG,
            mpg_learned: 0,
            leg_odo_mi: None,
            leg_fuel_pct: None,
        }
    }
}

impl Tracker {
    pub fn tracked_mi(&self) -> Option<f64> {
        self.odo_anchor_mi.map(|a| a + self.odo_extra_km / KM_PER_MI)
    }

    pub fn set_odometer(&mut self, mi: f64) -> Result<()> {
        if !(0.0..1_000_000.0).contains(&mi) {
            return Err(Error::value("That doesn't look like an odometer reading."));
        }
        self.odo_anchor_mi = Some(mi);
        self.odo_extra_km = 0.0;
        self.leg_odo_mi = None;
        Ok(())
    }

    /// PID 31 counts km since codes were last cleared. Add whatever it moved.
    pub fn count_km(&mut self, dsc_km: Option<i64>) {
        let Some(dsc) = dsc_km else { return };
        if let Some(last) = self.last_dsc_km {
            let mut delta = dsc - last;
            if delta < 0 {
                delta = dsc; // codes were cleared: the counter restarted at 0
            }
            if delta <= 3000 {
                self.odo_extra_km += delta as f64; // bigger jumps are nonsense; skip, re-anchor
            }
        }
        self.last_dsc_km = Some(dsc);
    }

    pub fn learn_mpg(&mut self, odo_mi: Option<f64>, fuel_pct: Option<f64>) {
        let (Some(odo), Some(fuel)) = (odo_mi, fuel_pct) else { return };
        let (Some(leg_odo), Some(leg_fuel)) = (self.leg_odo_mi, self.leg_fuel_pct) else {
            self.leg_odo_mi = Some(odo);
            self.leg_fuel_pct = Some(fuel);
            return;
        };
        let miles = odo - leg_odo;
        let used_pct = leg_fuel - fuel;
        if fuel - leg_fuel > FILL_UP_JUMP || miles < 0.0 {
            // filled up / odometer reset
            self.leg_odo_mi = Some(odo);
            self.leg_fuel_pct = Some(fuel);
            return;
        }
        if miles < MIN_MPG_MILES || used_pct < 3.0 {
            return;
        }
        let mpg = miles / (used_pct / 100.0 * TANK_GAL);
        if (MPG_MIN..=MPG_MAX).contains(&mpg) {
            let k = 1.0 / ((self.mpg_learned + 2).min(8) as f64); // quick at first, then a rolling average
            self.mpg = round_to(self.mpg * (1.0 - k) + mpg * k, 1);
            self.mpg_learned += 1;
        }
        self.leg_odo_mi = Some(odo);
        self.leg_fuel_pct = Some(fuel);
    }
}

pub fn battery_verdict(volts: Option<f64>, engine_running: bool) -> &'static str {
    let Some(v) = volts else { return "Couldn't read the battery" };
    if engine_running {
        return if v >= 13.2 { "Charging normally" } else { "Engine's running but it isn't charging well" };
    }
    if v >= 12.6 {
        "Healthy"
    } else if v >= 12.4 {
        "OK"
    } else if v >= 12.2 {
        "Low. A drive will top it up"
    } else {
        "Very low. Charge it or have it tested"
    }
}

fn u16_(b: &[u8]) -> Option<u32> {
    if b.len() >= 2 {
        Some(((b[0] as u32) << 8) | b[1] as u32)
    } else {
        None
    }
}

/// Read the car once and update the tracker. Returns a JSON-ready object.
pub fn read_status(r: &dyn Reader, tr: &mut Tracker) -> Result<Value> {
    let fuel_raw = r.obd(0x01, 0x2F)?;
    let fuel_pct = fuel_raw.as_ref().and_then(|d| d.first()).map(|b| round_to(*b as f64 * 100.0 / 255.0, 1));

    let mil_raw = r.obd(0x01, 0x01)?;
    let mil_b = mil_raw.as_ref().and_then(|d| d.first().copied());
    let mil_on = mil_b.map(|b| b & 0x80 != 0);
    let dtc_count = mil_b.map(|b| b & 0x7F);

    let rpm = r.obd(0x01, 0x0C)?.and_then(|d| u16_(&d)).map(|v| v as f64 / 4.0);
    let running = rpm.is_some_and(|r| r > 300.0);

    let odo_raw = r.obd(0x01, 0xA6)?;
    let (odometer, odo_source) = match odo_raw.filter(|d| d.len() >= 4) {
        Some(d) => {
            let car_mi = u32::from_be_bytes([d[0], d[1], d[2], d[3]]) as f64 / 10.0 / KM_PER_MI;
            tr.odo_anchor_mi = Some(car_mi);
            tr.odo_extra_km = 0.0;
            tr.odo_from_car = true;
            tr.last_dsc_km = None;
            (Some(car_mi), Some("car"))
        }
        None => {
            let dsc = r.obd(0x01, 0x31)?.and_then(|d| u16_(&d)).map(|v| v as i64);
            tr.count_km(dsc);
            tr.odo_from_car = false;
            let o = tr.tracked_mi();
            (o, o.map(|_| "tracked"))
        }
    };

    let volts = r.battery_volts()?;
    tr.learn_mpg(odometer, fuel_pct);

    let gal = fuel_pct.map(|f| round_to(f / 100.0 * TANK_GAL, 1));
    Ok(json!({
        "time": unix_now(),
        "fuel_pct": fuel_pct,
        "fuel_gal": gal,
        "tank_gal": TANK_GAL,
        "range_mi": gal.map(|g| round_int(g * tr.mpg)),
        "mpg": tr.mpg,
        "mpg_learned": tr.mpg_learned > 0,
        "odometer_mi": odometer.map(|o| round_to(o, 1)),
        "odometer_source": odo_source,
        "dsc_km": tr.last_dsc_km,
        "mil_on": mil_on,
        "dtc_count": dtc_count,
        "engine_running": running,
        "battery_v": volts,
        "battery_verdict": battery_verdict(volts, running),
    }))
}
