//! 0BIDII server: self-hosted OBD dashboard, Link status and maintenance log.
//!
//! Runs on ZimaOS (or anything that runs a Linux binary). One static binary with the
//! web app built in, so it runs on a stock `alpine` image with no build step on the NAS.
//!
//! Env:
//!   OBIDII_PORT       HTTP port (default 8780)
//!   OBIDII_TLS_PORT   HTTPS port, used when <data>/tls/cert.pem + key.pem exist (default 8781)
//!   OBIDII_DATA       data folder (default /data)
//!   OBIDII_WEB        serve the web app from this folder instead of the built-in copy
//!   OBIDII_PASSWORD   optional password; when set, the API needs a login

pub mod export;
pub mod store;
pub mod web;

use std::fmt;

use serde_json::Value;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const APP_ID: &str = "0bidii";

pub const MAX_JSON: usize = 8 * 1024 * 1024;
pub const MAX_UPLOAD: usize = 30 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
}

impl ApiError {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        ApiError { status, message: message.into() }
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

impl From<rusqlite::Error> for ApiError {
    fn from(e: rusqlite::Error) -> Self {
        eprintln!("0bidii: database error: {e}");
        ApiError::new(500, "Server error (check the container log)")
    }
}

impl From<std::io::Error> for ApiError {
    fn from(e: std::io::Error) -> Self {
        eprintln!("0bidii: file error: {e}");
        ApiError::new(500, "Server error (check the container log)")
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

/// Python-style number coercion: numbers pass, numeric strings (commas allowed) parse,
/// booleans and everything else are None.
pub fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64().filter(|f| f.is_finite()),
        Value::String(s) if !s.trim().is_empty() => s.trim().replace(',', "").parse::<f64>().ok().filter(|f| !f.is_nan()),
        _ => None,
    }
}

/// `num`, but keeps whole numbers as JSON integers (so 2500 stays 2500, not 2500.0).
pub fn num_value(v: &Value) -> Option<Value> {
    match v {
        Value::Number(n) if n.as_f64().is_some_and(f64::is_finite) => Some(v.clone()),
        _ => num(v).map(|f| serde_json::json!(f)),
    }
}

pub fn now_iso() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// `1234567` -> `1,234,567`.
pub fn thousands(n: i64) -> String {
    let s = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 {
        format!("-{out}")
    } else {
        out
    }
}

/// `$1,234.50`
pub fn money(v: f64) -> String {
    let cents = (v.abs() * 100.0).round() as i64;
    let s = format!("${}.{:02}", thousands(cents / 100), cents % 100);
    if v < 0.0 && cents > 0 {
        format!("-{s}")
    } else {
        s
    }
}

/// Python's `f"{v:g}"`.
pub fn fmt_g(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    let exp = v.abs().log10().floor() as i32;
    let trim = |s: String| if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    if (-4..6).contains(&exp) {
        let s = format!("{:.*}", (5 - exp).max(0) as usize, v);
        if s.trim_start_matches('-').split('.').next().unwrap_or("").len() <= 6 {
            return trim(s);
        }
    }
    let s = format!("{:.5e}", v);
    let (mant, e) = s.split_once('e').unwrap();
    let e: i32 = e.parse().unwrap();
    format!("{}e{}{:02}", trim(mant.to_string()), if e < 0 { '-' } else { '+' }, e.abs())
}

pub fn random_hex(n: usize) -> String {
    let mut buf = vec![0u8; n];
    getrandom::getrandom(&mut buf).expect("no OS randomness");
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn helpers() {
        assert_eq!(num(&json!("31,200")), Some(31200.0));
        assert_eq!(num(&json!(true)), None);
        assert_eq!(num(&json!("")), None);
        assert_eq!(money(42.5), "$42.50");
        assert_eq!(money(1234.567), "$1,234.57");
        assert_eq!(fmt_g(60.0), "60");
        assert_eq!(fmt_g(1.5), "1.5");
        assert_eq!(fmt_g(2560.0), "2560");
        assert_eq!(thousands(35000), "35,000");
    }
}
