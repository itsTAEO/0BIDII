//! Clearing codes, resetting modules and expert writes, behind safety checks.
//!
//! Every action goes through the same steps:
//!
//! 1. Preflight, read live from the car right before sending:
//!    - vehicle speed is 0 (the car is stopped)
//!    - engine speed is 0 (ignition on, engine off)
//!    - battery is at least 12.0 V (a sagging battery mid-write can corrupt a module)
//!
//!    If a check can't be read, it counts as failed.
//! 2. A typed confirmation word: CLEAR, RESET or WRITE.
//! 3. A backup of codes, freeze frame and readiness before clearing.
//! 4. One single-use WritePermit for exactly one request (see `elm327::WritePermit`).
//! 5. An audit line in ~/0BIDII/service/log.jsonl, refused attempts included.
//!
//! Claude's connector never gets these: only a person at the app or terminal can run them.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::thread::sleep;
use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::elm327::{
    describe_service, negative_response, never_service, parse_header, read_only, write_service, Reply, WritePermit, NEVER_SERVICES,
    WRITE_SERVICES,
};
use crate::error::{Check, Error, Result};
use crate::session::Session;
use crate::util::{self, hex_spaced, py_repr};

pub const MIN_VOLTS: f64 = 12.0;

pub fn confirm_word(action: &str) -> &'static str {
    match action {
        "clear" => "CLEAR",
        "reset" => "RESET",
        _ => "WRITE",
    }
}

/// (name, sub-function, label)
pub const RESET_TYPES: &[(&str, u8, &str)] = &[
    ("hard", 0x01, "Hard reset (like a power cycle)"),
    ("key", 0x02, "Key off/on reset"),
    ("soft", 0x03, "Soft reset (restart the software)"),
];

pub const MODULES: &[(&str, &str)] = &[("ecm", "Engine computer (PCM)"), ("all", "Every module that listens to OBD requests")];

pub fn reset_type(kind: &str) -> Option<(u8, &'static str)> {
    RESET_TYPES.iter().find(|(k, ..)| *k == kind).map(|(_, s, l)| (*s, *l))
}

pub fn module_label(module: &str) -> String {
    MODULES.iter().find(|(k, _)| *k == module).map(|(_, v)| v.to_string()).unwrap_or_else(|| format!("module {module}"))
}

pub const CLEAR_WARNING: &str = "Clearing turns off the check-engine light and erases the stored codes and freeze-frame data. \
It also resets the readiness monitors: until you've driven enough for them to finish (often \
50 to 100 miles of mixed driving), the car will fail an emissions inspection. If the fault is \
still there, the code and the light come back. Permanent codes can't be cleared by any scan \
tool; the car removes them once it confirms the repair.";

fn log_dir(session: &Session) -> Result<PathBuf> {
    let d = session.paths.service();
    fs::create_dir_all(&d)?;
    Ok(d)
}

pub fn audit(session: &Session, event: Value) -> Result<()> {
    let mut line = Map::new();
    line.insert("time".into(), json!(util::now_iso_seconds()));
    if let Value::Object(m) = event {
        line.extend(m);
    }
    let mut f = OpenOptions::new().create(true).append(true).open(log_dir(session)?.join("log.jsonl"))?;
    writeln!(f, "{}", Value::Object(line))?;
    Ok(())
}

/// Newest first.
pub fn history(session: &Session, limit: usize) -> Vec<Value> {
    let Ok(text) = fs::read_to_string(session.paths.service().join("log.jsonl")) else { return vec![] };
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(limit);
    let mut out: Vec<Value> = lines[start..].iter().filter_map(|l| serde_json::from_str(l).ok()).collect();
    out.reverse();
    out
}

/// Read the car right now and report whether it's safe to change anything.
pub fn preflight(session: &Session) -> Result<Vec<Check>> {
    let vals = session.read_keys(&["speed_mph", "rpm"])?;
    let speed = vals.get("speed_mph").copied().flatten();
    let rpm = vals.get("rpm").copied().flatten();
    let volts = session.voltage();
    Ok(vec![
        Check {
            name: "Car stopped".into(),
            ok: speed.is_some_and(|s| s < 0.5),
            detail: match speed {
                None => "couldn't read vehicle speed".into(),
                Some(s) => format!("{s:.0} mph"),
            },
        },
        Check {
            name: "Engine off, ignition on".into(),
            ok: rpm.is_some_and(|r| r < 50.0),
            detail: match rpm {
                None => "couldn't read engine speed".into(),
                Some(r) if r < 50.0 => "engine off".into(),
                Some(r) => format!("engine running at {r:.0} rpm: turn it off, leave the ignition on"),
            },
        },
        Check {
            name: format!("Battery {MIN_VOLTS:.1} V or more"),
            ok: volts.is_some_and(|v| v >= MIN_VOLTS),
            detail: match volts {
                None => "couldn't read battery voltage".into(),
                Some(v) => format!("{v:.1} V"),
            },
        },
    ])
}

fn approve(session: &Session, action: &str, confirm: Option<&str>, service: u8, what: &str) -> Result<WritePermit> {
    if !session.connected() {
        return Err(Error::refused("Not connected to the car."));
    }
    let word = confirm_word(action);
    let checks = preflight(session)?;
    let failed: Vec<&Check> = checks.iter().filter(|c| !c.ok).collect();
    let entry = |result: &str, why: &str| json!({"action": action, "what": what, "checks": checks, "mock": session.is_mock(), "result": result, "why": why});
    if !failed.is_empty() {
        audit(session, entry("refused", "safety check failed"))?;
        let msg = failed.iter().map(|c| format!("{} ({})", c.name, c.detail)).collect::<Vec<_>>().join("; ");
        return Err(Error::ServiceRefused { message: format!("Not safe yet: {msg}"), checks });
    }
    if confirm.unwrap_or("").trim().to_uppercase() != word {
        audit(session, entry("refused", "not confirmed"))?;
        return Err(Error::ServiceRefused { message: format!("Type {word} to confirm."), checks });
    }
    Ok(WritePermit::new(service, what))
}

fn replies_json(replies: &[Reply]) -> Vec<Value> {
    replies
        .iter()
        .map(|r| {
            let mut item = json!({"module": r.module, "header": r.header, "hex": hex_spaced(&r.payload), "ok": r.positive()});
            if !r.positive() {
                if let Some(code) = r.negative_code() {
                    item["error"] =
                        json!(negative_response(code).map(str::to_string).unwrap_or_else(|| format!("negative response 0x{code:02X}")));
                }
            }
            item
        })
        .collect()
}

/// Codes, freeze frame and readiness before a clear, so nothing is lost for good.
fn backup(session: &Session) -> Result<String> {
    let mut snap = Map::new();
    snap.insert("time".into(), json!(util::now_iso_seconds()));
    snap.insert("vin".into(), json!(session.vin()));
    match session.trouble_codes() {
        Ok(c) => snap.insert("codes".into(), c),
        Err(e) => snap.insert("codes_error".into(), json!(e.to_string())),
    };
    for (label, svc, data) in [("readiness_0101", 0x01u8, &[0x01u8][..]), ("freeze_frame_dtc_0202", 0x02, &[0x02, 0x00][..])] {
        let v = match session.query(svc, data, "functional", None) {
            Ok(rs) => json!(rs.iter().map(|r| hex_spaced(&r.payload)).collect::<Vec<_>>()),
            Err(e) => json!(format!("error: {e}")),
        };
        snap.insert(label.into(), v);
    }
    let path = log_dir(session)?.join(format!("{}-before-clear.json", util::file_stamp()));
    fs::write(&path, serde_json::to_string_pretty(&Value::Object(snap))?)?;
    Ok(path.to_string_lossy().into_owned())
}

// ---------------------------------------------------------------------- actions

pub fn clear_codes(session: &Session, confirm: Option<&str>) -> Result<Value> {
    let permit = approve(session, "clear", confirm, 0x04, "clear trouble codes (all OBD modules)")?;
    let backup = backup(session)?;
    let replies = session.write(0x04, &[], "functional", Some(permit), Some(Duration::from_secs(8)))?;
    let ok = replies.iter().any(Reply::positive);
    sleep(Duration::from_millis(500));
    let after = session.trouble_codes().ok();
    let rj = replies_json(&replies);
    audit(
        session,
        json!({"action": "clear", "what": "0x04 functional", "result": "sent", "ok": ok, "replies": rj, "backup": backup, "mock": session.is_mock()}),
    )?;
    Ok(json!({"ok": ok, "replies": rj, "backup": backup, "codes_after": after, "note": CLEAR_WARNING}))
}

pub fn reset_module(session: &Session, module: &str, kind: &str, confirm: Option<&str>) -> Result<Value> {
    let Some((sub, label)) = reset_type(kind) else {
        return Err(Error::refused("Reset type must be one of hard, key, soft."));
    };
    let target = match module {
        "ecm" => "ecm".to_string(),
        "all" => "functional".to_string(),
        other => parse_header(other, session.id_bits())?,
    };
    let what = format!("{label} of {}", module_label(module));
    let permit = approve(session, "reset", confirm, 0x11, &what)?;
    let replies = session.write(0x11, &[sub], &target, Some(permit), Some(Duration::from_secs(6)))?;
    let ok = replies.iter().any(Reply::positive);
    let rj = replies_json(&replies);
    audit(
        session,
        json!({"action": "reset", "what": what, "target": target, "result": "sent", "ok": ok, "replies": rj, "mock": session.is_mock()}),
    )?;
    Ok(
        json!({"ok": ok, "replies": rj, "note": "The module restarts now. Give it a few seconds; the dash may show gaps while it comes back."}),
    )
}

pub fn parse_raw(text: &str) -> Result<Vec<u8>> {
    let h = text.trim().replace([' ', ':'], "");
    let data = util::from_hex(&h).ok_or_else(|| Error::refused(format!("{} isn't hex. Example: 2E 12 34 01", py_repr(text))))?;
    if data.is_empty() {
        return Err(Error::refused("Enter at least a service byte, e.g. 3E 00."));
    }
    Ok(data)
}

/// What a raw request would do, before anything is sent.
pub fn explain(text: &str) -> Result<Value> {
    let data = parse_raw(text)?;
    let sid = data[0];
    let kind = if read_only(sid).is_some() {
        "read"
    } else if write_service(sid).is_some() {
        "write"
    } else if never_service(sid).is_some() {
        "blocked"
    } else {
        "unknown"
    };
    Ok(json!({"service": format!("0x{sid:02X}"), "name": describe_service(sid), "kind": kind,
              "allowed": kind == "read" || kind == "write", "bytes": hex_spaced(&data)}))
}

/// Expert console: one raw request to one module header. Reads skip the confirm.
pub fn raw_request(session: &Session, header: &str, text: &str, confirm: Option<&str>) -> Result<Value> {
    if !session.connected() {
        return Err(Error::refused("Not connected to the car."));
    }
    let data = parse_raw(text)?;
    let (sid, args) = (data[0], &data[1..]);
    let mut target = header.trim().to_string();
    if target.is_empty() {
        target = "ecm".into();
    }
    if target != "ecm" && target != "functional" {
        target = parse_header(&target, session.id_bits())?;
    }
    let replies = if read_only(sid).is_some() {
        session.query(sid, args, &target, Some(Duration::from_secs(3)))?
    } else if let Some(why) = never_service(sid) {
        audit(
            session,
            json!({"action": "write", "what": hex_spaced(&data), "target": target, "result": "refused", "why": why, "mock": session.is_mock()}),
        )?;
        return Err(Error::refused(format!("0x{sid:02X} ({why}) is never sent by this app.")));
    } else if let Some(name) = write_service(sid) {
        let what = format!("{} to {target} ({name})", hex_spaced(&data));
        let permit = approve(session, "write", confirm, sid, &what)?;
        let replies = session.write(sid, args, &target, Some(permit), None)?;
        audit(
            session,
            json!({"action": "write", "what": what, "target": target, "result": "sent",
                              "ok": replies.iter().any(Reply::positive), "replies": replies_json(&replies), "mock": session.is_mock()}),
        )?;
        replies
    } else {
        return Err(Error::refused(format!("Service 0x{sid:02X} isn't one this app knows, so it won't send it.")));
    };
    Ok(json!({"ok": replies.iter().any(Reply::positive), "replies": replies_json(&replies),
              "explain": explain(text)?, "no_reply": replies.is_empty()}))
}

pub fn info() -> Value {
    let hexmap = |t: &[(u8, &str)]| t.iter().map(|(k, v)| (format!("0x{k:02X}"), json!(v))).collect::<Map<_, _>>();
    json!({
        "confirm_words": {"clear": "CLEAR", "reset": "RESET", "write": "WRITE"},
        "reset_types": RESET_TYPES.iter().map(|(k, _, l)| (k.to_string(), json!(l))).collect::<Map<_, _>>(),
        "modules": MODULES.iter().map(|(k, v)| (k.to_string(), json!(v))).collect::<Map<_, _>>(),
        "clear_warning": CLEAR_WARNING,
        "min_volts": MIN_VOLTS,
        "write_services": hexmap(WRITE_SERVICES),
        "never_services": hexmap(NEVER_SERVICES),
    })
}
