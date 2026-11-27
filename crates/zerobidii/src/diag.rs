//! Diagnostics beyond live data, all read-only: Mode 06 misfire counters, readiness monitors
//! (PID 01 since codes were cleared, PID 41 this drive cycle), pending/stored/permanent codes
//! and the ECU software version (Mode 09 calibration ID and CVN).
//!
//! Nothing here clears, resets or writes. Every request goes through `Elm327::query`, which
//! only sends read-only services.

use std::time::Duration;

use serde_json::{json, Value};

use crate::error::Result;
use crate::misfire::{self, Cylinder};
use crate::session::Conn;
use crate::util;

/// Readiness monitors for a spark-ignition engine, in SAE J1979 bit order (bytes C/D).
const SPARK_MONITORS: [&str; 8] =
    ["catalyst", "heated_catalyst", "evap", "secondary_air", "ac_refrigerant", "o2_sensor", "o2_heater", "egr_vvt"];
/// Continuous monitors (byte B bits 0-2).
const CONTINUOUS: [&str; 3] = ["misfire", "fuel_system", "components"];

/// Decode PID 01 (`since_clear`) or PID 41 (this drive cycle) data bytes A-D.
pub fn decode_readiness(d: &[u8], this_cycle: bool) -> Option<Value> {
    if d.len() < 4 {
        return None;
    }
    let (a, b, c, dd) = (d[0], d[1], d[2], d[3]);
    let mut monitors = Vec::new();
    for (i, name) in CONTINUOUS.iter().enumerate() {
        if b & (1 << i) != 0 {
            monitors.push(json!({"name": name, "complete": b & (1 << (i + 4)) == 0}));
        }
    }
    let compression = b & 0x08 != 0;
    if !compression {
        for (i, name) in SPARK_MONITORS.iter().enumerate() {
            if c & (1 << i) != 0 {
                monitors.push(json!({"name": name, "complete": dd & (1 << i) == 0}));
            }
        }
    }
    let incomplete: Vec<&Value> = monitors.iter().filter(|m| m["complete"] == false).map(|m| &m["name"]).collect();
    let mut out = json!({
        "monitors": monitors,
        "incomplete": incomplete,
        "engine": if compression { "compression" } else { "spark" },
    });
    if !this_cycle {
        out["mil"] = json!(a & 0x80 != 0);
        out["dtc_count"] = json!(a & 0x7F);
    }
    Some(out)
}

/// ASCII records out of a Mode 09 reply: `49 <pid> <count> <records...>`.
pub fn decode_calids(payload: &[u8]) -> Vec<String> {
    if payload.len() < 3 || payload[0] != 0x49 || payload[1] != 0x04 {
        return vec![];
    }
    payload[3..]
        .chunks(16)
        .map(|c| c.iter().filter(|b| b.is_ascii_graphic() || **b == b' ').map(|&b| b as char).collect::<String>().trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn decode_cvns(payload: &[u8]) -> Vec<String> {
    if payload.len() < 3 || payload[0] != 0x49 || payload[1] != 0x06 {
        return vec![];
    }
    payload[3..].chunks_exact(4).map(util::hex_upper).collect()
}

impl Conn {
    fn mode01_data(&mut self, pid: u8) -> Option<Vec<u8>> {
        let replies = self.elm.query(0x01, &[pid], "ecm", Some(Duration::from_millis(1500))).ok()?;
        replies.into_iter().find(|r| r.positive() && r.payload.len() > 2 && r.payload[1] == pid).map(|r| r.payload[2..].to_vec())
    }

    /// Readiness since codes were cleared (PID 01) and for this drive cycle (PID 41).
    pub fn readiness(&mut self) -> Value {
        let since = if self.supported.contains(&0x01) { self.mode01_data(0x01) } else { None };
        let cycle = if self.supported.contains(&0x41) { self.mode01_data(0x41) } else { None };
        json!({
            "since_clear": since.as_deref().and_then(|d| decode_readiness(d, false)),
            "this_cycle": cycle.as_deref().and_then(|d| decode_readiness(d, true)),
        })
    }

    /// Per-cylinder misfire counters, or None when the car doesn't offer them.
    pub fn misfires(&mut self) -> Option<Vec<Cylinder>> {
        if self.misfire_mids.is_none() {
            let mids = self
                .elm
                .query(0x06, &[0xA0], "ecm", Some(Duration::from_secs(2)))
                .ok()
                .and_then(|rs| rs.into_iter().find(|r| r.positive()))
                .map(|r| misfire::supported_mids(&r.payload, 0xA0))
                .unwrap_or_default();
            self.misfire_mids =
                Some(mids.into_iter().filter(|m| (misfire::FIRST_CYL_MID..misfire::FIRST_CYL_MID + 12).contains(m)).collect());
        }
        let mids = self.misfire_mids.clone().unwrap_or_default();
        if mids.is_empty() {
            return None;
        }
        let mut records = Vec::new();
        for mid in mids {
            if let Ok(rs) = self.elm.query(0x06, &[mid], "ecm", Some(Duration::from_secs(2))) {
                for r in rs.iter().filter(|r| r.positive()) {
                    records.extend(misfire::parse_records(&r.payload).into_iter().filter(|x| x.mid == mid));
                }
            }
        }
        let cyls = misfire::cylinders(&records);
        if cyls.is_empty() {
            None
        } else {
            Some(cyls)
        }
    }

    /// ECU software version: calibration IDs (09 04) and verification numbers (09 06).
    pub fn calibration(&mut self) -> Value {
        let mut get = |pid: u8| {
            self.elm
                .query(0x09, &[pid], "ecm", Some(Duration::from_secs(3)))
                .ok()
                .and_then(|rs| rs.into_iter().find(|r| r.positive() && r.payload.get(1) == Some(&pid)))
                .map(|r| r.payload)
        };
        let calids = get(0x04).map(|p| decode_calids(&p)).unwrap_or_default();
        let cvns = get(0x06).map(|p| decode_cvns(&p)).unwrap_or_default();
        json!({"calibration_ids": calids, "cvns": cvns})
    }

    /// Everything above plus stored/pending/permanent codes, stamped with the time.
    pub fn diagnostics(&mut self) -> Result<Value> {
        let codes = self.trouble_codes()?;
        let readiness = self.readiness();
        let misfires = self.misfires();
        let cal = self.calibration();
        Ok(json!({
            "time": util::now_iso_seconds(),
            "codes": {"stored": codes["stored"], "pending": codes["pending"], "permanent": codes["permanent"]},
            "readiness": readiness,
            "misfires": misfires,
            "calibration": cal,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readiness_bits() {
        // MIL off, 0 codes; continuous monitors all present + done; catalyst/evap/O2/heater present, catalyst + O2 not done
        let r = decode_readiness(&[0x00, 0x07, 0x65, 0x21], false).unwrap();
        assert_eq!(r["mil"], false);
        assert_eq!(r["engine"], "spark");
        assert_eq!(r["incomplete"], json!(["catalyst", "o2_sensor"]));
        assert_eq!(r["monitors"].as_array().unwrap().len(), 7);
        let r = decode_readiness(&[0x81, 0x17, 0x01, 0x00], false).unwrap();
        assert_eq!(r["mil"], true);
        assert_eq!(r["dtc_count"], 1);
        assert_eq!(r["incomplete"], json!(["misfire"]));
        assert!(decode_readiness(&[0x00, 0x07], true).is_none());
    }

    #[test]
    fn calibration_ids_and_cvns() {
        let mut p = vec![0x49, 0x04, 0x01];
        let mut cal = b"37805-6CT-A110".to_vec();
        cal.resize(16, 0);
        p.extend(cal);
        assert_eq!(decode_calids(&p), vec!["37805-6CT-A110"]);
        assert_eq!(decode_cvns(&[0x49, 0x06, 0x01, 0x1A, 0x2B, 0x3C, 0x4D]), vec!["1A2B3C4D"]);
        assert!(decode_calids(&[0x49, 0x02, 0x01]).is_empty());
    }
}
