//! Small helpers shared across the app.

use std::path::PathBuf;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::Local;

/// A thread-safe flag you can wait on (Python's `threading.Event`).
#[derive(Default)]
pub struct Event {
    flag: Mutex<bool>,
    cv: Condvar,
}

impl Event {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set(&self) {
        *self.flag.lock().unwrap() = true;
        self.cv.notify_all();
    }
    pub fn clear(&self) {
        *self.flag.lock().unwrap() = false;
    }
    pub fn is_set(&self) -> bool {
        *self.flag.lock().unwrap()
    }
    /// Wait until set or the timeout passes. Returns whether it's set.
    pub fn wait(&self, timeout: Duration) -> bool {
        let g = self.flag.lock().unwrap();
        if *g {
            return true;
        }
        let (g, _) = self.cv.wait_timeout_while(g, timeout, |f| !*f).unwrap();
        *g
    }
    /// Wait with no timeout.
    pub fn wait_forever(&self) {
        let g = self.flag.lock().unwrap();
        let _g = self.cv.wait_while(g, |f| !*f).unwrap();
    }
}

/// Wait on an Event for a number of seconds given as f64 (negative = 0).
pub fn wait_secs(ev: &Event, secs: f64) -> bool {
    ev.wait(Duration::from_secs_f64(secs.max(0.0)))
}

/// Round to `digits` decimals, half to even like Python's `round()`.
pub fn round_to(x: f64, digits: i32) -> f64 {
    if !x.is_finite() {
        return x;
    }
    let m = 10f64.powi(digits);
    let r = (x * m).round_ties_even() / m;
    if r == 0.0 {
        0.0 // no "-0.0"
    } else {
        r
    }
}

/// Python's `round(x)` (to the nearest integer, half to even).
pub fn round_int(x: f64) -> i64 {
    x.round_ties_even() as i64
}

/// How Python prints a float with `str()`: `750.0`, `12.6`, `0.1`.
pub fn py_float(x: f64) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    format!("{x:?}")
}

/// Python's `f"{v:g}"`: 6 significant digits, trailing zeros dropped.
pub fn fmt_g(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    if !v.is_finite() {
        return py_float(v);
    }
    let exp = v.abs().log10().floor() as i32;
    if !(-4..6).contains(&exp) {
        let s = format!("{:.5e}", v);
        let (mant, e) = s.split_once('e').unwrap();
        let mant = trim_zeros(mant);
        let e: i32 = e.parse().unwrap();
        return format!("{mant}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs());
    }
    let decimals = (5 - exp).max(0) as usize;
    let s = format!("{:.*}", decimals, v);
    // rounding can carry into a new digit (999999.5 -> 1000000); fall back to exponent form then
    if s.trim_start_matches('-').split('.').next().unwrap().len() > 6 {
        return fmt_g_exp(v);
    }
    trim_zeros(&s)
}

fn fmt_g_exp(v: f64) -> String {
    let s = format!("{:.5e}", v);
    let (mant, e) = s.split_once('e').unwrap();
    let e: i32 = e.parse().unwrap();
    format!("{}e{}{:02}", trim_zeros(mant), if e < 0 { '-' } else { '+' }, e.abs())
}

fn trim_zeros(s: &str) -> String {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s.to_string()
    }
}

/// `1234567` -> `1,234,567` (Python's `f"{n:,}"`).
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

/// `f"{v:,.{digits}f}"`.
pub fn thousands_f(v: f64, digits: usize) -> String {
    let s = format!("{:.*}", digits, v.abs());
    let (int, frac) = s.split_once('.').map(|(a, b)| (a.to_string(), Some(b.to_string()))).unwrap_or((s.clone(), None));
    let int_n: i64 = int.parse().unwrap_or(0);
    let mut out = thousands(int_n);
    if let Some(f) = frac {
        out.push('.');
        out.push_str(&f);
    }
    if v < 0.0 && v.abs() >= 0.5 * 10f64.powi(-(digits as i32)) {
        out.insert(0, '-');
    }
    out
}

/// Bytes as spaced uppercase hex: `62 26 62`.
pub fn hex_spaced(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ")
}

/// Bytes as compact uppercase hex.
pub fn hex_upper(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

/// Parse hex (spaces allowed). None if it isn't whole bytes of hex.
pub fn from_hex(s: &str) -> Option<Vec<u8>> {
    let h: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if h.len() % 2 != 0 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).ok()).collect()
}

/// Seconds since the epoch, like Python's `time.time()`.
pub fn unix_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Local time like `datetime.now().isoformat(timespec="seconds")`.
pub fn now_iso_seconds() -> String {
    Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
}

/// Local time like `datetime.now().isoformat(timespec="milliseconds")`.
pub fn now_iso_millis() -> String {
    Local::now().format("%Y-%m-%dT%H:%M:%S%.3f").to_string()
}

/// `20261116-142233`, for file names.
pub fn file_stamp() -> String {
    Local::now().format("%Y%m%d-%H%M%S").to_string()
}

/// The user's home folder.
pub fn home_dir() -> PathBuf {
    #[cfg(windows)]
    let v = std::env::var_os("USERPROFILE");
    #[cfg(not(windows))]
    let v = std::env::var_os("HOME");
    v.map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// `secrets.token_urlsafe(n)`: n random bytes, base64url without padding.
pub fn token_urlsafe(n: usize) -> String {
    let mut buf = vec![0u8; n];
    getrandom::getrandom(&mut buf).expect("no OS randomness");
    base64url(&buf)
}

/// `secrets.token_hex(n)`.
pub fn token_hex(n: usize) -> String {
    let mut buf = vec![0u8; n];
    getrandom::getrandom(&mut buf).expect("no OS randomness");
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn base64url(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        let chars = chunk.len() + 1;
        for i in 0..chars {
            out.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// Constant-time byte comparison (for keys and tokens).
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Python `repr()` of a string, for messages like `Header 'xyz' doesn't look right`.
pub fn py_repr(s: &str) -> String {
    if s.contains('\'') && !s.contains('"') {
        format!("\"{s}\"")
    } else {
        format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
    }
}

/// First line of an error, for short UI messages.
pub fn first_line(s: &str) -> String {
    s.trim().lines().next().unwrap_or("").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_number_formats() {
        assert_eq!(py_float(750.0), "750.0");
        assert_eq!(py_float(12.6), "12.6");
        assert_eq!(fmt_g(60.0), "60");
        assert_eq!(fmt_g(2.5), "2.5");
        assert_eq!(fmt_g(1234567.0), "1.23457e+06");
        assert_eq!(fmt_g(0.0001), "0.0001");
        assert_eq!(fmt_g(0.00001), "1e-05");
        assert_eq!(thousands(31200), "31,200");
        assert_eq!(thousands(-1200), "-1,200");
        assert_eq!(thousands_f(1234.5, 2), "1,234.50");
        assert_eq!(round_to(0.125, 2), 0.12); // ties go to even, like Python
        assert_eq!(round_to(0.5, 0), 0.0);
        assert_eq!(round_int(2.5), 2);
        assert_eq!(base64url(b"hello"), "aGVsbG8");
        assert_eq!(token_urlsafe(18).len(), 24);
        assert_eq!(from_hex("62 26 62"), Some(vec![0x62, 0x26, 0x62]));
        assert_eq!(hex_spaced(&[0x51, 0x01]), "51 01");
    }
}
