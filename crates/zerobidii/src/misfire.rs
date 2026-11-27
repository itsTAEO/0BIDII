//! Misfire counters from Mode 06 and how worried to be about them.
//!
//! Mode 06 MIDs A2..AD hold per-cylinder misfire counts (A2 = cylinder 1). TID 0B is the
//! ECU's average over the last 10 drive cycles, TID 0C is this (or the last completed) drive.
//! Every record carries a unit/scaling ID (UASID); 0x24 means plain counts. Anything else is
//! flagged instead of being shown as counts.
//!
//! A few misfires per drive are normal on a healthy engine (cold starts, lugging, a rough
//! patch of road through the crank sensor). So the level isn't "any count = red":
//!
//! * the count is turned into a **rate**: misfires per 1,000 engine revolutions this drive,
//!   with the revolutions counted from the RPM samples;
//! * **neutral** until the drive has enough revolutions to mean anything and the rate is low;
//! * **amber** when the rate is clearly elevated, or one cylinder is way out of line with
//!   the others (that pattern points at a coil, plug or injector, not at the road);
//! * **red** only when the rate approaches the range where OBD misfire monitors set P030x.
//!
//! The defaults are reasoned, not Honda's numbers (those aren't published): a 4-cylinder
//! four-stroke fires 2,000 times per 1,000 revs. OBD rules have the ECU flag misfire that
//! would raise emissions, which manufacturers typically calibrate somewhere around 1-3 % of
//! firings over a 1,000-rev window (catalyst-damage misfire is higher and load dependent).
//! 1 % of firings = 20 per 1,000 revs, so red starts there; amber at 5 per 1,000 revs
//! (0.25 %) is still well below anything the ECU acts on. Override them in config.json under
//! `"misfire_thresholds"`.

use serde::Serialize;
use serde_json::{json, Map, Value};

/// UASID for "counts" (SAE J1979 unit and scaling table).
pub const UASID_COUNTS: u8 = 0x24;
pub const TID_AVERAGE: u8 = 0x0B;
pub const TID_CURRENT: u8 = 0x0C;
pub const FIRST_CYL_MID: u8 = 0xA2;

/// One Mode 06 test result.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Record {
    pub mid: u8,
    pub tid: u8,
    pub uasid: u8,
    pub value: u16,
    pub min: u16,
    pub max: u16,
}

/// Records in a reassembled Mode 06 reply (`46 MID TID UASID vv vv mm mm xx xx ...`).
pub fn parse_records(payload: &[u8]) -> Vec<Record> {
    if payload.first() != Some(&0x46) {
        return vec![];
    }
    payload[1..]
        .chunks_exact(9)
        .map(|c| Record {
            mid: c[0],
            tid: c[1],
            uasid: c[2],
            value: u16::from_be_bytes([c[3], c[4]]),
            min: u16::from_be_bytes([c[5], c[6]]),
            max: u16::from_be_bytes([c[7], c[8]]),
        })
        .collect()
}

/// MIDs listed in a `46 A0 xx xx xx xx` "supported MIDs" reply (A1..C0).
pub fn supported_mids(payload: &[u8], base: u8) -> Vec<u8> {
    if payload.len() < 6 || payload[0] != 0x46 || payload[1] != base {
        return vec![];
    }
    let bits = u32::from_be_bytes([payload[2], payload[3], payload[4], payload[5]]);
    (0..32u32).filter(|i| bits & (1 << (31 - i)) != 0).filter_map(|i| u8::try_from(base as u32 + i + 1).ok()).collect()
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Cylinder {
    pub cyl: u8,
    pub current: Option<u32>,
    pub average: Option<u32>,
    /// The unit ID the car sent. Counts are only trusted when it's 0x24.
    pub uasid: Option<u8>,
}

impl Cylinder {
    pub fn units_ok(&self) -> bool {
        self.uasid.is_none_or(|u| u == UASID_COUNTS)
    }
}

/// Per-cylinder counts out of the records of every misfire MID that answered.
pub fn cylinders(records: &[Record]) -> Vec<Cylinder> {
    let mut out: Vec<Cylinder> = Vec::new();
    for n in 1..=12u8 {
        let mid = FIRST_CYL_MID + n - 1;
        let mine: Vec<&Record> = records.iter().filter(|r| r.mid == mid).collect();
        if mine.is_empty() {
            continue;
        }
        let cur = mine.iter().find(|r| r.tid == TID_CURRENT);
        let avg = mine.iter().find(|r| r.tid == TID_AVERAGE);
        out.push(Cylinder {
            cyl: n,
            current: cur.map(|r| r.value as u32),
            average: avg.map(|r| r.value as u32),
            uasid: cur.or(avg).map(|r| r.uasid),
        });
    }
    out
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Thresholds {
    /// Below this many revolutions the rate is too noisy to judge: stay neutral.
    pub min_revs: f64,
    /// Rate (per 1,000 revs) that turns the tile amber.
    pub amber_per_1k: f64,
    /// Rate that turns it red: approaching where OBD misfire monitors typically set P030x.
    pub red_per_1k: f64,
    /// One cylinder is "out of line" when it has at least this many...
    pub outlier_min_count: u32,
    /// ...and this many times the average of the other cylinders (others' average floored at 1).
    pub outlier_factor: f64,
}

impl Default for Thresholds {
    fn default() -> Self {
        Thresholds { min_revs: 2000.0, amber_per_1k: 5.0, red_per_1k: 20.0, outlier_min_count: 10, outlier_factor: 4.0 }
    }
}

impl Thresholds {
    /// Defaults with any `"misfire_thresholds"` overrides from config.json.
    pub fn from_config(cfg: &Map<String, Value>) -> Self {
        let mut t = Thresholds::default();
        if let Some(o) = cfg.get("misfire_thresholds").and_then(Value::as_object) {
            let f = |k: &str, d: f64| o.get(k).and_then(Value::as_f64).filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(d);
            t.min_revs = f("min_revs", t.min_revs);
            t.amber_per_1k = f("amber_per_1k", t.amber_per_1k);
            t.red_per_1k = f("red_per_1k", t.red_per_1k);
            t.outlier_min_count = f("outlier_min_count", t.outlier_min_count as f64) as u32;
            t.outlier_factor = f("outlier_factor", t.outlier_factor);
        }
        t
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Neutral,
    Amber,
    Red,
    /// The car reported a unit other than counts, so the numbers can't be judged.
    Units,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Assessment {
    pub total: u32,
    /// Misfires per 1,000 revs this drive; None until revolutions are known.
    pub per_1k_revs: Option<f64>,
    pub revs: f64,
    pub level: Level,
    /// Cylinder that's out of line with the others, if any.
    pub outlier: Option<u8>,
    pub units_ok: bool,
    pub reasons: Vec<String>,
}

/// Misfires per 1,000 revolutions.
pub fn rate_per_1k(total: u32, revs: f64) -> Option<f64> {
    if revs <= 0.0 {
        return None;
    }
    Some((total as f64 * 1000.0 / revs * 100.0).round() / 100.0)
}

/// Count engine revolutions from RPM samples (trapezoids between samples).
#[derive(Debug, Clone, Default)]
pub struct RevCounter {
    pub revs: f64,
    last: Option<(f64, f64)>,
}

impl RevCounter {
    /// Gaps longer than this aren't bridged (adapter dropout, key off).
    pub const MAX_GAP_S: f64 = 5.0;

    pub fn add(&mut self, t: f64, rpm: f64) {
        if !rpm.is_finite() || rpm < 0.0 {
            return;
        }
        if let Some((t0, r0)) = self.last {
            let dt = t - t0;
            if dt > 0.0 && dt <= Self::MAX_GAP_S {
                self.revs += (r0 + rpm) / 2.0 / 60.0 * dt;
            }
        }
        self.last = Some((t, rpm));
    }
}

/// How worried to be about these counts after `revs` engine revolutions.
pub fn assess(cyls: &[Cylinder], revs: f64, th: &Thresholds) -> Assessment {
    let total: u32 = cyls.iter().filter_map(|c| c.current).sum();
    let per_1k = rate_per_1k(total, revs);
    let units_ok = cyls.iter().all(Cylinder::units_ok);
    let mut reasons = Vec::new();
    let mut level = Level::Neutral;
    let mut outlier = None;
    if !units_ok {
        let bad: Vec<String> =
            cyls.iter().filter(|c| !c.units_ok()).map(|c| format!("cyl {} 0x{:02X}", c.cyl, c.uasid.unwrap_or(0))).collect();
        reasons.push(format!("Car reported misfire values in an unexpected unit ({}), not counts; not judged.", bad.join(", ")));
        return Assessment { total, per_1k_revs: per_1k, revs, level: Level::Units, outlier, units_ok, reasons };
    }
    // One cylinder far ahead of the rest.
    for c in cyls {
        let Some(n) = c.current else { continue };
        let others: Vec<f64> = cyls.iter().filter(|o| o.cyl != c.cyl).filter_map(|o| o.current).map(|v| v as f64).collect();
        if others.is_empty() {
            continue;
        }
        let avg = (others.iter().sum::<f64>() / others.len() as f64).max(1.0);
        if n >= th.outlier_min_count && n as f64 >= th.outlier_factor * avg {
            outlier = Some(c.cyl);
            level = Level::Amber;
            reasons.push(format!("Cylinder {} has {n} misfires vs about {:.0} on the others.", c.cyl, avg));
            break;
        }
    }
    if let Some(rate) = per_1k {
        if revs >= th.min_revs {
            if rate >= th.red_per_1k {
                level = Level::Red;
                reasons.push(format!("{rate} misfires per 1,000 revs: approaching the range where the ECU sets P030x."));
            } else if rate >= th.amber_per_1k {
                level = Level::Amber;
                reasons.push(format!("{rate} misfires per 1,000 revs is higher than a healthy engine shows."));
            }
        }
    }
    if level == Level::Neutral {
        reasons.push(if total == 0 {
            "No misfires counted this drive.".into()
        } else {
            format!("{total} sporadic misfire(s) this drive: normal for a healthy engine.")
        });
    }
    Assessment { total, per_1k_revs: per_1k, revs: (revs * 10.0).round() / 10.0, level, outlier, units_ok, reasons }
}

/// Cells for the drive log: cyl1..cylN current counts, total, rate, units flag.
pub fn csv_cells(cyls: &[Cylinder], a: &Assessment, n_cyl: usize) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for i in 1..=n_cyl {
        let v = cyls.iter().find(|c| c.cyl as usize == i).and_then(|c| c.current).map(|v| v.to_string()).unwrap_or_default();
        out.push((format!("misfire_cyl{i}"), v));
    }
    out.push(("misfire_total".into(), a.total.to_string()));
    out.push(("misfire_per_1k_revs".into(), a.per_1k_revs.map(crate::util::py_float).unwrap_or_default()));
    out.push(("misfire_units".into(), if a.units_ok { "counts".into() } else { "UNEXPECTED_UASID".into() }));
    out
}

pub fn to_json(cyls: &[Cylinder], a: &Assessment) -> Value {
    json!({"cylinders": cyls, "assessment": a})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cyls(counts: &[u32]) -> Vec<Cylinder> {
        counts
            .iter()
            .enumerate()
            .map(|(i, &n)| Cylinder { cyl: i as u8 + 1, current: Some(n), average: Some(0), uasid: Some(UASID_COUNTS) })
            .collect()
    }

    #[test]
    fn parses_mode06_records_and_cylinders() {
        // 46 | A2 0B 24 0001 0000 FFFF | A2 0C 24 0003 0000 FFFF
        let p = crate::util::from_hex("46A20B2400010000FFFFA20C2400030000FFFF").unwrap();
        let r = parse_records(&p);
        assert_eq!(r.len(), 2);
        assert_eq!(r[1], Record { mid: 0xA2, tid: 0x0C, uasid: 0x24, value: 3, min: 0, max: 0xFFFF });
        let c = cylinders(&r);
        assert_eq!(c, vec![Cylinder { cyl: 1, current: Some(3), average: Some(1), uasid: Some(0x24) }]);
        assert_eq!(supported_mids(&crate::util::from_hex("46A0F8000000").unwrap(), 0xA0), vec![0xA1, 0xA2, 0xA3, 0xA4, 0xA5]);
        assert!(parse_records(&[0x41, 0x0C]).is_empty());
    }

    #[test]
    fn rate_per_thousand_revs() {
        assert_eq!(rate_per_1k(3, 30_000.0), Some(0.1));
        assert_eq!(rate_per_1k(40, 2_000.0), Some(20.0));
        assert_eq!(rate_per_1k(5, 0.0), None);
        let mut rc = RevCounter::default();
        rc.add(0.0, 600.0);
        rc.add(60.0, 600.0); // gap > 5 s: not bridged
        rc.add(61.0, 1200.0);
        rc.add(62.0, 1200.0);
        // 1 s from 600 to 1200 (avg 900 rpm = 15 rev) + 1 s at 1200 (20 rev)
        assert!((rc.revs - 35.0).abs() < 1e-9, "{}", rc.revs);
    }

    #[test]
    fn healthy_engine_with_a_few_misfires_is_neutral() {
        let th = Thresholds::default();
        // 37-minute drive at ~1,800 rpm average = ~66,600 revs, 3 misfires.
        let a = assess(&cyls(&[0, 2, 0, 1]), 66_600.0, &th);
        assert_eq!(a.level, Level::Neutral);
        assert_eq!(a.total, 3);
        assert!(a.per_1k_revs.unwrap() < 0.1);
        // early in a drive, even a handful is not judged
        assert_eq!(assess(&cyls(&[2, 2, 1, 0]), 500.0, &th).level, Level::Neutral);
    }

    #[test]
    fn elevated_rate_is_amber_and_high_rate_is_red() {
        let th = Thresholds::default();
        assert_eq!(assess(&cyls(&[20, 20, 20, 20]), 10_000.0, &th).level, Level::Amber); // 8 / 1k
        let red = assess(&cyls(&[60, 50, 55, 60]), 10_000.0, &th); // 22.5 / 1k
        assert_eq!(red.level, Level::Red);
        assert!(red.reasons[0].contains("P030x") || red.reasons.iter().any(|r| r.contains("P030x")));
    }

    #[test]
    fn one_bad_cylinder_is_amber_even_at_low_rate() {
        let th = Thresholds::default();
        let a = assess(&cyls(&[1, 14, 0, 1]), 100_000.0, &th); // 0.16 / 1k overall
        assert_eq!(a.level, Level::Amber);
        assert_eq!(a.outlier, Some(2));
        // below the floor it's still noise
        assert_eq!(assess(&cyls(&[0, 6, 0, 0]), 100_000.0, &th).level, Level::Neutral);
        // evenly spread counts are not an outlier
        assert_eq!(assess(&cyls(&[12, 14, 11, 13]), 100_000.0, &th).outlier, None);
    }

    #[test]
    fn unexpected_units_are_flagged_not_shown_as_counts() {
        let mut c = cyls(&[0, 1, 0, 0]);
        c[2].uasid = Some(0x01);
        let a = assess(&c, 50_000.0, &Thresholds::default());
        assert_eq!(a.level, Level::Units);
        assert!(!a.units_ok);
        assert!(a.reasons[0].contains("0x01"));
        let cells = csv_cells(&c, &a, 4);
        assert_eq!(cells.last().unwrap(), &("misfire_units".to_string(), "UNEXPECTED_UASID".to_string()));
    }

    #[test]
    fn csv_cells_layout() {
        let c = cyls(&[0, 2, 0, 1]);
        let a = assess(&c, 30_000.0, &Thresholds::default());
        let cells = csv_cells(&c, &a, 4);
        let names: Vec<&str> = cells.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            names,
            ["misfire_cyl1", "misfire_cyl2", "misfire_cyl3", "misfire_cyl4", "misfire_total", "misfire_per_1k_revs", "misfire_units"]
        );
        assert_eq!(cells[1].1, "2");
        assert_eq!(cells[4].1, "3");
        assert_eq!(cells[5].1, "0.1");
        assert_eq!(cells[6].1, "counts");
    }

    #[test]
    fn thresholds_from_config() {
        let cfg: Map<String, Value> =
            serde_json::from_value(json!({"misfire_thresholds": {"red_per_1k": 30, "amber_per_1k": "x"}})).unwrap();
        let t = Thresholds::from_config(&cfg);
        assert_eq!(t.red_per_1k, 30.0);
        assert_eq!(t.amber_per_1k, 5.0);
    }
}
