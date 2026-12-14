//! Readings this app knows how to request and decode.
//!
//! `confirmed: false` marks forum-sourced readings that were found on 10th-gen
//! Civics / a 2020 Accord and have not been verified on an 11th-gen Si yet. Run
//! `0bidii discover` on your car to see which ones answer with sane values.

use serde_json::{json, Value};

use crate::util::round_to;

pub const KPA_TO_PSI: f64 = 0.145038;

pub fn c_to_f(c: f64) -> f64 {
    round_to(c * 9.0 / 5.0 + 32.0, 1)
}

fn u16_(d: &[u8]) -> Option<f64> {
    Some((((*d.first()? as u16) << 8) | *d.get(1)? as u16) as f64)
}

fn b(d: &[u8], i: usize) -> Option<f64> {
    d.get(i).map(|x| *x as f64)
}

pub type Decode = fn(&[u8]) -> Option<f64>;

/// The request that fetches a reading: (service, PID bytes, target).
pub type RequestKey = (u8, Vec<u8>, &'static str);

#[derive(Clone)]
pub struct Reading {
    pub key: &'static str,
    pub name: &'static str,
    pub unit: &'static str,
    pub service: u8,
    pub pid: &'static [u8],
    pub decode: Decode,
    /// Number of data bytes (mode 01 only; lets us batch several PIDs per request).
    pub length: Option<usize>,
    pub target: &'static str,
    pub source: &'static str,
    pub confirmed: bool,
    pub note: &'static str,
}

impl Reading {
    pub fn request(&self) -> RequestKey {
        (self.service, self.pid.to_vec(), self.target)
    }

    pub fn request_hex(&self) -> String {
        format!("{:02X}{}", self.service, crate::util::hex_upper(self.pid))
    }

    pub fn is_standard(&self) -> bool {
        self.source.starts_with("SAE")
    }

    pub fn describe(&self) -> Value {
        json!({
            "key": self.key,
            "name": self.name,
            "unit": self.unit,
            "request": self.request_hex(),
            "source": self.source,
            "confirmed_on_11th_gen": self.confirmed,
            "note": self.note,
        })
    }
}

const SAE: &str = "SAE J1979 standard";
const FORUM: &str = "CivicX forum (10th-gen Civic)";

const fn std_(key: &'static str, name: &'static str, unit: &'static str, pid: &'static [u8], length: usize, decode: Decode) -> Reading {
    Reading { key, name, unit, service: 0x01, pid, decode, length: Some(length), target: "ecm", source: SAE, confirmed: true, note: "" }
}

#[allow(clippy::too_many_arguments)]
const fn forum(
    key: &'static str,
    name: &'static str,
    unit: &'static str,
    service: u8,
    pid: &'static [u8],
    decode: Decode,
    source: &'static str,
    confirmed: bool,
    note: &'static str,
) -> Reading {
    Reading { key, name, unit, service, pid, decode, length: None, target: "ecm", source, confirmed, note }
}

/// Give a forum mode-01 reading its full reply length so it can ride in a multi-PID request.
const fn sized(mut r: Reading, length: usize) -> Reading {
    r.length = Some(length);
    r
}

/// Commanded / actual boost from PID 70 (kPa absolute). `bit` = the support bit in byte A,
/// `at` = where the 2-byte value starts.
fn boost70(d: &[u8], bit: u8, at: usize) -> Option<f64> {
    if d.first()? & bit == 0 {
        return None;
    }
    Some(round_to(u16_(d.get(at..)?)? * 0.03125, 1))
}

fn pct(d: &[u8]) -> Option<f64> {
    Some(round_to(b(d, 0)? * 100.0 / 255.0, 1))
}

fn trim(d: &[u8]) -> Option<f64> {
    Some(round_to((b(d, 0)? - 128.0) * 100.0 / 128.0, 1))
}

pub static READINGS: &[Reading] = &[
    // --- engine basics
    std_("rpm", "Engine speed", "rpm", &[0x0C], 2, |d| Some(u16_(d)? / 4.0)),
    std_("speed_mph", "Vehicle speed", "mph", &[0x0D], 1, |d| Some(round_to(b(d, 0)? * 0.621371, 1))),
    std_("load_pct", "Calculated engine load", "%", &[0x04], 1, pct),
    std_("abs_load_pct", "Absolute load", "%", &[0x43], 2, |d| Some(round_to(u16_(d)? * 100.0 / 255.0, 1))),
    std_("throttle_pct", "Throttle position", "%", &[0x11], 1, pct),
    std_("pedal_pct", "Accelerator pedal position D", "%", &[0x49], 1, pct),
    std_("cmd_throttle_pct", "Commanded throttle actuator", "%", &[0x4C], 1, pct),
    std_("timing_deg", "Ignition timing advance", "deg", &[0x0E], 1, |d| Some(b(d, 0)? / 2.0 - 64.0)),
    std_("runtime_s", "Time since engine start", "s", &[0x1F], 2, u16_),
    // --- air / boost
    std_("map_kpa", "Manifold absolute pressure", "kPa", &[0x0B], 1, |d| b(d, 0)),
    std_("baro_kpa", "Barometric pressure", "kPa", &[0x33], 1, |d| b(d, 0)),
    std_("maf_gs", "Mass air flow", "g/s", &[0x10], 2, |d| Some(u16_(d)? / 100.0)),
    std_("boost_cmd_kpa", "Commanded boost pressure (absolute)", "kPa", &[0x70], 10, |d| boost70(d, 0x01, 1)),
    std_("boost_act_kpa", "Actual boost pressure (absolute)", "kPa", &[0x70], 10, |d| boost70(d, 0x02, 3)),
    // --- fueling
    std_("stft_pct", "Short-term fuel trim (bank 1)", "%", &[0x06], 1, trim),
    std_("ltft_pct", "Long-term fuel trim (bank 1)", "%", &[0x07], 1, trim),
    std_("rail_psi", "Fuel rail pressure (direct injection)", "psi", &[0x23], 2, |d| {
        Some((u16_(d)? * 10.0 * KPA_TO_PSI).round_ties_even())
    }),
    std_("lambda_cmd", "Commanded lambda (1.00 = stoich)", "lambda", &[0x44], 2, |d| Some(round_to(u16_(d)? / 32768.0, 3))),
    std_("o2_lambda", "Wideband O2 lambda (B1S1)", "lambda", &[0x24], 4, |d| Some(round_to(u16_(d)? * 2.0 / 65536.0, 3))),
    std_("o2_lambda_wb", "Wideband O2 lambda (B1S1, current-type sensor)", "lambda", &[0x34], 4, |d| {
        Some(round_to(u16_(d)? * 2.0 / 65536.0, 3))
    }),
    std_("o2_s2_v", "Downstream O2 voltage (B1S2, catalyst health)", "V", &[0x15], 2, |d| Some(round_to(b(d, 0)? / 200.0, 3))),
    std_("fuel_rate_lph", "Engine fuel rate", "L/h", &[0x5E], 2, |d| Some(round_to(u16_(d)? / 20.0, 2))),
    std_("fuel_level_pct", "Fuel level", "%", &[0x2F], 1, pct),
    // --- temps / electrical
    std_("coolant_f", "Coolant temp (standard PID)", "F", &[0x05], 1, |d| Some(c_to_f(b(d, 0)? - 40.0))),
    std_("iat_std_f", "Intake air temp (standard PID)", "F", &[0x0F], 1, |d| Some(c_to_f(b(d, 0)? - 40.0))),
    std_("cat_temp_f", "Catalyst temp (B1S1)", "F", &[0x3C], 2, |d| Some(c_to_f(u16_(d)? / 10.0 - 40.0))),
    std_("module_v", "Control module voltage", "V", &[0x42], 2, |d| Some(round_to(u16_(d)? / 1000.0, 2))),
    std_("ambient_f", "Ambient air temp", "F", &[0x46], 1, |d| Some(c_to_f(b(d, 0)? - 40.0))),
    std_("oil_temp_f", "Engine oil temp", "F", &[0x5C], 1, |d| Some(c_to_f(b(d, 0)? - 40.0))),
    // --- Honda-friendly temps the forums found (multi-sensor PIDs 67/68)
    sized(
        forum(
            "ect_f",
            "Coolant temp (ECT, sensor 1)",
            "F",
            0x01,
            &[0x67],
            |d| Some(c_to_f(b(d, 1)? - 40.0)),
            FORUM,
            true,
            "Confirmed vs. an Autel scanner on a 10th-gen Civic. Formula B-40 C.",
        ),
        3,
    ),
    sized(
        forum(
            "iat1_f",
            "Intake air temp, sensor 1 (pre-turbo)",
            "F",
            0x01,
            &[0x68],
            |d| Some(c_to_f(b(d, 1)? - 40.0)),
            FORUM,
            true,
            "Confirmed vs. an Autel scanner on a 10th-gen Civic. Formula B-40 C.",
        ),
        7,
    ),
    sized(
        forum(
            "iat2_f",
            "Intake air temp, sensor 2 (maybe post-intercooler)",
            "F",
            0x01,
            &[0x68],
            |d| {
                let v = *d.get(2)?;
                if v == 0x00 || v == 0xFF {
                    None
                } else {
                    Some(c_to_f(v as f64 - 40.0))
                }
            },
            FORUM,
            false,
            "Byte C of PID 68. Should track sensor 1 at idle and climb under boost if it's the post-intercooler sensor.",
        ),
        7,
    ),
    sized(
        forum(
            "iat3_f",
            "Intake air temp, sensor 3 (maybe post-intercooler)",
            "F",
            0x01,
            &[0x68],
            |d| {
                let v = *d.get(3)?;
                if v == 0x00 || v == 0xFF {
                    None
                } else {
                    Some(c_to_f(v as f64 - 40.0))
                }
            },
            FORUM,
            false,
            "Byte D of PID 68. A ScanGauge code on the forum may point here instead of byte C.",
        ),
        7,
    ),
    // --- manufacturer (mode 22)
    forum(
        "knock_control",
        "Knock control (K.Con)",
        "-",
        0x22,
        &[0x26, 0x62],
        |d| Some(round_to(b(d, 0)? * 1.99 / 255.0, 2)),
        "CivicX forum (2020 Accord 2.0T)",
        false,
        "Unverified on Civic: one Civic owner saw it stuck at 2.99. Lower is better (~0.5 is typical tuned).",
    ),
];

pub fn by_key(key: &str) -> Option<&'static Reading> {
    READINGS.iter().find(|r| r.key == key)
}

/// Computes a derived value from a lookup of the readings it needs.
pub type Calc = fn(&dyn Fn(&str) -> f64) -> f64;

/// A value computed from other readings.
pub struct Derived {
    pub key: &'static str,
    pub name: &'static str,
    pub unit: &'static str,
    pub needs: &'static [&'static str],
    pub calc: Calc,
}

pub static DERIVED: &[Derived] = &[
    Derived {
        key: "boost_psi",
        name: "Boost (MAP minus barometric)",
        unit: "psi",
        needs: &["map_kpa", "baro_kpa"],
        calc: |v| round_to((v("map_kpa") - v("baro_kpa")) * KPA_TO_PSI, 1),
    },
    Derived {
        key: "total_trim_pct",
        name: "Total fuel trim (short + long term)",
        unit: "%",
        needs: &["stft_pct", "ltft_pct"],
        calc: |v| round_to(v("stft_pct") + v("ltft_pct"), 1),
    },
    Derived {
        key: "lambda_err",
        name: "Lambda error (measured minus commanded)",
        unit: "lambda",
        needs: &["o2_lambda", "lambda_cmd"],
        calc: |v| round_to(v("o2_lambda") - v("lambda_cmd"), 3),
    },
];

pub fn derived(key: &str) -> Option<&'static Derived> {
    DERIVED.iter().find(|d| d.key == key)
}

pub fn derived_keys() -> Vec<&'static str> {
    DERIVED.iter().map(|d| d.key).collect()
}

/// What the live dashboard and default logs show, in order.
pub static DEFAULT_KEYS: &[&str] = &[
    "rpm",
    "speed_mph",
    "load_pct",
    "throttle_pct",
    "map_kpa",
    "baro_kpa",
    "timing_deg",
    "stft_pct",
    "ltft_pct",
    "lambda_cmd",
    "o2_lambda",
    "rail_psi",
    "ect_f",
    "coolant_f",
    "iat1_f",
    "iat2_f",
    "iat3_f",
    "cat_temp_f",
    "module_v",
    "knock_control",
];

/// DEFAULT_KEYS plus the derived values.
pub fn default_with_derived() -> Vec<String> {
    DEFAULT_KEYS.iter().chain(DERIVED.iter().map(|d| &d.key)).map(|s| s.to_string()).collect()
}

pub fn is_known(key: &str) -> bool {
    by_key(key).is_some() || derived(key).is_some()
}

pub fn unit_of(key: &str) -> &'static str {
    by_key(key).map(|r| r.unit).or_else(|| derived(key).map(|d| d.unit)).unwrap_or("")
}

pub fn name_of(key: &str) -> String {
    by_key(key).map(|r| r.name).or_else(|| derived(key).map(|d| d.name)).map(str::to_string).unwrap_or_else(|| key.to_string())
}

/// Turn a 2-byte trouble code into the familiar P0301-style string.
pub fn decode_dtc(a: u8, b: u8) -> String {
    let letter = b"PCBU"[(a >> 6) as usize] as char;
    format!("{letter}{}{:X}{:X}{:X}", (a >> 4) & 0x3, a & 0xF, b >> 4, b & 0xF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dtc_decoding() {
        assert_eq!(decode_dtc(0x03, 0x01), "P0301");
        assert_eq!(decode_dtc(0x40, 0x35), "C0035");
        assert_eq!(decode_dtc(0xC1, 0x00), "U0100");
    }

    #[test]
    fn decoders_survive_short_data() {
        for r in READINGS {
            assert_eq!((r.decode)(&[]), None, "{}", r.key);
        }
        assert_eq!((by_key("rpm").unwrap().decode)(&[0x0B, 0xB8]), Some(750.0));
        assert_eq!((by_key("iat2_f").unwrap().decode)(&[3, 55, 0, 0]), None);
    }
}
