//! Values worked out in the app from what the car reports: gear, real-time MPG, event flags
//! (fuel cut, cold start, wide-open throttle) and a smoothed fuel level.
//!
//! Total fuel trim and lambda error are plain sums/differences and live in
//! [`crate::pids::DERIVED`]. Settings are in config.json under `"derived"`.

use std::collections::{HashMap, VecDeque};

use serde::Serialize;
use serde_json::{Map, Value};

use crate::util::round_to;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DeriveConfig {
    /// Gear ratios, 1st first. Defaults: 2022+ Civic Si 6-speed (check against your car).
    pub gear_ratios: Vec<f64>,
    pub final_drive: f64,
    /// Rolling circumference of the drive tires in metres (235/40R18 ≈ 2.03 m).
    pub tire_circumference_m: f64,
    /// How close (fraction) RPM/speed must be to a gear's ratio to call it that gear.
    pub gear_tolerance: f64,
    /// A trip that starts with coolant below this (°F) is a cold start.
    pub cold_start_f: f64,
    pub wot_pct: f64,
    /// Commanded (or measured) lambda at or above this with the engine turning = fuel cut.
    pub fuel_cut_lambda: f64,
    /// Fuel-level samples in the rolling median (slow tier: 15 ≈ 2.5 minutes).
    pub fuel_median_window: usize,
}

impl Default for DeriveConfig {
    fn default() -> Self {
        DeriveConfig {
            gear_ratios: vec![3.643, 2.080, 1.361, 1.024, 0.830, 0.686],
            final_drive: 4.105,
            tire_circumference_m: 2.027,
            gear_tolerance: 0.12,
            cold_start_f: 120.0,
            wot_pct: 85.0,
            fuel_cut_lambda: 1.9,
            fuel_median_window: 15,
        }
    }
}

impl DeriveConfig {
    pub fn from_config(cfg: &Map<String, Value>) -> Self {
        let mut c = DeriveConfig::default();
        if let Some(o) = cfg.get("derived").and_then(Value::as_object) {
            let f = |k: &str, d: f64| o.get(k).and_then(Value::as_f64).filter(|v| v.is_finite() && *v > 0.0).unwrap_or(d);
            if let Some(r) = o.get("gear_ratios").and_then(Value::as_array) {
                let r: Vec<f64> = r.iter().filter_map(Value::as_f64).filter(|v| *v > 0.0).collect();
                if !r.is_empty() {
                    c.gear_ratios = r;
                }
            }
            c.final_drive = f("final_drive", c.final_drive);
            c.tire_circumference_m = f("tire_circumference_m", c.tire_circumference_m);
            c.gear_tolerance = f("gear_tolerance", c.gear_tolerance);
            c.cold_start_f = f("cold_start_f", c.cold_start_f);
            c.wot_pct = f("wot_pct", c.wot_pct);
            c.fuel_cut_lambda = f("fuel_cut_lambda", c.fuel_cut_lambda);
            c.fuel_median_window = f("fuel_median_window", c.fuel_median_window as f64) as usize;
        }
        c
    }

    /// Engine rpm per mph in each gear.
    pub fn rpm_per_mph(&self) -> Vec<f64> {
        let wheel_rpm_per_mph = 1609.344 / 60.0 / self.tire_circumference_m;
        self.gear_ratios.iter().map(|g| wheel_rpm_per_mph * g * self.final_drive).collect()
    }
}

/// Gear from the RPM/speed ratio (RPM and speed must come from the same request).
/// None when stopped, coasting with the clutch in, or between gears.
pub fn gear(rpm: f64, mph: f64, cfg: &DeriveConfig) -> Option<u8> {
    if mph < 5.0 || rpm < 900.0 {
        return None;
    }
    let ratio = rpm / mph;
    let (i, best) =
        cfg.rpm_per_mph().into_iter().enumerate().map(|(i, r)| (i, ((ratio - r) / r).abs())).min_by(|a, b| a.1.total_cmp(&b.1))?;
    (best <= cfg.gear_tolerance).then_some(i as u8 + 1)
}

pub const L_PER_GAL: f64 = 3.785_41;
/// Gasoline, kg/L.
pub const FUEL_DENSITY: f64 = 0.745;
pub const STOICH_AFR: f64 = 14.7;

/// Fuel flow in L/h: the car's fuel-rate PID when it has one, else MAF / (AFR × density).
pub fn fuel_lph(fuel_rate_lph: Option<f64>, maf_gs: Option<f64>, lambda_cmd: Option<f64>) -> Option<f64> {
    if let Some(r) = fuel_rate_lph {
        return Some(r);
    }
    let maf = maf_gs?;
    let lambda = lambda_cmd.filter(|l| (0.5..1.5).contains(l)).unwrap_or(1.0);
    Some(maf / (STOICH_AFR * lambda) * 3600.0 / 1000.0 / FUEL_DENSITY)
}

/// Instant MPG. None when stopped or not burning fuel (fuel cut is flagged separately).
pub fn mpg(mph: f64, lph: Option<f64>) -> Option<f64> {
    let gph = lph? / L_PER_GAL;
    if mph < 1.0 || gph < 0.02 {
        return None;
    }
    Some(round_to((mph / gph).min(199.0), 1))
}

/// Event flags for one set of same-request values.
pub fn events(v: &HashMap<String, f64>, cfg: &DeriveConfig) -> Vec<&'static str> {
    let mut out = Vec::new();
    let g = |k: &str| v.get(k).copied();
    let lam = g("lambda_cmd").or_else(|| g("o2_lambda")).or_else(|| g("o2_lambda_wb"));
    if let (Some(rpm), Some(l)) = (g("rpm"), lam) {
        if rpm >= 1000.0 && l >= cfg.fuel_cut_lambda {
            out.push("fuel_cut");
        }
    }
    if g("pedal_pct").or_else(|| g("throttle_pct")).is_some_and(|p| p >= cfg.wot_pct) {
        out.push("wot");
    }
    out
}

/// Median of the last `window` values (fuel level bounces 86-93 % from slosh).
#[derive(Debug, Clone)]
pub struct RollingMedian {
    window: usize,
    buf: VecDeque<f64>,
}

impl RollingMedian {
    pub fn new(window: usize) -> Self {
        RollingMedian { window: window.max(1), buf: VecDeque::new() }
    }

    pub fn push(&mut self, v: f64) -> f64 {
        if self.buf.len() == self.window {
            self.buf.pop_front();
        }
        self.buf.push_back(v);
        let mut s: Vec<f64> = self.buf.iter().copied().collect();
        s.sort_by(f64::total_cmp);
        let m = s.len() / 2;
        let med = if s.len() % 2 == 1 { s[m] } else { (s[m - 1] + s[m]) / 2.0 };
        round_to(med, 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gear_estimate() {
        let c = DeriveConfig::default();
        let r = c.rpm_per_mph();
        assert!((r[5] - 37.3).abs() < 0.5, "6th ≈ 37 rpm/mph, got {}", r[5]);
        assert_eq!(gear(2240.0, 60.0, &c), Some(6));
        assert_eq!(gear(r[2] * 40.0, 40.0, &c), Some(3));
        assert_eq!(gear(800.0, 30.0, &c), None); // clutch in / coasting
        assert_eq!(gear(3000.0, 0.0, &c), None);
        assert_eq!(gear(r[3] * 1.06 * 50.0, 50.0, &c), Some(4)); // within tolerance
    }

    #[test]
    fn mpg_from_fuel_rate_or_maf() {
        assert_eq!(mpg(60.0, Some(L_PER_GAL * 2.0)), Some(30.0)); // 2 gal/h at 60 mph
        assert_eq!(mpg(0.0, Some(3.0)), None);
        assert_eq!(mpg(60.0, Some(0.0)), None); // fuel cut
        let lph = fuel_lph(None, Some(10.0), Some(1.0)).unwrap();
        assert!((lph - 10.0 / 14.7 * 3.6 / 0.745).abs() < 1e-9);
        assert_eq!(fuel_lph(Some(4.2), Some(10.0), None), Some(4.2));
        assert_eq!(fuel_lph(None, None, None), None);
    }

    #[test]
    fn event_flags() {
        let c = DeriveConfig::default();
        let m = |pairs: &[(&str, f64)]| pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect::<HashMap<_, _>>();
        assert_eq!(events(&m(&[("rpm", 2400.0), ("lambda_cmd", 1.999)]), &c), ["fuel_cut"]);
        assert!(events(&m(&[("rpm", 800.0), ("lambda_cmd", 1.999)]), &c).is_empty()); // engine nearly stopped
        assert!(events(&m(&[("rpm", 2400.0), ("lambda_cmd", 1.0)]), &c).is_empty());
        assert_eq!(events(&m(&[("pedal_pct", 96.0), ("throttle_pct", 70.0)]), &c), ["wot"]);
        assert_eq!(events(&m(&[("throttle_pct", 90.0)]), &c), ["wot"]);
    }

    #[test]
    fn fuel_level_median_ignores_slosh() {
        let mut m = RollingMedian::new(5);
        let mut last = 0.0;
        for v in [89.0, 93.0, 86.0, 90.0, 89.5, 92.8, 86.3] {
            last = m.push(v);
        }
        assert_eq!(last, 89.5);
        assert_eq!(RollingMedian::new(4).push(50.0), 50.0);
    }

    #[test]
    fn config_overrides() {
        let cfg: Map<String, Value> =
            serde_json::from_value(serde_json::json!({"derived": {"gear_ratios": [3.0, 2.0], "cold_start_f": 100}})).unwrap();
        let c = DeriveConfig::from_config(&cfg);
        assert_eq!(c.gear_ratios, [3.0, 2.0]);
        assert_eq!(c.cold_start_f, 100.0);
        assert_eq!(c.final_drive, 4.105);
    }
}
