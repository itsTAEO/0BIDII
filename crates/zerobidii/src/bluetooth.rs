//! Bluetooth helpers for Linux: scan, pair and trust an adapter via BlueZ's bluetoothctl.
//!
//! Pairing is the one thing here that changes your computer (it adds the adapter to
//! your Bluetooth devices, same as the system settings would). It never touches the car.
//! On macOS/Windows apps can't pair classic Bluetooth devices themselves, so the GUI
//! shows the system-settings steps instead.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::LazyLock;
use std::thread;
use std::time::{Duration, Instant};

use indexmap::IndexMap;
use regex::Regex;
use serde::Serialize;

use crate::error::{Error, Result};
use crate::util::py_repr;

static MAC_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([0-9A-F]{2}:){5}[0-9A-F]{2}$").unwrap());
pub static PIN_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9]{4,16}$").unwrap());
static ANSI: LazyLock<Regex> = LazyLock::new(|| Regex::new("\x1b\\[[0-9;?]*[A-Za-z]|\x01|\x02").unwrap());
static DEVICE_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)Device ((?:[0-9A-F]{2}:){5}[0-9A-F]{2})(?: (.*))?$").unwrap());
static PROP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\w+): (.*)$").unwrap());
static FAILURE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"failed to pair[^\n]*|not available[^\n]*|authenticationfailed[^\n]*|authenticationrejected[^\n]*|connectionattemptfailed[^\n]*",
    )
    .unwrap()
});

pub const OBD_HINTS: &[&str] = &["veepeak", "obd", "elm", "vlink", "v-link", "vlinker", "obdlink", "konnwei", "car scanner"];

pub fn bluetoothctl_path() -> Option<String> {
    if let Some(p) = crate::env("BLUETOOTHCTL") {
        return Some(p);
    }
    which("bluetoothctl")
}

/// Find a program on PATH.
pub fn which(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for cand in [dir.join(name), dir.join(format!("{name}.exe"))] {
            if cand.is_file() {
                return Some(cand.to_string_lossy().into_owned());
            }
        }
    }
    None
}

/// Can this build open RFCOMM sockets directly (no rfcomm bind / root)?
pub fn sockets_supported() -> bool {
    crate::serial::rfcomm_supported()
}

pub fn normalize_mac(mac: &str) -> Result<String> {
    let m = mac.trim().to_uppercase().replace('-', ":");
    if !MAC_RE.is_match(&m) {
        return Err(Error::Bluetooth(format!("{} isn't a Bluetooth address (looks like 00:1D:A5:68:98:8B).", py_repr(&m))));
    }
    Ok(m)
}

pub fn likely_obd(name: &str) -> bool {
    let n = name.to_lowercase();
    !n.is_empty() && OBD_HINTS.iter().any(|h| n.contains(h))
}

fn clean(text: &str) -> String {
    ANSI.replace_all(text, "").into_owned()
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Device {
    pub mac: String,
    pub name: String,
    pub paired: bool,
    pub likely_obd: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct PairResult {
    pub mac: String,
    pub paired: bool,
    pub trusted: bool,
    pub message: String,
}

pub struct BluetoothCtl {
    pub path: Option<String>,
}

impl Default for BluetoothCtl {
    fn default() -> Self {
        BluetoothCtl { path: bluetoothctl_path() }
    }
}

impl BluetoothCtl {
    pub fn available(&self) -> bool {
        if crate::env("BLUETOOTHCTL").is_some() {
            return true;
        }
        self.path.is_some() && cfg!(target_os = "linux")
    }

    fn need_path(&self) -> Result<&str> {
        self.path.as_deref().ok_or_else(|| Error::Bluetooth("bluetoothctl isn't installed (Fedora: sudo dnf install bluez).".into()))
    }

    fn run(&self, args: &[&str], timeout: Duration) -> Result<String> {
        let path = self.need_path()?;
        let mut child = Command::new(path).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let mut out = child.stdout.take().unwrap();
        let mut err = child.stderr.take().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut s = String::new();
            let _ = out.read_to_string(&mut s);
            let mut e = String::new();
            let _ = err.read_to_string(&mut e);
            let _ = tx.send(s + &e);
        });
        let text = match rx.recv_timeout(timeout) {
            Ok(t) => t,
            Err(_) => {
                let _ = child.kill();
                String::new()
            }
        };
        let _ = child.wait();
        Ok(clean(&text))
    }

    // -- listing

    pub fn parse_devices(text: &str) -> IndexMap<String, String> {
        let mut found: IndexMap<String, String> = IndexMap::new();
        for line in text.lines() {
            let Some(m) = DEVICE_LINE.captures(line.trim()) else { continue };
            let mac = m[1].to_uppercase();
            let mut name = m.get(2).map(|x| x.as_str().trim().to_string()).unwrap_or_default();
            if let Some(p) = PROP.captures(&name.clone()) {
                // "[CHG] Device X Name: Foo" style property updates
                name = if &p[1] == "Name" || &p[1] == "Alias" { p[2].trim().to_string() } else { String::new() };
            }
            if name.replace('-', ":").to_uppercase() == mac {
                name.clear();
            }
            let keep = if name.is_empty() { found.get(&mac).cloned().unwrap_or_default() } else { name };
            found.insert(mac, keep);
        }
        found
    }

    pub fn paired(&self) -> Result<IndexMap<String, String>> {
        let mut text = self.run(&["devices", "Paired"], Duration::from_secs(15))?;
        if text.contains("Invalid") || Self::parse_devices(&text).is_empty() {
            let legacy = self.run(&["paired-devices"], Duration::from_secs(15))?;
            if !legacy.contains("Invalid") {
                text = legacy;
            }
        }
        Ok(Self::parse_devices(&text))
    }

    pub fn known(&self) -> Result<IndexMap<String, String>> {
        Ok(Self::parse_devices(&self.run(&["devices"], Duration::from_secs(15))?))
    }

    /// Discover nearby devices for `seconds`, calling on_found(mac, name) as they appear.
    pub fn scan(&self, seconds: u64, mut on_found: impl FnMut(&str, &str)) -> Result<Vec<Device>> {
        let seconds = seconds.clamp(4, 30);
        self.run(&["power", "on"], Duration::from_secs(8))?;
        let path = self.need_path()?;
        let mut child = Command::new(path)
            .args(["--timeout", &seconds.to_string(), "scan", "on"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel::<String>();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(|l| l.ok()) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut seen: IndexMap<String, String> = IndexMap::new();
        let deadline = Instant::now() + Duration::from_secs(seconds + 5);
        while Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(line) => {
                    let line = clean(&line);
                    let line = line.trim();
                    if line.contains("Device") && (line.contains("[NEW]") || line.contains("[CHG]")) {
                        for (mac, name) in Self::parse_devices(line) {
                            let prev = seen.get(&mac).cloned();
                            if prev.is_none() || (!name.is_empty() && prev.as_deref() == Some("")) {
                                let v = if name.is_empty() { prev.unwrap_or_default() } else { name };
                                seen.insert(mac.clone(), v.clone());
                                on_found(&mac, &v);
                            }
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Ok(Some(_)) = child.try_wait() {
                        // drain what's left
                        while let Ok(line) = rx.recv_timeout(Duration::from_millis(50)) {
                            let line = clean(&line);
                            for (mac, name) in Self::parse_devices(line.trim()) {
                                if !seen.contains_key(&mac) || (!name.is_empty() && seen[&mac].is_empty()) {
                                    seen.insert(mac.clone(), name.clone());
                                    on_found(&mac, &name);
                                }
                            }
                        }
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        let names = self.known().unwrap_or_default();
        let paired = self.paired().unwrap_or_default();
        let mut out: Vec<Device> = seen
            .iter()
            .map(|(mac, n)| {
                let name = if n.is_empty() { names.get(mac).cloned().unwrap_or_default() } else { n.clone() };
                Device { mac: mac.clone(), likely_obd: likely_obd(&name), paired: paired.contains_key(mac), name }
            })
            .collect();
        out.sort_by_key(|d| (!d.likely_obd, d.name.is_empty(), d.name.to_lowercase()));
        Ok(out)
    }

    // -- pairing

    /// Pair + trust. Answers PIN / passkey prompts automatically.
    pub fn pair(&self, mac: &str, pin: &str, timeout: Duration, log: &dyn Fn(&str)) -> Result<PairResult> {
        let mac = normalize_mac(mac)?;
        let pin = if pin.trim().is_empty() { "1234".to_string() } else { pin.trim().to_string() };
        if !PIN_RE.is_match(&pin) {
            return Err(Error::Bluetooth("The PIN should be 4 to 16 digits (Veepeak's is usually 1234).".into()));
        }
        let path = self.need_path()?;
        let mut child = Command::new(path).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let mut stdin = child.stdin.take().unwrap();
        let (tx, rx) = mpsc::channel::<String>();
        for stream in [Box::new(child.stdout.take().unwrap()) as Box<dyn Read + Send>, Box::new(child.stderr.take().unwrap())] {
            let tx = tx.clone();
            thread::spawn(move || {
                let mut s = stream;
                let mut buf = [0u8; 4096];
                while let Ok(n) = s.read(&mut buf) {
                    if n == 0 || tx.send(clean(&String::from_utf8_lossy(&buf[..n]))).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        let mut send = |cmd: &str| {
            let _ = stdin.write_all(format!("{cmd}\n").as_bytes());
            let _ = stdin.flush();
        };

        let mut buf = String::new();
        let mut result = PairResult { mac: mac.clone(), ..Default::default() };
        send("power on");
        send("agent KeyboardOnly");
        send("default-agent");
        log("Asking the adapter to pair…");
        send(&format!("pair {mac}"));
        let deadline = Instant::now() + timeout;
        let (mut sent_pin, mut sent_yes) = (false, false);
        let mut finished = false;
        while Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(300)) {
                Ok(chunk) => buf.push_str(&chunk),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    finished = true;
                }
            }
            let low = buf.to_lowercase();
            if (low.contains("enter pin code") || low.contains("enter passkey")) && !sent_pin {
                sent_pin = true;
                log(&format!("Sending PIN {pin}…"));
                send(&pin);
            }
            if (low.contains("confirm passkey") || low.contains("authorize service") || low.contains("(yes/no)")) && !sent_yes {
                sent_yes = true;
                send("yes");
            }
            if low.contains("pairing successful") || low.contains("alreadyexists") || low.contains("already paired") {
                result.paired = true;
                break;
            }
            if let Some(m) = FAILURE.find(&low) {
                result.message = explain_failure(m.as_str());
                break;
            }
            if finished {
                break;
            }
        }
        if !result.paired && result.message.is_empty() {
            result.message = "The adapter didn't answer in time. Make sure it's plugged in, the ignition is on, and nothing else (like your phone) is connected to it.".into();
        }
        if result.paired {
            log("Paired. Marking it as trusted…");
            send(&format!("trust {mac}"));
            let t_end = Instant::now() + Duration::from_secs(6);
            while Instant::now() < t_end {
                if let Ok(chunk) = rx.recv_timeout(Duration::from_millis(300)) {
                    buf.push_str(&chunk);
                }
                let low = buf.to_lowercase();
                if low.contains("trust succeeded") || low.contains("trusted: yes") {
                    result.trusted = true;
                    break;
                }
            }
            result.message = if result.trusted { "Paired and trusted.".into() } else { "Paired.".into() };
        }
        send("quit");
        drop(stdin);
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end {
            if let Ok(Some(_)) = child.try_wait() {
                return Ok(result);
            }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
        Ok(result)
    }
}

fn explain_failure(text: &str) -> String {
    let t = text.to_lowercase();
    if t.contains("authentication") {
        return "Pairing was rejected: the PIN was probably wrong. Veepeak adapters use 1234; some others use 0000.".into();
    }
    if t.contains("not available") {
        return "Your computer doesn't see that adapter anymore. Run the scan again with the ignition on.".into();
    }
    if t.contains("connectionattemptfailed") || t.contains("page timeout") {
        return "Couldn't reach the adapter. Is your phone connected to it? Disconnect it there and try again.".into();
    }
    format!("Pairing failed ({}).", text.trim())
}

// ---------------------------------------------------------------------- platform help

pub fn platform() -> &'static str {
    if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}

pub fn pairing_steps() -> Vec<&'static str> {
    match platform() {
        "win32" => vec![
            "Plug the Veepeak into the OBD port and turn the ignition on.",
            "Open Settings → Bluetooth & devices → Add device → Bluetooth, then pick VEEPEAK. If it asks for a PIN, enter 1234.",
            "Open Bluetooth & devices → Devices → More Bluetooth settings → COM Ports, and note the Outgoing port (like COM5).",
            "Come back here, press Refresh, and connect to that COM port.",
        ],
        "darwin" => vec![
            "Plug the Veepeak into the OBD port and turn the ignition on.",
            "Open System Settings → Bluetooth and connect VEEPEAK. If it asks for a PIN, enter 1234.",
            "Come back here and press Refresh. Pick the port named like /dev/cu.VEEPEAK.",
            "No VEEPEAK port? macOS isn't exposing it as a serial port; a Windows or Linux laptop works more reliably.",
        ],
        _ => vec![
            "Plug the Veepeak into the OBD port and turn the ignition on.",
            "Open your Bluetooth settings and pair VEEPEAK (PIN 1234 if asked).",
            "Come back here and press Refresh, then connect to it.",
            "Pairing from inside this app needs bluetoothctl (Fedora: sudo dnf install bluez).",
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_device_lines() {
        let d = BluetoothCtl::parse_devices(
            "Device 00:1D:A5:68:98:8B VEEPEAK\n[CHG] Device AA:BB:CC:DD:EE:FF Name: Mateo's Headphones\n[NEW] Device 11:22:33:44:55:66 11-22-33-44-55-66\n[CHG] Device 00:1D:A5:68:98:8B RSSI: -60",
        );
        assert_eq!(d["00:1D:A5:68:98:8B"], "VEEPEAK");
        assert_eq!(d["AA:BB:CC:DD:EE:FF"], "Mateo's Headphones");
        assert_eq!(d["11:22:33:44:55:66"], "");
        assert!(normalize_mac("00-1d-a5-68-98-8b").is_ok());
        assert!(normalize_mac("not-a-mac").is_err());
        assert!(likely_obd("VEEPEAK") && !likely_obd("") && !likely_obd("Headphones"));
    }
}
