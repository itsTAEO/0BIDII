//! Hunt for Honda's real oil-life number. Read-only.
//!
//! Honda's Maintenance Minder % lives somewhere in the engine computer or the gauge
//! cluster as a manufacturer data identifier (DID). Nobody has published where it is for
//! the 11th-gen Civic, so this finds it in three steps:
//!
//! 1. [`sweep`] reads every DID from a module. Only ever sends "22 <hi> <lo>": no session
//!    changes, no security access, nothing that writes. Resumable, and it stops if the
//!    battery sags (a long sweep is done with ignition ON, engine OFF).
//! 2. [`snapshot`] re-reads just the DIDs that answered, noting what the dash says.
//! 3. [`rank`], with snapshots at 2+ different dash readings, scores every byte and 16-bit
//!    word against the dash % under common scalings. A byte that equals the dash % every
//!    time is almost certainly it.
//!
//! Candidate modules (29-bit Honda diagnostic IDs, per the openpilot project's Honda ECU
//! list): PGM-FI engine computer 18DA10F1, gauge cluster 18DA60F1. The 11-bit 7E0 also
//! reaches the engine computer.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::reader::Reader;
use super::store::Recipe;
use crate::error::{Error, Result};
use crate::util::{from_hex, hex_upper, py_repr, round_to, unix_now};

pub const MODULES: &[(&str, &str)] = &[("engine", "18DA10F1"), ("meter", "18DA60F1"), ("engine-11bit", "7E0")];

pub const BATTERY_FLOOR_V: f64 = 12.2;
pub const CHECK_BATTERY_EVERY: u64 = 200;
/// this many timeouts in a row = the module isn't there
pub const GIVE_UP_AFTER_SILENT: u32 = 64;
pub const SAVE_EVERY: u64 = 100;

/// (name, function)
/// A scaling from a raw byte/word to a percentage.
pub type Scale = fn(u32) -> f64;

pub const SCALES: &[(&str, Scale)] = &[
    ("byte = %", |x| x as f64),
    ("byte x 100/255", |x| x as f64 * 100.0 / 255.0),
    ("byte / 2", |x| x as f64 / 2.0),
    ("word / 10", |x| x as f64 / 10.0),
    ("word / 100", |x| x as f64 / 100.0),
    ("word x 100/65535", |x| x as f64 * 100.0 / 65535.0),
];

pub fn scale(name: &str) -> Option<Scale> {
    SCALES.iter().find(|(n, _)| *n == name).map(|(_, f)| *f)
}

static H11: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^7[0-9A-F]{2}$").unwrap());
static H29: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^18DA[0-9A-F]{2}F1$").unwrap());

/// Only plain diagnostic request headers: 11-bit 7xx or 29-bit 18DAxxF1.
pub fn check_header(h: &str) -> Result<String> {
    let h = h.trim().to_uppercase().replace(' ', "");
    if MODULES.iter().any(|(_, v)| *v == h) || H11.is_match(&h) || H29.is_match(&h) {
        return Ok(h);
    }
    Err(Error::value(format!("Not a diagnostic header this tool will use: {}", py_repr(&h))))
}

pub fn module_header(name_or_header: &str) -> Result<String> {
    let h = MODULES.iter().find(|(k, _)| *k == name_or_header).map(|(_, v)| *v).unwrap_or(name_or_header);
    check_header(h)
}

#[derive(Debug, Clone)]
pub struct SweepResult {
    pub header: String,
    /// DID -> hex payload
    pub found: BTreeMap<u16, String>,
    /// where to resume
    pub next_did: u32,
    pub finished: bool,
    pub stopped_reason: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SweepState {
    pub header: String,
    pub next: u32,
    pub end: u32,
    pub finished: bool,
    pub found: BTreeMap<String, String>,
}

fn state_path(folder: &Path, header: &str) -> PathBuf {
    folder.join(format!("sweep-{header}.json"))
}

pub fn load_sweep(folder: &Path, header: &str) -> Option<SweepState> {
    serde_json::from_str(&fs::read_to_string(state_path(folder, header)).ok()?).ok()
}

fn save(folder: &Path, header: &str, found: &BTreeMap<u16, String>, nxt: u32, end: u32, finished: bool) {
    let _ = fs::create_dir_all(folder);
    let st = SweepState {
        header: header.into(),
        next: nxt,
        end,
        finished,
        found: found.iter().map(|(k, v)| (format!("{k:04X}"), v.clone())).collect(),
    };
    let _ = fs::write(state_path(folder, header), serde_json::to_string_pretty(&st).unwrap_or_default());
}

/// Read every DID from start..end on one module, saving progress as it goes.
pub fn sweep(
    r: &dyn Reader,
    header: &str,
    folder: &Path,
    start: u16,
    end: u16,
    mut progress: impl FnMut(u32, u32, usize),
    should_stop: impl Fn() -> bool,
) -> Result<SweepResult> {
    let header = check_header(header)?;
    let (start, end) = (start as u32, end as u32);
    let prev = load_sweep(folder, &header);
    let mut found: BTreeMap<u16, String> = prev
        .as_ref()
        .map(|p| p.found.iter().filter_map(|(k, v)| Some((u16::from_str_radix(k, 16).ok()?, v.clone()))).collect())
        .unwrap_or_default();
    let mut did = match &prev {
        Some(p) if p.end == end => start.max(p.next),
        _ => start,
    };
    let (mut silent, mut n) = (0u32, 0u64);
    while did <= end {
        if should_stop() {
            save(folder, &header, &found, did, end, false);
            return Ok(SweepResult { header, found, next_did: did, finished: false, stopped_reason: Some("stopped by you".into()) });
        }
        if n % CHECK_BATTERY_EVERY == 0 {
            if let Some(v) = r.battery_volts()? {
                if v < BATTERY_FLOOR_V {
                    save(folder, &header, &found, did, end, false);
                    return Ok(SweepResult {
                        header,
                        found,
                        next_did: did,
                        finished: false,
                        stopped_reason: Some(format!(
                            "battery dropped to {v:.1} V (stops below {BATTERY_FLOOR_V} V). Start the engine for a few minutes, then resume"
                        )),
                    });
                }
            }
        }
        let rep = r.read_did(&header, did as u16)?;
        n += 1;
        if rep.timeout {
            silent += 1;
            if silent >= GIVE_UP_AFTER_SILENT && found.is_empty() {
                save(folder, &header, &found, did, end, false);
                let reason = format!("module {header} isn't answering");
                return Ok(SweepResult { header, found, next_did: did, finished: false, stopped_reason: Some(reason) });
            }
        } else {
            silent = 0;
            if rep.ok {
                found.insert(did as u16, hex_upper(&rep.data));
            }
        }
        did += 1;
        if n % SAVE_EVERY == 0 {
            save(folder, &header, &found, did, end, false);
        }
        progress(did, end, found.len());
    }
    save(folder, &header, &found, did, end, true);
    Ok(SweepResult { header, found, next_did: did, finished: true, stopped_reason: None })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub header: String,
    pub t: f64,
    pub dash_pct: f64,
    pub values: BTreeMap<String, String>,
}

/// Re-read the DIDs that answered, tagged with the dash oil life % right now.
pub fn snapshot(r: &dyn Reader, header: &str, dids: &[u16], dash_pct: f64) -> Result<Snapshot> {
    let header = check_header(header)?;
    let mut values = BTreeMap::new();
    for &did in dids {
        let rep = r.read_did(&header, did)?;
        if rep.ok {
            values.insert(format!("{did:04X}"), hex_upper(&rep.data));
        }
    }
    Ok(Snapshot { header, t: unix_now(), dash_pct, values })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub header: String,
    pub did: String,
    pub offset: usize,
    pub width: usize,
    pub scale: String,
    pub values: Vec<f64>,
    pub dash: Vec<f64>,
    pub mean_error: f64,
}

impl Candidate {
    pub fn recipe(&self) -> Recipe {
        Recipe { header: self.header.clone(), did: self.did.clone(), offset: self.offset, width: self.width, scale: self.scale.clone() }
    }
}

/// Score every byte / 16-bit word against the dash % under each scaling. Lower error = better.
///
/// Needs at least two snapshots with different dash %. A position only counts if it
/// changes between snapshots whose dash % differs.
pub fn rank(snaps: &[Snapshot], top: usize) -> Result<Vec<Candidate>> {
    let snaps: Vec<&Snapshot> = snaps.iter().filter(|s| !s.values.is_empty()).collect();
    let distinct: HashSet<u64> = snaps.iter().map(|s| s.dash_pct.to_bits()).collect();
    if distinct.len() < 2 {
        return Err(Error::value("Need snapshots at two or more different dash oil-life readings"));
    }
    let mut dids: Vec<&String> = snaps[0].values.keys().filter(|d| snaps.iter().all(|s| s.values.contains_key(*d))).collect();
    dids.sort();
    let mut out = Vec::new();
    for did in dids {
        let blobs: Vec<Vec<u8>> = snaps.iter().map(|s| from_hex(&s.values[did]).unwrap_or_default()).collect();
        let n = blobs.iter().map(Vec::len).min().unwrap_or(0);
        for off in 0..n {
            for width in [1usize, 2] {
                if off + width > n {
                    continue;
                }
                let raws: Vec<u32> = blobs.iter().map(|b| b[off..off + width].iter().fold(0u32, |a, x| (a << 8) | *x as u32)).collect();
                if raws.iter().collect::<HashSet<_>>().len() < 2 {
                    continue;
                }
                for (name, f) in SCALES {
                    if (width == 1) != name.starts_with("byte") {
                        continue;
                    }
                    let vals: Vec<f64> = raws.iter().map(|x| f(*x)).collect();
                    if vals.iter().any(|v| *v < 0.0 || *v > 100.5) {
                        continue;
                    }
                    let err = vals.iter().zip(&snaps).map(|(v, s)| (v - s.dash_pct).abs()).sum::<f64>() / snaps.len() as f64;
                    out.push(Candidate {
                        header: snaps[0].header.clone(),
                        did: did.clone(),
                        offset: off,
                        width,
                        scale: name.to_string(),
                        values: vals.iter().map(|v| round_to(*v, 1)).collect(),
                        dash: snaps.iter().map(|s| s.dash_pct).collect(),
                        mean_error: round_to(err, 2),
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| a.mean_error.total_cmp(&b.mean_error).then(a.width.cmp(&b.width)));
    out.truncate(top);
    Ok(out)
}

/// Once a candidate is confirmed, this is how Link reads the real number.
pub fn read_with_recipe(r: &dyn Reader, recipe: &Recipe) -> Result<Option<f64>> {
    let did = u16::from_str_radix(&recipe.did, 16).map_err(|_| Error::value("bad DID in recipe"))?;
    let rep = r.read_did(&check_header(&recipe.header)?, did)?;
    if !rep.ok || rep.data.len() < recipe.offset + recipe.width {
        return Ok(None);
    }
    let raw = rep.data[recipe.offset..recipe.offset + recipe.width].iter().fold(0u32, |a, x| (a << 8) | *x as u32);
    let f = scale(&recipe.scale).ok_or_else(|| Error::value(format!("Unknown scale {}", py_repr(&recipe.scale))))?;
    Ok(Some(round_to(f(raw), 1)))
}

pub fn candidate_json(c: &Candidate) -> Value {
    json!(c)
}
