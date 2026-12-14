//! Compact trip summaries: what Claude reads instead of the raw log.
//!
//! The logger feeds every request's values in here as it goes. At the end of the drive the
//! summary (min/avg/max per value, event flags, trim trend, pulls, misfire assessment, and the
//! readiness / pending-code / calibration snapshots from the start and end of the trip) is
//! saved next to the logs as `~/0BIDII/trips/<time>_<label>.json`. Summaries pile up, so trips
//! can be compared over weeks (trim drift, misfire rate, a new ECU calibration).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::misfire::{Assessment, Cylinder};
use crate::pids::unit_of;
use crate::poller::Tier;
use crate::util::round_to;

#[derive(Debug, Clone, Copy)]
struct Stat {
    min: f64,
    max: f64,
    sum: f64,
    n: usize,
}

#[derive(Debug, Clone, Default)]
struct EventStat {
    count: u32,
    seconds: f64,
    active: bool,
    last_t: Option<f64>,
}

#[derive(Debug, Clone)]
struct Pull {
    start_s: f64,
    end_s: f64,
    peak_map_kpa: f64,
    max_rpm: f64,
    min_timing: Option<f64>,
    min_lambda: Option<f64>,
    max_iat2: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct TripStats {
    pub label: String,
    pub started: String,
    stats: IndexMap<String, Stat>,
    events: IndexMap<String, EventStat>,
    ltft: Vec<(f64, f64)>,
    stft: Vec<(f64, f64)>,
    pulls: Vec<Pull>,
    rows: IndexMap<String, u64>,
    pub miles: f64,
    last_speed: Option<(f64, f64)>,
    pub cold_start: Option<bool>,
    pub baro_kpa: Option<f64>,
    pub misfire: Option<(Vec<Cylinder>, Assessment)>,
    pub diag_start: Option<Value>,
    pub diag_end: Option<Value>,
    pub duration_s: f64,
}

impl TripStats {
    pub fn new(label: &str, started: &str) -> Self {
        TripStats { label: label.into(), started: started.into(), ..Default::default() }
    }

    /// One request's worth of values at `t` seconds into the trip.
    pub fn add(&mut self, t: f64, tier: Tier, vals: &HashMap<String, f64>) {
        *self.rows.entry(tier.name().into()).or_default() += 1;
        self.duration_s = self.duration_s.max(t);
        for (k, &v) in vals {
            if !v.is_finite() {
                continue;
            }
            let s = self.stats.entry(k.clone()).or_insert(Stat { min: v, max: v, sum: 0.0, n: 0 });
            s.min = s.min.min(v);
            s.max = s.max.max(v);
            s.sum += v;
            s.n += 1;
        }
        if let Some(&v) = vals.get("ltft_pct") {
            self.ltft.push((t, v));
        }
        if let Some(&v) = vals.get("stft_pct") {
            self.stft.push((t, v));
        }
        if let Some(&mph) = vals.get("speed_mph") {
            if let Some((t0, m0)) = self.last_speed {
                let dt = t - t0;
                if dt > 0.0 && dt < 10.0 {
                    self.miles += (m0 + mph) / 2.0 * dt / 3600.0;
                }
            }
            self.last_speed = Some((t, mph));
        }
        if tier == Tier::Pull {
            let start_new = self.pulls.last().is_none_or(|p| t - p.end_s > 1.5);
            if start_new {
                self.pulls.push(Pull {
                    start_s: t,
                    end_s: t,
                    peak_map_kpa: 0.0,
                    max_rpm: 0.0,
                    min_timing: None,
                    min_lambda: None,
                    max_iat2: None,
                });
            }
            let p = self.pulls.last_mut().unwrap();
            p.end_s = t;
            let g = |k: &str| vals.get(k).copied();
            p.peak_map_kpa = p.peak_map_kpa.max(g("map_kpa").unwrap_or(0.0));
            p.max_rpm = p.max_rpm.max(g("rpm").unwrap_or(0.0));
            let fmin = |a: Option<f64>, b: Option<f64>| match (a, b) {
                (Some(x), Some(y)) => Some(x.min(y)),
                (x, y) => x.or(y),
            };
            p.min_timing = fmin(p.min_timing, g("timing_deg"));
            p.min_lambda = fmin(p.min_lambda, g("o2_lambda").or(g("o2_lambda_wb")));
            p.max_iat2 = match (p.max_iat2, g("iat2_f")) {
                (Some(x), Some(y)) => Some(x.max(y)),
                (x, y) => x.or(y),
            };
        }
    }

    /// Which events are on at `t` (only call with values from a request that can see them).
    pub fn events_at(&mut self, t: f64, on: &[&str], watched: &[&str]) {
        for name in watched {
            let e = self.events.entry(name.to_string()).or_default();
            let now_on = on.contains(name);
            if now_on {
                if !e.active {
                    e.count += 1;
                } else if let Some(t0) = e.last_t {
                    e.seconds += (t - t0).clamp(0.0, 5.0);
                }
            }
            e.active = now_on;
            e.last_t = Some(t);
        }
    }

    fn stats_json(&self) -> Value {
        let mut out = serde_json::Map::new();
        for (k, s) in &self.stats {
            out.insert(
                k.clone(),
                json!({"unit": unit_of(k), "min": round_to(s.min, 2), "avg": round_to(s.sum / s.n as f64, 2), "max": round_to(s.max, 2), "samples": s.n}),
            );
        }
        Value::Object(out)
    }

    pub fn summary(&self) -> Value {
        let avg =
            |v: &[(f64, f64)]| if v.is_empty() { None } else { Some(round_to(v.iter().map(|x| x.1).sum::<f64>() / v.len() as f64, 2)) };
        let thirds = |v: &[(f64, f64)]| -> Value {
            if v.len() < 6 {
                return json!(null);
            }
            let n = v.len() / 3;
            let (a, b) = (avg(&v[..n]).unwrap(), avg(&v[v.len() - n..]).unwrap());
            json!({"first_third_avg": a, "last_third_avg": b, "change": round_to(b - a, 2)})
        };
        let pulls: Vec<Value> = self
            .pulls
            .iter()
            .map(|p| {
                let boost = self.baro_kpa.map(|b| round_to((p.peak_map_kpa - b) * crate::pids::KPA_TO_PSI, 1));
                json!({
                    "start_s": round_to(p.start_s, 1),
                    "seconds": round_to(p.end_s - p.start_s, 1),
                    "peak_map_kpa": p.peak_map_kpa,
                    "peak_boost_psi": boost,
                    "max_rpm": p.max_rpm,
                    "min_timing_deg": p.min_timing,
                    "min_lambda": p.min_lambda,
                    "max_iat2_f": p.max_iat2,
                })
            })
            .collect();
        let events: serde_json::Map<String, Value> =
            self.events.iter().map(|(k, e)| (k.clone(), json!({"count": e.count, "seconds": round_to(e.seconds, 1)}))).collect();
        let mut flags: Vec<String> = Vec::new();
        if let Some(a) = avg(&self.ltft) {
            if a.abs() > 8.0 {
                flags.push(format!("Long-term fuel trim averaged {a}% (beyond ±8% is worth a look: vacuum leak or fueling)."));
            }
        }
        if let Some(s) = self.stats.get("lambda_err") {
            if s.n > 20 && (s.sum / s.n as f64).abs() > 0.05 {
                flags.push(format!("Measured lambda sat {:.3} off its target on average.", s.sum / s.n as f64));
            }
        }
        if let Some(s) = self.stats.get("module_v") {
            if s.min < 12.0 {
                flags.push(format!("System voltage dipped to {}V while running.", round_to(s.min, 2)));
            }
        }
        if let Some((_, a)) = &self.misfire {
            if a.level != crate::misfire::Level::Neutral {
                flags.extend(a.reasons.iter().cloned());
            }
        }
        for d in [&self.diag_start, &self.diag_end].into_iter().flatten() {
            if let Some(p) = d.pointer("/codes/pending").and_then(Value::as_array).filter(|a| !a.is_empty()) {
                let codes: Vec<&str> = p.iter().filter_map(|c| c["code"].as_str()).collect();
                flags.push(format!("Pending code(s): {}.", codes.join(", ")));
                break;
            }
        }
        if flags.is_empty() {
            flags.push("Nothing obviously off.".into());
        }
        json!({
            "kind": "0bidii_trip_summary",
            "version": 1,
            "label": self.label,
            "started": self.started,
            "duration_s": round_to(self.duration_s, 1),
            "miles": round_to(self.miles, 2),
            "cold_start": self.cold_start,
            "baro_kpa": self.baro_kpa,
            "requests_by_tier": self.rows,
            "values": self.stats_json(),
            "fuel_trims": {
                "ltft_avg": avg(&self.ltft),
                "stft_avg": avg(&self.stft),
                "ltft_trend": thirds(&self.ltft),
            },
            "events": events,
            "pulls": pulls,
            "misfires": self.misfire.as_ref().map(|(c, a)| crate::misfire::to_json(c, a)),
            "diagnostics": {"start": self.diag_start, "end": self.diag_end},
            "calibration_ids": self.diag_end.as_ref().or(self.diag_start.as_ref()).and_then(|d| d.pointer("/calibration/calibration_ids")).cloned(),
            "flags": flags,
        })
    }
}

pub fn trips_dir(root: &Path) -> PathBuf {
    root.join("trips")
}

pub fn save(dir: &Path, log_file: &Path, summary: &Value) -> Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let stem = log_file.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(crate::util::file_stamp);
    let path = dir.join(format!("{stem}.json"));
    let mut s = summary.clone();
    s["log_file"] = json!(log_file.to_string_lossy());
    fs::write(&path, serde_json::to_string_pretty(&s)?)?;
    Ok(path)
}

fn summary_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect())
        .unwrap_or_default();
    files.sort(); // names start with the time stamp
    files
}

/// A saved summary: the latest when `path` is None.
pub fn load(dir: &Path, path: Option<&Path>) -> Result<Value> {
    let p = match path {
        Some(p) => p.to_path_buf(),
        None => summary_files(dir).pop().ok_or_else(|| Error::NotFound("No trip summaries yet. Log a drive first.".into()))?,
    };
    let text = fs::read_to_string(&p).map_err(|_| Error::NotFound(format!("No trip summary at {}", p.display())))?;
    let mut v: Value = serde_json::from_str(&text)?;
    v["file"] = json!(p.to_string_lossy());
    Ok(v)
}

/// One line per trip (newest last) plus how trims and misfires moved across them.
pub fn history(dir: &Path, limit: usize) -> Value {
    let files = summary_files(dir);
    let start = files.len().saturating_sub(limit.max(1));
    let mut trips = Vec::new();
    for p in &files[start..] {
        let Ok(v) = fs::read_to_string(p).map_err(Error::from).and_then(|t| Ok(serde_json::from_str::<Value>(&t)?)) else { continue };
        let vavg = |k: &str| v.pointer(&format!("/values/{k}/avg")).cloned().unwrap_or(Value::Null);
        let vmax = |k: &str| v.pointer(&format!("/values/{k}/max")).cloned().unwrap_or(Value::Null);
        trips.push(json!({
            "file": p.to_string_lossy(),
            "started": v["started"],
            "minutes": v["duration_s"].as_f64().map(|s| round_to(s / 60.0, 1)),
            "miles": v["miles"],
            "cold_start": v["cold_start"],
            "ltft_avg": v.pointer("/fuel_trims/ltft_avg"),
            "stft_avg": v.pointer("/fuel_trims/stft_avg"),
            "lambda_err_avg": vavg("lambda_err"),
            "max_map_kpa": vmax("map_kpa"),
            "pulls": v["pulls"].as_array().map(Vec::len),
            "fuel_cuts": v.pointer("/events/fuel_cut/count"),
            "misfire_total": v.pointer("/misfires/assessment/total"),
            "misfire_per_1k_revs": v.pointer("/misfires/assessment/per_1k_revs"),
            "misfire_level": v.pointer("/misfires/assessment/level"),
            "readiness_incomplete": v.pointer("/diagnostics/end/readiness/since_clear/incomplete"),
            "pending_codes": v.pointer("/diagnostics/end/codes/pending"),
            "calibration_ids": v["calibration_ids"],
            "flags": v["flags"],
        }));
    }
    let series = |k: &str| trips.iter().filter_map(|t| t[k].as_f64()).collect::<Vec<f64>>();
    let drift = |xs: Vec<f64>| if xs.len() >= 2 { Some(round_to(xs[xs.len() - 1] - xs[0], 2)) } else { None };
    let cals: Vec<&Value> = trips.iter().map(|t| &t["calibration_ids"]).filter(|c| c.is_array()).collect();
    let cal_changed = cals.windows(2).any(|w| w[0] != w[1]);
    json!({
        "trips": trips,
        "trends": {
            "ltft_avg_change": drift(series("ltft_avg")),
            "stft_avg_change": drift(series("stft_avg")),
            "misfire_per_1k_change": drift(series("misfire_per_1k_revs")),
            "calibration_changed": cal_changed,
        },
        "note": "Oldest first. Changes are last trip minus first trip in this list.",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(pairs: &[(&str, f64)]) -> HashMap<String, f64> {
        pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    #[test]
    fn stats_events_pulls_and_trend() {
        let mut t = TripStats::new("x", "2026-11-27T10:00:00");
        t.baro_kpa = Some(101.0);
        for i in 0..30 {
            let ts = i as f64;
            t.add(ts, Tier::Medium, &m(&[("ltft_pct", if i < 10 { -2.0 } else { 1.0 }), ("stft_pct", 0.5)]));
            t.add(ts, Tier::Fast, &m(&[("speed_mph", 60.0), ("rpm", 2200.0)]));
            let on: &[&str] = if (10..13).contains(&i) { &["fuel_cut"] } else { &[] };
            t.events_at(ts, on, &["fuel_cut", "wot"]);
        }
        for i in 0..5 {
            t.add(40.0 + i as f64 * 0.2, Tier::Pull, &m(&[("map_kpa", 180.0 + i as f64), ("rpm", 4000.0), ("timing_deg", 6.0)]));
        }
        let s = t.summary();
        assert_eq!((s["values"]["rpm"]["min"].as_f64(), s["values"]["rpm"]["max"].as_f64()), (Some(2200.0), Some(4000.0)));
        assert_eq!(s["events"]["fuel_cut"]["count"], 1);
        assert_eq!(s["events"]["fuel_cut"]["seconds"], 2.0);
        assert_eq!(s["events"]["wot"]["count"], 0);
        assert_eq!(s["pulls"].as_array().unwrap().len(), 1);
        assert_eq!(s["pulls"][0]["peak_map_kpa"], 184.0);
        assert_eq!(s["pulls"][0]["peak_boost_psi"], 12.0);
        assert_eq!(s["fuel_trims"]["ltft_trend"]["change"], 3.0);
        assert!((s["miles"].as_f64().unwrap() - 29.0 / 60.0).abs() < 0.01);
        assert_eq!(s["requests_by_tier"]["pull"], 5);
    }

    #[test]
    fn saved_summaries_build_a_history() {
        let dir = tempfile::tempdir().unwrap();
        for (i, ltft) in [-1.0, 0.0, 2.5].iter().enumerate() {
            let mut t = TripStats::new("d", "now");
            t.add(0.0, Tier::Medium, &m(&[("ltft_pct", *ltft)]));
            t.diag_end = Some(json!({"calibration": {"calibration_ids": [if i < 2 { "A" } else { "B" }]}}));
            save(dir.path(), Path::new(&format!("2026010{i}_d.csv")), &t.summary()).unwrap();
        }
        let h = history(dir.path(), 10);
        assert_eq!(h["trips"].as_array().unwrap().len(), 3);
        assert_eq!(h["trends"]["ltft_avg_change"], 3.5);
        assert_eq!(h["trends"]["calibration_changed"], true);
        assert_eq!(history(dir.path(), 2)["trips"].as_array().unwrap().len(), 2);
        let latest = load(dir.path(), None).unwrap();
        assert_eq!(latest["fuel_trims"]["ltft_avg"], 2.5);
        assert!(load(&dir.path().join("nope"), None).is_err());
    }
}
