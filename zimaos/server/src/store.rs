//! SQLite storage: settings, maintenance records, receipts, trips, trouble-code history,
//! and the derived "Link" view. Same schema and files as the Python version, so an
//! existing /data folder keeps working.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard};

use chrono::{Datelike, NaiveDate, Utc};
use indexmap::IndexMap;
use regex::Regex;
use rusqlite::types::ValueRef;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};
use serde_json::{json, Map, Value};

use crate::{now_iso, num, num_value, random_hex, thousands, ApiError, ApiResult};

pub const CATEGORIES: &[&str] = &[
    "Oil change",
    "Tire rotation",
    "Tires",
    "Brakes",
    "Fluids",
    "Filters",
    "Battery",
    "Spark plugs",
    "Wipers",
    "Inspection",
    "Repair",
    "Upgrade / Mod",
    "Detailing",
    "Other",
];

pub const ALLOWED_UPLOAD: &[(&str, &str)] = &[
    ("image/jpeg", ".jpg"),
    ("image/png", ".png"),
    ("image/webp", ".webp"),
    ("image/heic", ".heic"),
    ("image/heif", ".heif"),
    ("image/gif", ".gif"),
    ("application/pdf", ".pdf"),
    ("text/plain", ".txt"),
];

/// Reminder defaults. Starting points the owner edits in Settings;
/// Honda's Maintenance Minder in the car stays the authority.
pub fn default_settings() -> Map<String, Value> {
    json!({
        "vehicle": {"year": 2023, "make": "Honda", "model": "Civic", "trim": "Si", "vin": "", "nickname": ""},
        "odometer_manual": null,
        "oil_interval_miles": 5000,
        "oil_interval_months": 12,
        "reminders": [
            {"category": "Oil change", "miles": 5000, "months": 12},
            {"category": "Tire rotation", "miles": 7500, "months": 0},
            {"category": "Filters", "miles": 15000, "months": 24},
            {"category": "Brakes", "miles": 0, "months": 36},
            {"category": "Inspection", "miles": 0, "months": 24},
        ],
        "units": "imperial",
    })
    .as_object()
    .unwrap()
    .clone()
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS records (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  date TEXT NOT NULL,
  odometer INTEGER,
  category TEXT NOT NULL,
  title TEXT NOT NULL,
  parts TEXT DEFAULT '',
  shop TEXT DEFAULT '',
  cost_parts REAL DEFAULT 0,
  cost_labor REAL DEFAULT 0,
  cost_total REAL DEFAULT 0,
  diy INTEGER DEFAULT 0,
  notes TEXT DEFAULT '',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS receipts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  record_id INTEGER NOT NULL REFERENCES records(id) ON DELETE CASCADE,
  filename TEXT NOT NULL,
  stored TEXT NOT NULL,
  mime TEXT NOT NULL,
  size INTEGER NOT NULL,
  uploaded_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS trips (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  key TEXT UNIQUE NOT NULL,
  started TEXT NOT NULL,
  ended TEXT,
  samples INTEGER DEFAULT 0,
  distance_mi REAL DEFAULT 0,
  max_speed REAL DEFAULT 0,
  max_rpm REAL DEFAULT 0,
  max_boost REAL DEFAULT 0,
  max_coolant REAL,
  source TEXT DEFAULT '',
  last_ts REAL,
  last_speed REAL
);
CREATE TABLE IF NOT EXISTS samples (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  trip_id INTEGER NOT NULL REFERENCES trips(id) ON DELETE CASCADE,
  ts REAL NOT NULL,
  data TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS samples_trip ON samples(trip_id, ts);
CREATE TABLE IF NOT EXISTS dtc_events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  ts TEXT NOT NULL,
  action TEXT NOT NULL,
  mil INTEGER,
  codes TEXT NOT NULL,
  pending TEXT DEFAULT '[]',
  odometer INTEGER
);
";

pub const SAMPLE_KEYS: &[&str] = &[
    "rpm",
    "speed",
    "coolant",
    "iat",
    "load",
    "throttle",
    "map",
    "boost",
    "maf",
    "fuel",
    "voltage",
    "oil_temp",
    "ambient",
    "odometer",
    "stft",
    "ltft",
    "timing",
    "baro",
    "lambda",
    "afr",
    "lambda_cmd",
    "gap",
    "ect",
    "ect2",
    "iat1",
    "iat2",
    "cat",
    "pedal",
    "cmd_throttle",
    "fuel_rate",
    "o2s2",
    "pull",
    "mis1",
    "mis2",
    "mis3",
    "mis4",
    "mis_total",
    "mis_rate",
    "mis_unit_ok",
];

pub const HUNT_MAX_SAMPLES_BYTES: u64 = 40 * 1024 * 1024;

static TRIP_KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]{6,64}$").unwrap());
static UNSAFE_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\w.\- ()]+").unwrap());

pub struct Store {
    pub dir: PathBuf,
    pub receipts: PathBuf,
    pub secret: Vec<u8>,
    db: Mutex<Connection>,
}

/// One SQLite row as a JSON object.
fn row_map(row: &Row) -> rusqlite::Result<Map<String, Value>> {
    let mut m = Map::new();
    let stmt = row.as_ref();
    for i in 0..stmt.column_count() {
        let name = stmt.column_name(i)?.to_string();
        let v = match row.get_ref(i)? {
            ValueRef::Null => Value::Null,
            ValueRef::Integer(n) => json!(n),
            ValueRef::Real(f) => json!(f),
            ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
            ValueRef::Blob(_) => Value::Null,
        };
        m.insert(name, v);
    }
    Ok(m)
}

fn rows(conn: &Connection, sql: &str, args: impl rusqlite::Params) -> rusqlite::Result<Vec<Map<String, Value>>> {
    let mut st = conn.prepare(sql)?;
    let out = st.query_map(args, row_map)?.collect::<rusqlite::Result<Vec<_>>>();
    out
}

fn one(conn: &Connection, sql: &str, args: impl rusqlite::Params) -> rusqlite::Result<Option<Map<String, Value>>> {
    conn.query_row(sql, args, row_map).optional()
}

pub fn parse_date(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.get(..10).unwrap_or(s), "%Y-%m-%d").ok()
}

pub fn add_months(d: NaiveDate, months: i64) -> NaiveDate {
    let m = d.month0() as i64 + months;
    let (y, m) = (d.year() as i64 + m.div_euclid(12), (m.rem_euclid(12) + 1) as u32);
    let last = (28..=31).rev().find(|day| NaiveDate::from_ymd_opt(y as i32, m, *day).is_some()).unwrap_or(28);
    NaiveDate::from_ymd_opt(y as i32, m, d.day().min(last)).unwrap_or(d)
}

pub fn safe_filename(name: &str) -> String {
    let decoded = zb_httpd::percent_decode(name).replace('\\', "/");
    let last = decoded.rsplit('/').next().unwrap_or("");
    let cleaned = UNSAFE_NAME.replace_all(last, "_");
    let trimmed = cleaned.trim_matches(|c| c == ' ' || c == '.' || c == '_');
    trimmed.chars().take(120).collect()
}

pub fn ascii_name(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || "._ ()-".contains(c) { c } else { '_' }).collect()
}

pub fn zip_receipt_name(rec: &Map<String, Value>, rc: &Map<String, Value>) -> String {
    format!(
        "{}_{}_{}_{}",
        rec["date"].as_str().unwrap_or(""),
        rec["id"],
        rc["id"],
        safe_filename(rc["filename"].as_str().unwrap_or("")).replace(' ', "_")
    )
}

fn s(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(x)) => x.clone(),
        Some(Value::Bool(b)) => {
            if *b {
                "True".into()
            } else {
                "False".into()
            }
        }
        Some(other) => other.to_string(),
    }
}

fn truncate(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round_ties_even() / 100.0
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// Validated record fields.
pub fn clean_record(b: &Value) -> ApiResult<Map<String, Value>> {
    let Some(b) = b.as_object() else { return Err(ApiError::new(400, "Expected a JSON object")) };
    let date: String = s(b.get("date")).trim().chars().take(10).collect();
    if parse_date(&date).is_none() {
        return Err(ApiError::new(400, "Date must be YYYY-MM-DD"));
    }
    let category = {
        let c = s(b.get("category")).trim().to_string();
        if c.is_empty() {
            "Other".to_string()
        } else {
            c
        }
    };
    let mut title = s(b.get("title")).trim().to_string();
    if title.is_empty() {
        title = category.clone();
    }
    let odo = b.get("odometer").and_then(num);
    if let Some(o) = odo {
        if !(0.0..2_000_000.0).contains(&o) {
            return Err(ApiError::new(400, "Odometer looks off"));
        }
    }
    let cp = b.get("cost_parts").and_then(num).unwrap_or(0.0);
    let cl = b.get("cost_labor").and_then(num).unwrap_or(0.0);
    let mut total = b.get("cost_total").and_then(num);
    if total.is_none() || (total == Some(0.0) && (cp != 0.0 || cl != 0.0)) {
        total = Some(cp + cl);
    }
    Ok(json!({
        "date": date,
        "odometer": odo.map(|o| o.trunc() as i64),
        "category": truncate(&category, 60),
        "title": truncate(&title, 200),
        "parts": truncate(&s(b.get("parts")), 2000),
        "shop": truncate(&s(b.get("shop")), 200),
        "cost_parts": round2(cp),
        "cost_labor": round2(cl),
        "cost_total": round2(total.unwrap()),
        "diy": if truthy(b.get("diy")) { 1 } else { 0 },
        "notes": truncate(&s(b.get("notes")), 10000),
    })
    .as_object()
    .unwrap()
    .clone())
}

pub fn clean_setting(k: &str, v: &Value, cur: &Value) -> ApiResult<Value> {
    Ok(match k {
        "vehicle" => {
            let Some(v) = v.as_object() else { return Err(ApiError::new(400, "vehicle must be an object")) };
            let mut out = cur.as_object().cloned().unwrap_or_default();
            for f in ["make", "model", "trim", "vin", "nickname"] {
                if let Some(x) = v.get(f) {
                    let text = if truthy(Some(x)) { s(Some(x)) } else { String::new() };
                    out.insert(f.into(), json!(truncate(&text, 60)));
                }
            }
            if let Some(y) = v.get("year") {
                let n = num(y).unwrap_or(0.0).trunc() as i64;
                out.insert("year".into(), if n == 0 { Value::Null } else { json!(n) });
            }
            Value::Object(out)
        }
        "odometer_manual" | "oil_interval_miles" | "oil_interval_months" => match num(v) {
            Some(n) if n >= 0.0 => json!(n.trunc() as i64),
            _ => Value::Null,
        },
        "reminders" => {
            let Some(list) = v.as_array() else { return Err(ApiError::new(400, "reminders must be a list")) };
            let mut out = Vec::new();
            for r in list.iter().take(30) {
                let cat = s(r.get("category")).trim().to_string();
                if r.is_object() && !cat.is_empty() {
                    out.push(json!({
                        "category": truncate(&cat, 60),
                        "miles": r.get("miles").and_then(num).unwrap_or(0.0).trunc() as i64,
                        "months": r.get("months").and_then(num).unwrap_or(0.0).trunc() as i64,
                    }));
                }
            }
            Value::Array(out)
        }
        "units" => json!(if v == "metric" { "metric" } else { "imperial" }),
        _ => v.clone(),
    })
}

fn str_list(v: Option<&Value>, only_strings: bool) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter(|x| !only_strings || x.is_string()).map(|x| truncate(&s(Some(x)), 8)).take(50).collect())
        .unwrap_or_default()
}

impl Store {
    pub fn open(data_dir: &Path) -> ApiResult<Store> {
        let receipts = data_dir.join("receipts");
        fs::create_dir_all(&receipts)?;
        let conn = Connection::open(data_dir.join("0bidii.db"))?;
        conn.busy_timeout(std::time::Duration::from_secs(15))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let _: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        conn.execute_batch(SCHEMA)?;
        let secret_file = data_dir.join("secret");
        if !secret_file.exists() {
            fs::write(&secret_file, random_hex(32))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&secret_file, fs::Permissions::from_mode(0o600));
            }
        }
        let secret = fs::read_to_string(&secret_file)?.trim().as_bytes().to_vec();
        Ok(Store { dir: data_dir.to_path_buf(), receipts, secret, db: Mutex::new(conn) })
    }

    pub fn conn(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }

    // -- settings

    pub fn settings(&self) -> ApiResult<Map<String, Value>> {
        let mut out = default_settings();
        for r in rows(&self.conn(), "SELECT key, value FROM settings", [])? {
            let k = r["key"].as_str().unwrap_or("").to_string();
            if out.contains_key(&k) {
                if let Ok(v) = serde_json::from_str(r["value"].as_str().unwrap_or("null")) {
                    out.insert(k, v);
                }
            }
        }
        Ok(out)
    }

    pub fn put_settings(&self, patch: &Value) -> ApiResult<Map<String, Value>> {
        let cur = self.settings()?;
        let defaults = default_settings();
        if let Some(p) = patch.as_object() {
            let mut cleaned = Vec::new();
            for (k, v) in p {
                if !defaults.contains_key(k) {
                    continue;
                }
                cleaned.push((k.clone(), clean_setting(k, v, &cur[k])?));
            }
            let conn = self.conn();
            for (k, v) in cleaned {
                conn.execute("INSERT OR REPLACE INTO settings(key, value) VALUES(?, ?)", params![k, v.to_string()])?;
            }
        }
        self.settings()
    }

    pub fn kv(&self, key: &str) -> ApiResult<Option<Value>> {
        let row = one(&self.conn(), "SELECT value FROM settings WHERE key=?", [key])?;
        Ok(row.and_then(|r| serde_json::from_str(r["value"].as_str().unwrap_or("null")).ok()))
    }

    pub fn set_kv(&self, key: &str, value: &Value) -> ApiResult<()> {
        self.conn().execute("INSERT OR REPLACE INTO settings(key, value) VALUES(?, ?)", params![key, value.to_string()])?;
        Ok(())
    }

    // -- Honda hunt: scan progress, what answered, pinned readings (kv) + samples (append-only file)

    fn hunt_file(&self) -> PathBuf {
        self.dir.join("hunt-samples.jsonl")
    }

    pub fn hunt(&self) -> ApiResult<Value> {
        let mut st = match self.kv("hunt")? {
            Some(Value::Object(m)) => m,
            _ => Map::new(),
        };
        let size = fs::metadata(self.hunt_file()).map(|m| m.len()).unwrap_or(0);
        st.insert("sample_bytes".into(), json!(size));
        Ok(Value::Object(st))
    }

    pub fn put_hunt(&self, body: &Value) -> ApiResult<Value> {
        let Some(b) = body.as_object() else { return Err(ApiError::new(400, "Expected an object")) };
        let keep: Map<String, Value> =
            ["found", "done", "cursor", "pins", "notes"].iter().filter_map(|k| b.get(*k).map(|v| (k.to_string(), v.clone()))).collect();
        let keep = Value::Object(keep);
        if keep.to_string().len() > 4 * 1024 * 1024 {
            return Err(ApiError::new(413, "Hunt state too large"));
        }
        self.set_kv("hunt", &keep)?;
        self.hunt()
    }

    pub fn add_hunt_samples(&self, body: &Value) -> ApiResult<Value> {
        let Some(list) = body.get("samples").and_then(Value::as_array) else {
            return Err(ApiError::new(400, "Expected {samples: [...]}"));
        };
        let f = self.hunt_file();
        if fs::metadata(&f).map(|m| m.len()).unwrap_or(0) > HUNT_MAX_SAMPLES_BYTES {
            return Err(ApiError::new(413, "Hunt samples are full. Clear them in Setup to start over."));
        }
        let _g = self.conn(); // serialize writers
        let mut fh = fs::OpenOptions::new().create(true).append(true).open(&f)?;
        for r in list.iter().take(5000).filter(|r| r.is_object()) {
            writeln!(fh, "{r}")?;
        }
        Ok(json!({"ok": true, "added": list.len().min(5000)}))
    }

    pub fn hunt_samples(&self) -> Vec<Value> {
        fs::read_to_string(self.hunt_file()).map(|t| t.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()).unwrap_or_default()
    }

    pub fn clear_hunt_samples(&self) {
        let _ = fs::remove_file(self.hunt_file());
    }

    // -- records

    fn record_dict(&self, conn: &Connection, mut d: Map<String, Value>) -> ApiResult<Map<String, Value>> {
        let diy = d.get("diy").and_then(Value::as_i64).unwrap_or(0) != 0;
        d.insert("diy".into(), json!(diy));
        let id = d["id"].as_i64().unwrap_or(0);
        let rc = rows(conn, "SELECT id, filename, mime, size, uploaded_at FROM receipts WHERE record_id=? ORDER BY id", [id])?;
        d.insert("receipts".into(), json!(rc));
        Ok(d)
    }

    pub fn list_records(&self, q: &str, category: &str) -> ApiResult<Vec<Map<String, Value>>> {
        let mut sql = "SELECT * FROM records WHERE 1=1".to_string();
        let mut args: Vec<String> = Vec::new();
        if !category.is_empty() {
            sql.push_str(" AND category=?");
            args.push(category.into());
        }
        if !q.is_empty() {
            sql.push_str(" AND (title LIKE ? OR notes LIKE ? OR parts LIKE ? OR shop LIKE ? OR category LIKE ?)");
            for _ in 0..5 {
                args.push(format!("%{q}%"));
            }
        }
        sql.push_str(" ORDER BY date DESC, COALESCE(odometer, 0) DESC, id DESC");
        let conn = self.conn();
        rows(&conn, &sql, params_from_iter(args.iter()))?.into_iter().map(|r| self.record_dict(&conn, r)).collect()
    }

    pub fn get_record(&self, rid: i64) -> ApiResult<Map<String, Value>> {
        let conn = self.conn();
        let row = one(&conn, "SELECT * FROM records WHERE id=?", [rid])?.ok_or_else(|| ApiError::new(404, "Record not found"))?;
        self.record_dict(&conn, row)
    }

    pub fn save_record(&self, body: &Value, rid: Option<i64>) -> ApiResult<Map<String, Value>> {
        let r = clean_record(body)?;
        let ts = now_iso();
        let rid = match rid {
            None => {
                let conn = self.conn();
                conn.execute(
                    "INSERT INTO records(date, odometer, category, title, parts, shop, cost_parts, cost_labor, cost_total, diy, notes, created_at, updated_at)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?12)",
                    params![
                        r["date"].as_str(), r["odometer"].as_i64(), r["category"].as_str(), r["title"].as_str(), r["parts"].as_str(),
                        r["shop"].as_str(), r["cost_parts"].as_f64(), r["cost_labor"].as_f64(), r["cost_total"].as_f64(),
                        r["diy"].as_i64(), r["notes"].as_str(), ts
                    ],
                )?;
                conn.last_insert_rowid()
            }
            Some(id) => {
                self.get_record(id)?;
                self.conn().execute(
                    "UPDATE records SET date=?1, odometer=?2, category=?3, title=?4, parts=?5, shop=?6, cost_parts=?7, cost_labor=?8,
                     cost_total=?9, diy=?10, notes=?11, updated_at=?12 WHERE id=?13",
                    params![
                        r["date"].as_str(),
                        r["odometer"].as_i64(),
                        r["category"].as_str(),
                        r["title"].as_str(),
                        r["parts"].as_str(),
                        r["shop"].as_str(),
                        r["cost_parts"].as_f64(),
                        r["cost_labor"].as_f64(),
                        r["cost_total"].as_f64(),
                        r["diy"].as_i64(),
                        r["notes"].as_str(),
                        ts,
                        id
                    ],
                )?;
                id
            }
        };
        self.get_record(rid)
    }

    pub fn delete_record(&self, rid: i64) -> ApiResult<()> {
        self.get_record(rid)?;
        let conn = self.conn();
        for rc in rows(&conn, "SELECT stored FROM receipts WHERE record_id=?", [rid])? {
            let _ = fs::remove_file(self.receipts.join(rc["stored"].as_str().unwrap_or("_")));
        }
        conn.execute("DELETE FROM records WHERE id=?", [rid])?;
        Ok(())
    }

    // -- receipts

    pub fn add_receipt(&self, rid: i64, filename: &str, mime: &str, data: &[u8]) -> ApiResult<Value> {
        self.get_record(rid)?;
        let mut mime = mime.split(';').next().unwrap_or("").trim().to_lowercase();
        let ext_for = |m: &str| ALLOWED_UPLOAD.iter().find(|(k, _)| *k == m).map(|(_, e)| *e);
        if ext_for(&mime).is_none() {
            let lower = filename.to_lowercase();
            let guess = match lower.rsplit('.').next().unwrap_or("") {
                "jpg" | "jpeg" | "jpe" => "image/jpeg",
                "png" => "image/png",
                "webp" => "image/webp",
                "heic" => "image/heic",
                "heif" => "image/heif",
                "gif" => "image/gif",
                "pdf" => "application/pdf",
                "txt" => "text/plain",
                _ => "",
            };
            if ext_for(guess).is_some() && lower.contains('.') {
                mime = guess.into();
            } else {
                return Err(ApiError::new(415, "Receipts can be photos (JPG/PNG/HEIC/WebP), PDFs or text files."));
            }
        }
        if data.is_empty() {
            return Err(ApiError::new(400, "Empty file"));
        }
        let ext = ext_for(&mime).unwrap();
        let stored = format!("{rid}-{}{ext}", random_hex(6));
        fs::write(self.receipts.join(&stored), data)?;
        let mut name = safe_filename(filename);
        if name.is_empty() {
            name = format!("receipt{ext}");
        }
        let conn = self.conn();
        conn.execute(
            "INSERT INTO receipts(record_id, filename, stored, mime, size, uploaded_at) VALUES(?,?,?,?,?,?)",
            params![rid, name, stored, mime, data.len() as i64, now_iso()],
        )?;
        Ok(json!({"id": conn.last_insert_rowid(), "filename": name, "mime": mime, "size": data.len()}))
    }

    pub fn receipt(&self, rcid: i64) -> ApiResult<(Map<String, Value>, PathBuf)> {
        let row = one(&self.conn(), "SELECT * FROM receipts WHERE id=?", [rcid])?.ok_or_else(|| ApiError::new(404, "Receipt not found"))?;
        let path = self.receipts.join(row["stored"].as_str().unwrap_or("_"));
        if !path.is_file() {
            return Err(ApiError::new(404, "Receipt file is missing on disk"));
        }
        Ok((row, path))
    }

    pub fn delete_receipt(&self, rcid: i64) -> ApiResult<()> {
        let (_, path) = self.receipt(rcid)?;
        let _ = fs::remove_file(path);
        self.conn().execute("DELETE FROM receipts WHERE id=?", [rcid])?;
        Ok(())
    }

    // -- telemetry

    pub fn ingest(&self, body: &Value) -> ApiResult<Value> {
        let key = s(body.get("trip")).trim().to_string();
        if !TRIP_KEY.is_match(&key) {
            return Err(ApiError::new(400, "Bad trip id"));
        }
        let samples = match body.get("samples") {
            None | Some(Value::Null) => vec![],
            Some(Value::Array(a)) if a.len() <= 20000 => a.clone(),
            _ => return Err(ApiError::new(400, "samples must be a list (max 20000)")),
        };
        let source = truncate(&s(body.get("source")), 40);
        let started = body.get("started").and_then(Value::as_str).map(str::to_string).filter(|x| !x.is_empty()).unwrap_or_else(now_iso);
        let conn = self.conn();
        conn.execute("INSERT OR IGNORE INTO trips(key, started, source) VALUES(?,?,?)", params![key, started, source])?;
        let trip = one(&conn, "SELECT * FROM trips WHERE key=?", [&key])?.ok_or_else(|| ApiError::new(500, "Trip vanished"))?;
        let tid = trip["id"].as_i64().unwrap_or(0);
        let f = |k: &str| trip.get(k).and_then(Value::as_f64);
        let mut dist = f("distance_mi").unwrap_or(0.0);
        let (mut mx_speed, mut mx_rpm, mut mx_boost) =
            (f("max_speed").unwrap_or(0.0), f("max_rpm").unwrap_or(0.0), f("max_boost").unwrap_or(0.0));
        let mut mx_cool = f("max_coolant");
        let (mut last_ts, mut last_speed) = (f("last_ts"), f("last_speed"));

        let mut objs: Vec<&Map<String, Value>> = samples.iter().filter_map(Value::as_object).collect();
        objs.sort_by(|a, b| {
            let ta = a.get("ts").and_then(num).unwrap_or(0.0);
            let tb = b.get("ts").and_then(num).unwrap_or(0.0);
            ta.total_cmp(&tb)
        });
        let mut rows_out: Vec<(f64, String)> = Vec::new();
        for smp in objs {
            let Some(mut ts) = smp.get("ts").and_then(num) else { continue };
            if ts > 1e11 {
                ts /= 1000.0; // accept ms or s
            }
            let mut clean = Map::new();
            for (k, v) in smp {
                if SAMPLE_KEYS.contains(&k.as_str()) {
                    if let Some(nv) = num_value(v) {
                        clean.insert(k.clone(), nv);
                    }
                }
            }
            if clean.is_empty() {
                continue;
            }
            let g = |k: &str| clean.get(k).and_then(Value::as_f64);
            if let Some(sp) = g("speed") {
                if let (Some(lt), Some(ls)) = (last_ts, last_speed) {
                    if 0.0 < ts - lt && ts - lt < 30.0 {
                        dist += (sp + ls) / 2.0 * (ts - lt) / 3600.0;
                    }
                }
                last_ts = Some(ts);
                last_speed = Some(sp);
                mx_speed = mx_speed.max(sp);
            }
            if let Some(r) = g("rpm") {
                mx_rpm = mx_rpm.max(r);
            }
            if let Some(b) = g("boost") {
                mx_boost = mx_boost.max(b);
            }
            if let Some(c) = g("coolant") {
                mx_cool = Some(mx_cool.map_or(c, |m| m.max(c)));
            }
            rows_out.push((ts, Value::Object(clean).to_string()));
        }
        let ended = body.get("ended").and_then(Value::as_str).map(str::to_string);
        let tx = conn.unchecked_transaction()?;
        {
            let mut ins = tx.prepare("INSERT INTO samples(trip_id, ts, data) VALUES(?,?,?)")?;
            for (ts, data) in &rows_out {
                ins.execute(params![tid, ts, data])?;
            }
        }
        tx.execute(
            "UPDATE trips SET samples=samples+?, distance_mi=?, max_speed=?, max_rpm=?, max_boost=?, max_coolant=?, last_ts=?, last_speed=?, ended=COALESCE(?, ended) WHERE id=?",
            params![rows_out.len() as i64, dist, mx_speed, mx_rpm, mx_boost, mx_cool, last_ts, last_speed, ended, tid],
        )?;
        tx.commit()?;
        drop(conn);
        if let Some(snap) = body.get("snapshot").filter(|v| v.is_object()) {
            self.update_snapshot(snap)?;
        }
        Ok(json!({"trip": key, "stored": rows_out.len()}))
    }

    pub fn update_snapshot(&self, snap: &Value) -> ApiResult<Value> {
        let mut cur = match self.kv("link_snapshot")? {
            Some(Value::Object(m)) => m,
            _ => Map::new(),
        };
        for k in ["fuel", "odometer", "voltage", "coolant", "oil_temp", "ambient"] {
            if let Some(v) = snap.get(k).and_then(num_value) {
                cur.insert(k.into(), v);
                cur.insert(format!("{k}_at"), json!(now_iso()));
            }
        }
        if let Some(m) = snap.get("mil") {
            cur.insert("mil".into(), json!(truthy(Some(m))));
            cur.insert("mil_at".into(), json!(now_iso()));
        }
        if let Some(n) = snap.get("dtc_count").filter(|v| v.is_number()).and_then(Value::as_f64) {
            cur.insert("dtc_count".into(), json!(n.trunc() as i64));
        }
        for k in ["codes", "pending"] {
            if snap.get(k).is_some_and(Value::is_array) {
                cur.insert(k.into(), json!(str_list(snap.get(k), false)));
            }
        }
        cur.insert("updated_at".into(), json!(now_iso()));
        let src = if truthy(snap.get("source")) { s(snap.get("source")) } else { s(cur.get("source")) };
        cur.insert("source".into(), json!(truncate(&src, 40)));
        let v = Value::Object(cur);
        self.set_kv("link_snapshot", &v)?;
        Ok(v)
    }

    pub fn trips(&self, limit: i64) -> ApiResult<Vec<Map<String, Value>>> {
        Ok(rows(
            &self.conn(),
            "SELECT id, key, started, ended, samples, distance_mi, max_speed, max_rpm, max_boost, max_coolant, source FROM trips ORDER BY started DESC LIMIT ?",
            [limit],
        )?)
    }

    pub fn trip_samples(&self, tid: i64) -> ApiResult<Vec<Map<String, Value>>> {
        let mut out = Vec::new();
        for r in rows(&self.conn(), "SELECT ts, data FROM samples WHERE trip_id=? ORDER BY ts", [tid])? {
            let mut d = match serde_json::from_str(r["data"].as_str().unwrap_or("{}")) {
                Ok(Value::Object(m)) => m,
                _ => Map::new(),
            };
            d.insert("ts".into(), r["ts"].clone());
            out.push(d);
        }
        Ok(out)
    }

    pub fn delete_trip(&self, tid: i64) -> ApiResult<()> {
        if self.conn().execute("DELETE FROM trips WHERE id=?", [tid])? == 0 {
            return Err(ApiError::new(404, "Trip not found"));
        }
        Ok(())
    }

    // -- DTCs

    pub fn add_dtc_event(&self, body: &Value) -> ApiResult<Value> {
        let action = body.get("action").and_then(Value::as_str).unwrap_or("");
        if action != "read" && action != "cleared" {
            return Err(ApiError::new(400, "action must be 'read' or 'cleared'"));
        }
        let codes = str_list(body.get("codes"), true);
        let pending = str_list(body.get("pending"), true);
        let odo = body.get("odometer").and_then(num);
        let mil = body.get("mil").filter(|v| !v.is_null()).map(|v| truthy(Some(v)) as i64);
        let id = {
            let conn = self.conn();
            conn.execute(
                "INSERT INTO dtc_events(ts, action, mil, codes, pending, odometer) VALUES(?,?,?,?,?,?)",
                params![now_iso(), action, mil, json!(codes).to_string(), json!(pending).to_string(), odo.map(|o| o.trunc() as i64)],
            )?;
            conn.last_insert_rowid()
        };
        let read = action == "read";
        let mut snap = json!({
            "codes": if read { codes.clone() } else { vec![] },
            "pending": if read { pending } else { vec![] },
            "dtc_count": if read { codes.len() } else { 0 },
            "source": body.get("source").cloned().unwrap_or(Value::Null),
        });
        if !read {
            snap["mil"] = json!(false);
        } else if let Some(m) = mil {
            snap["mil"] = json!(m != 0);
        }
        self.update_snapshot(&snap)?;
        Ok(json!({"id": id}))
    }

    pub fn dtc_events(&self, limit: i64) -> ApiResult<Vec<Map<String, Value>>> {
        let mut out = Vec::new();
        for mut d in rows(&self.conn(), "SELECT * FROM dtc_events ORDER BY id DESC LIMIT ?", [limit])? {
            for k in ["codes", "pending"] {
                let text = d.get(k).and_then(Value::as_str).unwrap_or("[]").to_string();
                d.insert(k.into(), serde_json::from_str(if text.is_empty() { "[]" } else { &text }).unwrap_or(json!([])));
            }
            out.push(d);
        }
        Ok(out)
    }

    // -- derived "Link" view

    pub fn current_odometer(&self) -> ApiResult<(Option<i64>, &'static str)> {
        let (mut best, mut src): (Option<i64>, &'static str) = (None, "");
        let snap = self.kv("link_snapshot")?.unwrap_or(json!({}));
        if let Some(o) = snap.get("odometer").and_then(num).filter(|o| *o != 0.0) {
            best = Some(o.trunc() as i64);
            src = "car";
        }
        let m: Option<i64> = self.conn().query_row("SELECT MAX(odometer) FROM records", [], |r| r.get(0))?;
        if let Some(m) = m.filter(|m| *m != 0) {
            if best.is_none_or(|b| m > b) {
                best = Some(m);
                src = "log";
            }
        }
        if let Some(manual) = self.settings()?.get("odometer_manual").and_then(num).filter(|m| *m != 0.0) {
            let manual = manual.trunc() as i64;
            if best.is_none_or(|b| manual > b) {
                best = Some(manual);
                src = "manual";
            }
        }
        Ok((best, src))
    }

    pub fn link(&self) -> ApiResult<Value> {
        let st = self.settings()?;
        let snap = self.kv("link_snapshot")?.filter(Value::is_object).unwrap_or(json!({}));
        let (odo, odo_src) = self.current_odometer()?;
        let today = Utc::now().date_naive();
        let mut reminders: Vec<Map<String, Value>> = Vec::new();
        for rem in st.get("reminders").and_then(Value::as_array).cloned().unwrap_or_default() {
            let cat = s(rem.get("category"));
            let last = one(
                &self.conn(),
                "SELECT date, odometer FROM records WHERE category=? ORDER BY date DESC, COALESCE(odometer,0) DESC LIMIT 1",
                [&cat],
            )?;
            let miles = rem.get("miles").and_then(num).unwrap_or(0.0) as i64;
            let months = rem.get("months").and_then(num).unwrap_or(0.0) as i64;
            let mut item = json!({
                "category": cat, "miles": miles, "months": months,
                "last_date": last.as_ref().map(|l| l["date"].clone()), "last_odometer": last.as_ref().map(|l| l["odometer"].clone()),
                "due_odometer": null, "due_date": null, "miles_left": null, "days_left": null, "status": "unknown",
            });
            if let Some(l) = &last {
                let (mut ml, mut dl) = (None, None);
                if miles != 0 {
                    if let Some(lo) = l["odometer"].as_i64() {
                        let due = lo + miles;
                        item["due_odometer"] = json!(due);
                        if let Some(o) = odo {
                            ml = Some(due - o);
                            item["miles_left"] = json!(due - o);
                        }
                    }
                }
                if months != 0 {
                    if let Some(d) = l["date"].as_str().and_then(parse_date) {
                        let due = add_months(d, months);
                        item["due_date"] = json!(due.format("%Y-%m-%d").to_string());
                        let days = (due - today).num_days();
                        dl = Some(days);
                        item["days_left"] = json!(days);
                    }
                }
                let status = if ml.is_some_and(|m| m <= 0) || dl.is_some_and(|d| d <= 0) {
                    "overdue"
                } else if ml.is_some_and(|m| m as f64 <= 500f64.max(miles as f64 * 0.1)) || dl.is_some_and(|d| d <= 30) {
                    "soon"
                } else {
                    "ok"
                };
                item["status"] = json!(status);
            }
            reminders.push(item.as_object().unwrap().clone());
        }

        // oil life estimate from the last oil change in the log
        let mut oil = json!({"percent": null, "basis": "No oil change logged yet"});
        let mut last_oil: Option<(Value, Value)> = reminders
            .iter()
            .find(|r| r["category"] == "Oil change")
            .filter(|r| r["last_date"].is_string())
            .map(|r| (r["last_date"].clone(), r["last_odometer"].clone()));
        if last_oil.is_none() {
            last_oil = one(&self.conn(), "SELECT date, odometer FROM records WHERE category='Oil change' ORDER BY date DESC LIMIT 1", [])?
                .map(|r| (r["date"].clone(), r["odometer"].clone()));
        }
        if let Some((ld, lo)) = last_oil.filter(|(d, _)| d.is_string()) {
            let (mut pcts, mut basis): (Vec<f64>, Vec<String>) = (vec![], vec![]);
            let mi_int = st.get("oil_interval_miles").and_then(num).unwrap_or(0.0);
            let mo_int = st.get("oil_interval_months").and_then(num).unwrap_or(0.0);
            if mi_int != 0.0 {
                if let (Some(o), Some(lo)) = (odo, lo.as_i64()) {
                    let used = (o - lo).max(0);
                    pcts.push(1.0 - used as f64 / mi_int);
                    basis.push(format!("{} of {} mi", thousands(used), thousands(mi_int as i64)));
                }
            }
            if let Some(d) = ld.as_str().and_then(parse_date) {
                if mo_int != 0.0 {
                    let days = (today - d).num_days();
                    let total = (add_months(d, mo_int as i64) - d).num_days().max(1);
                    pcts.push(1.0 - days as f64 / total as f64);
                    basis.push(format!("{days} of {total} days"));
                }
            }
            if !pcts.is_empty() {
                let lowest = pcts.iter().cloned().fold(f64::INFINITY, f64::min);
                let pct = ((lowest * 100.0).round_ties_even() as i64).clamp(0, 100);
                oil = json!({"percent": pct, "basis": basis.join(" · "), "since": ld});
            }
        }
        let (n, total): (i64, f64) =
            self.conn().query_row("SELECT COUNT(*), COALESCE(SUM(cost_total),0) FROM records", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(json!({
            "vehicle": st["vehicle"],
            "snapshot": snap,
            "odometer": odo,
            "odometer_source": odo_src,
            "oil_life": oil,
            "reminders": reminders,
            "records": n,
            "spent_total": round2(total),
            "last_dtc": self.dtc_events(1)?.into_iter().next(),
        }))
    }
}

/// Group records by category, keeping first-seen order.
pub fn by_category(recs: &[Map<String, Value>]) -> IndexMap<String, Vec<&Map<String, Value>>> {
    let mut out: IndexMap<String, Vec<&Map<String, Value>>> = IndexMap::new();
    for r in recs {
        out.entry(r["category"].as_str().unwrap_or("").to_string()).or_default().push(r);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_dates() {
        assert_eq!(safe_filename("..%2F..%2Fevil%20receipt.jpg"), "evil receipt.jpg");
        assert_eq!(safe_filename("a\\b\\c d?.pdf"), "c d_.pdf");
        assert_eq!(ascii_name("ré ceipt.jpg"), "r_ ceipt.jpg");
        let d = NaiveDate::from_ymd_opt(2026, 1, 31).unwrap();
        assert_eq!(add_months(d, 1), NaiveDate::from_ymd_opt(2026, 2, 28).unwrap());
        assert_eq!(add_months(d, 12), NaiveDate::from_ymd_opt(2027, 1, 31).unwrap());
        assert!(parse_date("yesterday").is_none());
    }
}
