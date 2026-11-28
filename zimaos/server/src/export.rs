//! Downloads: the maintenance log as Markdown (or a .zip with the receipts), and trips as CSV.

use std::io::{Cursor, Write};

use chrono::{Duration, Utc};
use serde_json::{Map, Value};
use zip::write::SimpleFileOptions;

use crate::store::{by_category, zip_receipt_name, Store};
use crate::{fmt_g, money, thousands, ApiError, ApiResult, VERSION};

/// CSV columns: stored key -> header with its unit. Fixed order so related readings sit together.
pub const CSV_COLUMNS: &[(&str, &str)] = &[
    ("rpm", "rpm"),
    ("speed", "speed_mph"),
    ("throttle", "throttle_pct"),
    ("pedal", "pedal_pct"),
    ("cmd_throttle", "cmd_throttle_pct"),
    ("load", "load_pct"),
    ("map", "map_kpa"),
    ("baro", "baro_kpa"),
    ("boost", "boost_psi"),
    ("maf", "maf_gs"),
    ("fuel_rate", "fuel_rate_lph"),
    ("timing", "timing_deg"),
    ("stft", "stft_pct"),
    ("ltft", "ltft_pct"),
    ("lambda", "lambda"),
    ("lambda_cmd", "lambda_target"),
    ("afr", "afr"),
    ("o2s2", "o2_s2_v"),
    ("coolant", "coolant_f"),
    ("ect", "ect_f"),
    ("ect2", "ect2_f"),
    ("iat", "iat_f"),
    ("iat1", "iat1_f"),
    ("iat2", "iat2_f"),
    ("cat", "catalyst_f"),
    ("oil_temp", "oil_temp_f"),
    ("ambient", "ambient_f"),
    ("fuel", "fuel_pct"),
    ("voltage", "voltage_v"),
    ("odometer", "odometer_mi"),
    ("pull", "pull"),
    ("mis1", "misfire_cyl1"),
    ("mis2", "misfire_cyl2"),
    ("mis3", "misfire_cyl3"),
    ("mis4", "misfire_cyl4"),
    ("mis_total", "misfire_total"),
    ("mis_rate", "misfire_per_1k_revs"),
    ("mis_unit_ok", "misfire_units_ok"),
    ("gap", "gap_s"),
];

pub fn md_inline(s: &str) -> String {
    s.replace('\n', " ").replace('|', "\\|").trim().to_string()
}

fn st<'a>(m: &'a Map<String, Value>, k: &str) -> &'a str {
    m.get(k).and_then(Value::as_str).unwrap_or("")
}

fn f(m: &Map<String, Value>, k: &str) -> f64 {
    m.get(k).and_then(Value::as_f64).unwrap_or(0.0)
}

/// Local "now" for someone `tz_offset_min` minutes behind UTC (the browser's getTimezoneOffset()).
pub fn local_now(tz_offset_min: i64) -> chrono::NaiveDateTime {
    (Utc::now() - Duration::minutes(tz_offset_min)).naive_utc()
}

pub fn export_markdown(store: &Store, base_url: &str, relative: bool, tz_offset_min: i64) -> ApiResult<String> {
    let settings = store.settings()?;
    let v = settings["vehicle"].as_object().cloned().unwrap_or_default();
    let recs = store.list_records("", "")?;
    let link = store.link()?;
    let name: Vec<String> = ["year", "make", "model", "trim"]
        .iter()
        .filter_map(|k| match v.get(*k) {
            Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
            Some(Value::Number(n)) if n.as_f64() != Some(0.0) => Some(n.to_string()),
            _ => None,
        })
        .collect();
    let mut l: Vec<String> = vec![format!("# 0BIDII Maintenance Log — {}", name.join(" ")), String::new()];
    if !st(&v, "nickname").is_empty() {
        l.push(format!("**Nickname:** {}  ", st(&v, "nickname")));
    }
    if !st(&v, "vin").is_empty() {
        l.push(format!("**VIN:** `{}`  ", st(&v, "vin")));
    }
    l.push(format!("**Exported:** {}  ", local_now(tz_offset_min).format("%Y-%m-%d %H:%M")));
    if let Some(o) = link["odometer"].as_i64() {
        l.push(format!("**Current odometer:** {} mi ({})  ", thousands(o), link["odometer_source"].as_str().unwrap_or("")));
    }
    l.push(format!("**Records:** {}  ", recs.len()));
    l.push(format!("**Total spent:** {}", money(recs.iter().map(|r| f(r, "cost_total")).sum())));
    l.push(String::new());

    if !recs.is_empty() {
        let mut cats: Vec<(String, Vec<&Map<String, Value>>)> = by_category(&recs).into_iter().collect();
        cats.sort_by(|a, b| {
            let sa: f64 = a.1.iter().map(|r| f(r, "cost_total")).sum();
            let sb: f64 = b.1.iter().map(|r| f(r, "cost_total")).sum();
            sb.total_cmp(&sa)
        });
        l.extend(["## Spending by category".into(), String::new(), "| Category | Records | Spent |".into(), "|---|---:|---:|".into()]);
        for (cat, rs) in &cats {
            l.push(format!("| {} | {} | {} |", md_inline(cat), rs.len(), money(rs.iter().map(|r| f(r, "cost_total")).sum())));
        }
        l.push(String::new());
    }

    let reminders = link["reminders"].as_array().cloned().unwrap_or_default();
    if !reminders.is_empty() {
        l.extend([
            "## Service reminders".into(),
            String::new(),
            "| Item | Last done | Next due | Status |".into(),
            "|---|---|---|---|".into(),
        ]);
        for r in &reminders {
            let mut last = r["last_date"].as_str().unwrap_or("never logged").to_string();
            if let Some(o) = r["last_odometer"].as_i64() {
                last.push_str(&format!(" @ {} mi", thousands(o)));
            }
            let mut due = Vec::new();
            if let Some(o) = r["due_odometer"].as_i64() {
                due.push(format!("{} mi", thousands(o)));
            }
            if let Some(d) = r["due_date"].as_str() {
                due.push(d.to_string());
            }
            l.push(format!(
                "| {} | {last} | {} | {} |",
                md_inline(r["category"].as_str().unwrap_or("")),
                if due.is_empty() { "—".to_string() } else { due.join(" or ") },
                r["status"].as_str().unwrap_or("")
            ));
        }
        if let Some(p) = link["oil_life"]["percent"].as_i64() {
            l.push(String::new());
            l.push(format!("Estimated oil life: **{p}%** ({})", link["oil_life"]["basis"].as_str().unwrap_or("")));
        }
        l.push(String::new());
    }

    l.extend(["## Records".into(), String::new()]);
    if recs.is_empty() {
        l.push("_No records yet._".into());
    }
    for r in &recs {
        let mut head = format!("### {} · {}", st(r, "date"), st(r, "category"));
        if let Some(o) = r["odometer"].as_i64() {
            head.push_str(&format!(" · {} mi", thousands(o)));
        }
        l.extend([head, String::new(), format!("**{}**", md_inline(st(r, "title"))), String::new()]);
        let diy = r["diy"] == true;
        let shop = st(r, "shop");
        if !shop.is_empty() || diy {
            l.push(format!(
                "- **Done by:** {}{}{}",
                if diy { "DIY" } else { "" },
                if diy && !shop.is_empty() { " — " } else { "" },
                md_inline(shop)
            ));
        }
        if !st(r, "parts").is_empty() {
            l.push(format!("- **Parts:** {}", md_inline(st(r, "parts"))));
        }
        let mut costs = Vec::new();
        if f(r, "cost_parts") != 0.0 {
            costs.push(format!("parts {}", money(f(r, "cost_parts"))));
        }
        if f(r, "cost_labor") != 0.0 {
            costs.push(format!("labor {}", money(f(r, "cost_labor"))));
        }
        if f(r, "cost_total") != 0.0 || !costs.is_empty() {
            let extra = if costs.is_empty() { String::new() } else { format!(" ({})", costs.join(", ")) };
            l.push(format!("- **Cost:** {}{extra}", money(f(r, "cost_total"))));
        }
        let receipts = r["receipts"].as_array().cloned().unwrap_or_default();
        if !receipts.is_empty() {
            let links: Vec<String> = receipts
                .iter()
                .filter_map(Value::as_object)
                .map(|rc| {
                    let fname = st(rc, "filename");
                    let target = if relative {
                        format!("receipts/{}", zip_receipt_name(r, rc))
                    } else {
                        format!("{base_url}/api/receipts/{}/{}", rc["id"], zb_httpd::percent_encode(fname))
                    };
                    format!("[{}]({target})", md_inline(fname))
                })
                .collect();
            l.push(format!("- **Receipts:** {}", links.join(", ")));
        }
        let notes = st(r, "notes");
        if !notes.is_empty() {
            l.push(String::new());
            for line in notes.lines() {
                l.push(if line.trim().is_empty() { ">".to_string() } else { format!("> {line}") });
            }
        }
        l.push(String::new());
    }

    let dtcs = store.dtc_events(100)?;
    if !dtcs.is_empty() {
        l.extend([
            "## Trouble code history".into(),
            String::new(),
            "| When | Action | Codes | Pending | Odometer |".into(),
            "|---|---|---|---|---:|".into(),
        ]);
        let join = |v: &Value| {
            let items: Vec<&str> = v.as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            if items.is_empty() {
                "—".to_string()
            } else {
                items.join(", ")
            }
        };
        for e in &dtcs {
            let odo = e["odometer"].as_i64().map(thousands).unwrap_or_default();
            let ts = st(e, "ts");
            let when = ts.chars().take(16).collect::<String>().replace('T', " ");
            l.push(format!("| {when} UTC | {} | {} | {} | {odo} |", st(e, "action"), join(&e["codes"]), join(&e["pending"])));
        }
        l.push(String::new());
    }
    l.push("---".into());
    l.push(format!("_Generated by 0BIDII v{VERSION}_"));
    Ok(l.join("\n") + "\n")
}

pub fn export_zip(store: &Store, tz_offset_min: i64) -> ApiResult<Vec<u8>> {
    let zerr = |e: zip::result::ZipError| ApiError::new(500, format!("Couldn't build the zip: {e}"));
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    z.start_file("0BIDII-maintenance-log.md", opts).map_err(zerr)?;
    z.write_all(export_markdown(store, "", true, tz_offset_min)?.as_bytes())?;
    let recs = store.list_records("", "")?;
    for r in &recs {
        for rc in r["receipts"].as_array().into_iter().flatten().filter_map(Value::as_object) {
            let (_, path) = store.receipt(rc["id"].as_i64().unwrap_or(0))?;
            z.start_file(format!("receipts/{}", zip_receipt_name(r, rc)), opts).map_err(zerr)?;
            z.write_all(&std::fs::read(path)?)?;
        }
    }
    z.start_file("records.json", opts).map_err(zerr)?;
    z.write_all(serde_json::to_string_pretty(&recs).unwrap_or_default().as_bytes())?;
    Ok(z.finish().map_err(zerr)?.into_inner())
}

/// Trip samples as CSV. Headers carry units (speed_mph, boost_psi...). Only columns with data
/// are included. A blank cell means that reading wasn't taken in that sample; gap_s marks a hole
/// in the recording (seconds since the previous sample).
/// Download name for a trip: the local date and time it finished, e.g.
/// `0BIDII-trip-2026-11-27_18-51.csv`. "Finished" is the last sample's time; a trip with no
/// samples falls back to its id. `tz_offset_min` is the browser's getTimezoneOffset().
pub fn trip_csv_name(samples: &[Map<String, Value>], tid: i64, tz_offset_min: i64) -> String {
    let last =
        samples.iter().filter_map(|s| s.get("ts").and_then(Value::as_f64)).fold(None, |m: Option<f64>, t| Some(m.map_or(t, |m| m.max(t))));
    match last.and_then(|ts| chrono::DateTime::from_timestamp_millis((ts * 1000.0).round() as i64)) {
        Some(d) => format!("0BIDII-trip-{}.csv", (d - Duration::minutes(tz_offset_min)).naive_utc().format("%Y-%m-%d_%H-%M")),
        None => format!("0BIDII-trip-{tid}.csv"),
    }
}

pub fn trip_csv(samples: &[Map<String, Value>]) -> Vec<u8> {
    let mut present: Vec<String> = Vec::new();
    for s in samples {
        for k in s.keys() {
            if k != "ts" && !present.contains(k) {
                present.push(k.clone());
            }
        }
    }
    let known = |k: &str| CSV_COLUMNS.iter().find(|(key, _)| *key == k).map(|(_, h)| *h);
    let mut keys: Vec<String> = CSV_COLUMNS.iter().filter(|(k, _)| present.iter().any(|p| p == k)).map(|(k, _)| k.to_string()).collect();
    let mut extra: Vec<String> = present.iter().filter(|p| known(p).is_none()).cloned().collect();
    extra.sort();
    keys.extend(extra);
    let mut out = vec![std::iter::once("time".to_string())
        .chain(keys.iter().map(|k| known(k).unwrap_or(k).to_string()))
        .collect::<Vec<_>>()
        .join(",")];
    for s in samples {
        let ts = s.get("ts").and_then(Value::as_f64).unwrap_or(0.0);
        let t = chrono::DateTime::from_timestamp_millis((ts * 1000.0).round() as i64)
            .map(|d| d.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
            .unwrap_or_default();
        let mut row = vec![t];
        for k in &keys {
            row.push(s.get(k).and_then(Value::as_f64).map(fmt_g).unwrap_or_default());
        }
        out.push(row.join(","));
    }
    (out.join("\n") + "\n").into_bytes()
}
