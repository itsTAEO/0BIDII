//! Low-level ELM327 driver with a read-only default and a gated write path.
//!
//! Every command that reaches the adapter goes through one of three choke points:
//!
//! * [`Elm327::at`]    – adapter configuration commands, checked against an allow-list
//! * [`Elm327::query`] – OBD/UDS reads, checked against [`READ_ONLY_SERVICES`]
//! * [`Elm327::write`] – clears, resets and writes. Only services in [`WRITE_SERVICES`],
//!   and only with a single-use [`WritePermit`], which `service.rs` hands out after
//!   its safety checks (car stopped, engine off, battery healthy, typed confirmation).
//!
//! [`NEVER_SERVICES`] (ECU flashing, raw memory writes, silencing the bus) are refused
//! always, permit or not.

use std::any::Any;
use std::collections::HashMap;
use std::sync::LazyLock;
use std::thread::sleep;
use std::time::{Duration, Instant};

use regex::Regex;

use crate::error::{Error, Result};
use crate::util::{hex_upper, py_repr};

// ---------------------------------------------------------------------------
// Safety
// ---------------------------------------------------------------------------

/// Diagnostic services this app is allowed to send. All of them only *read*.
pub const READ_ONLY_SERVICES: &[(u8, &str)] = &[
    (0x01, "Show current data"),
    (0x02, "Show freeze-frame data"),
    (0x03, "Show stored trouble codes"),
    (0x06, "On-board monitoring test results"),
    (0x07, "Show pending trouble codes"),
    (0x09, "Vehicle information (VIN, calibration)"),
    (0x0A, "Show permanent trouble codes"),
    (0x22, "Read data by identifier (manufacturer data)"),
];

/// Services that change something in a module. Each send needs a WritePermit.
pub const WRITE_SERVICES: &[(u8, &str)] = &[
    (0x04, "Clear trouble codes and freeze frames (OBD)"),
    (0x08, "On-board system test control"),
    (0x10, "Diagnostic session control"),
    (0x11, "ECU reset"),
    (0x14, "Clear diagnostic information (UDS)"),
    (0x27, "Security access"),
    (0x2E, "Write data by identifier"),
    (0x2F, "Input/output control"),
    (0x31, "Routine control"),
    (0x3E, "Tester present"),
];

/// Refused no matter what. Flashing or raw memory writes over a Bluetooth ELM327
/// can brick a module if the link drops for a moment; the others can silence
/// modules or hide faults while the car is in use.
pub const NEVER_SERVICES: &[(u8, &str)] = &[
    (0x28, "Communication control (can make modules stop talking)"),
    (0x34, "Request download (ECU flashing)"),
    (0x35, "Request upload (ECU flashing)"),
    (0x36, "Transfer data (ECU flashing)"),
    (0x37, "Request transfer exit (ECU flashing)"),
    (0x38, "Request file transfer (ECU flashing)"),
    (0x3D, "Write memory by address"),
    (0x83, "Access timing parameters"),
    (0x84, "Secured data transmission"),
    (0x85, "Control DTC setting (can hide faults)"),
    (0x86, "Response on event"),
    (0x87, "Link control (bus speed change)"),
];

pub const NEGATIVE_RESPONSES: &[(u8, &str)] = &[
    (0x10, "general reject"),
    (0x11, "service not supported"),
    (0x12, "sub-function not supported"),
    (0x13, "wrong message length or format"),
    (0x14, "response too long"),
    (0x21, "busy, try again"),
    (0x22, "conditions not correct (e.g. engine running, wrong session)"),
    (0x24, "request sequence error"),
    (0x31, "request out of range"),
    (0x33, "security access denied (unlock the module first)"),
    (0x35, "invalid key"),
    (0x36, "too many attempts"),
    (0x37, "time delay not expired"),
    (0x72, "general programming failure"),
    (0x78, "response pending"),
    (0x7E, "sub-function not supported in this session"),
    (0x7F, "service not supported in this session"),
];

fn lookup(table: &[(u8, &'static str)], sid: u8) -> Option<&'static str> {
    table.iter().find(|(k, _)| *k == sid).map(|(_, v)| *v)
}

pub fn read_only(sid: u8) -> Option<&'static str> {
    lookup(READ_ONLY_SERVICES, sid)
}
pub fn write_service(sid: u8) -> Option<&'static str> {
    lookup(WRITE_SERVICES, sid)
}
pub fn never_service(sid: u8) -> Option<&'static str> {
    lookup(NEVER_SERVICES, sid)
}
pub fn negative_response(code: u8) -> Option<&'static str> {
    lookup(NEGATIVE_RESPONSES, code)
}

pub fn describe_service(sid: u8) -> &'static str {
    read_only(sid).or_else(|| write_service(sid)).or_else(|| never_service(sid)).unwrap_or("unknown service")
}

static ALLOWED_AT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        "^AT(",
        "Z|D|I|@1|RV|DPN|DP|",
        "E[01]|L[01]|S[01]|H[01]|",
        "SP[0-9A-C]|AT[0-2]|ST[0-9A-F]{2}|",
        "CAF[01]|CFC[01]|",
        "CP[0-9A-F]{2}|SH[0-9A-F]{3}|SH[0-9A-F]{6}",
        ")$"
    ))
    .unwrap()
});

/// One approved write. Made by `service.rs` after its checks; valid once, briefly.
///
/// `Elm327::write` takes it by value, so a permit can't be used twice.
#[derive(Debug)]
pub struct WritePermit {
    pub service: u8,
    pub reason: String,
    expires: Instant,
}

impl WritePermit {
    pub fn new(service: u8, reason: impl Into<String>) -> Self {
        Self::with_ttl(service, reason, Duration::from_secs(30))
    }

    pub fn with_ttl(service: u8, reason: impl Into<String>, ttl: Duration) -> Self {
        WritePermit { service, reason: reason.into(), expires: Instant::now() + ttl }
    }

    fn consume(self, service: u8) -> Result<()> {
        if Instant::now() > self.expires {
            return Err(Error::safety("This write approval expired. Run the safety checks and confirm again."));
        }
        if service != self.service {
            return Err(Error::safety(format!("Approval was for service 0x{:02X}, not 0x{service:02X}.", self.service)));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Transports
// ---------------------------------------------------------------------------

/// Anything that speaks the ELM327 text protocol: serial port, RFCOMM socket, the demo car.
pub trait Transport: Send {
    fn write(&mut self, text: &str) -> Result<()>;
    /// Everything up to the `>` prompt.
    fn read_until_prompt(&mut self, timeout: Duration) -> Result<String>;
    fn close(&mut self) {}
    fn port(&self) -> String;
    fn as_any(&self) -> &dyn Any;
}

// ---------------------------------------------------------------------------
// Driver
// ---------------------------------------------------------------------------

/// ELM327 protocol numbers -> CAN identifier size.
fn can_id_bits(protocol: u8) -> Option<u8> {
    match protocol {
        6 | 8 => Some(11),
        7 | 9 => Some(29),
        _ => None,
    }
}

/// Request headers. 29-bit uses priority byte 0x18 (set with AT CP).
fn header_for(id_bits: u8, target: &str) -> &'static str {
    match (id_bits, target) {
        (11, "functional") => "7DF",
        (11, _) => "7E0",
        (_, "functional") => "DB33F1",
        _ => "DA10F1",
    }
}

static HDR11: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-7][0-9A-F]{2}$").unwrap());
static HDR29: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(18)?[0-9A-F]{6}$").unwrap());

/// Validate a request header the user typed: 3 hex digits (11-bit) or 6/8 (29-bit).
pub fn parse_header(text: &str, id_bits: Option<u8>) -> Result<String> {
    let h = text.trim().to_uppercase().replace(' ', "");
    if id_bits == Some(11) && HDR11.is_match(&h) {
        return Ok(h);
    }
    if id_bits == Some(29) && HDR29.is_match(&h) {
        return Ok(h);
    }
    let want = if id_bits == Some(11) { "3 hex digits like 7E0" } else { "6 or 8 hex digits like 18DA10F1" };
    Err(Error::safety(format!("Header {} doesn't look right for this car: use {want}.", py_repr(text))))
}

/// Response headers -> friendly module names.
fn responder(header: &str) -> Option<&'static str> {
    match header {
        "7E8" | "18DAF110" | "18DAF111" => Some("ECM"),
        "7E9" | "18DAF118" => Some("TCM"),
        _ => None,
    }
}

const ERROR_REPLIES: &[&str] =
    &["UNABLE TO CONNECT", "CAN ERROR", "BUS ERROR", "BUS INIT", "DATA ERROR", "BUFFER FULL", "FB ERROR", "LV RESET"];

#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    /// e.g. "ECM"
    pub module: String,
    /// raw response header
    pub header: String,
    /// ISO-TP reassembled payload, starting with the response SID
    pub payload: Vec<u8>,
}

impl Reply {
    pub fn positive(&self) -> bool {
        !self.payload.is_empty() && self.payload[0] != 0x7F
    }

    pub fn negative_code(&self) -> Option<u8> {
        if self.payload.len() >= 3 && self.payload[0] == 0x7F {
            Some(self.payload[2])
        } else {
            None
        }
    }
}

pub struct Elm327 {
    pub t: Box<dyn Transport>,
    pub timeout: Duration,
    pub protocol: Option<u8>,
    pub id_bits: Option<u8>,
    pub version: String,
    target: Option<String>,
    ecm_reachable: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct InitInfo {
    pub adapter: String,
    pub protocol: u8,
    pub can_id_bits: u8,
}

impl Elm327 {
    pub fn new(t: Box<dyn Transport>) -> Self {
        Elm327 {
            t,
            timeout: Duration::from_secs(2),
            protocol: None,
            id_bits: None,
            version: String::new(),
            target: None,
            ecm_reachable: true,
        }
    }

    // -- raw I/O

    fn send(&mut self, cmd: &str, timeout: Option<Duration>) -> Result<Vec<String>> {
        self.t.write(&format!("{cmd}\r"))?;
        let raw = self.t.read_until_prompt(timeout.unwrap_or(self.timeout))?;
        Ok(raw
            .replace('\r', "\n")
            .split('\n')
            .map(str::trim)
            .filter(|l| !l.is_empty() && *l != cmd && !l.to_uppercase().starts_with("SEARCHING"))
            .map(str::to_string)
            .collect())
    }

    pub fn at(&mut self, cmd: &str) -> Result<Vec<String>> {
        self.at_timeout(cmd, None)
    }

    pub fn at_timeout(&mut self, cmd: &str, timeout: Option<Duration>) -> Result<Vec<String>> {
        let cmd = cmd.to_uppercase().replace(' ', "");
        if !ALLOWED_AT.is_match(&cmd) {
            return Err(Error::safety(format!("Adapter command {} is not on the read-only allow-list.", py_repr(&cmd))));
        }
        self.send(&cmd, timeout)
    }

    // -- setup

    /// Reset the adapter, find the car's protocol, and pick request headers.
    pub fn initialize(&mut self) -> Result<InitInfo> {
        let ident = self.at_timeout("ATZ", Some(Duration::from_secs(5)))?;
        sleep(Duration::from_millis(300));
        self.version = ident.iter().find(|l| l.to_uppercase().contains("ELM")).cloned().unwrap_or_else(|| ident.join(" "));
        // Echo off, no spaces, adaptive timing 2 (shortest waits). Headers stay ON (not ATH0): the
        // parser needs them to tell the engine computer from the transmission and to reassemble
        // multi-frame replies per module.
        for cmd in ["ATE0", "ATL0", "ATS0", "ATH1", "ATCAF1", "ATAT2", "ATSP0"] {
            self.at(cmd)?;
        }
        // First request makes the adapter search for the protocol.
        let first = self.send("0100", Some(Duration::from_secs(12)))?;
        if first.iter().any(|l| l.to_uppercase().contains("UNABLE TO CONNECT")) {
            return Err(Error::adapter(
                "Adapter is on, but the car isn't answering. Turn the ignition ON (engine running is best) and try again.",
            ));
        }
        let dpn_lines = self.at("ATDPN")?;
        let dpn = dpn_lines.first().cloned().unwrap_or_else(|| "0".into()).to_uppercase();
        let dpn = dpn.trim_start_matches('A');
        let protocol = u8::from_str_radix(dpn, 16)
            .map_err(|_| Error::adapter(format!("Couldn't read protocol from adapter (got {}).", py_repr(dpn))))?;
        self.protocol = Some(protocol);
        let Some(bits) = can_id_bits(protocol) else {
            return Err(Error::adapter(format!(
                "Car is using protocol {protocol}, not CAN. This app is built for CAN cars (every 2008+ US car, including your Civic)."
            )));
        };
        self.id_bits = Some(bits);
        self.target = None;
        // Prefer talking to the engine computer directly; fall back if it won't answer.
        self.ecm_reachable = !self.query(0x01, &[0x00], "ecm", None)?.is_empty();
        Ok(InitInfo { adapter: self.version.clone(), protocol, can_id_bits: bits })
    }

    pub fn voltage(&mut self) -> Option<f64> {
        let lines = self.at("ATRV").ok()?;
        lines.first()?.to_uppercase().trim_end_matches('V').trim().parse().ok()
    }

    /// target: "ecm", "functional", or a raw request header like "18DA10F1" / "DA10F1" / "7E0".
    fn set_target(&mut self, target: &str) -> Result<()> {
        let mut target = target.to_string();
        if target == "ecm" && !self.ecm_reachable {
            target = "functional".into();
        }
        if self.target.as_deref() == Some(target.as_str()) {
            return Ok(());
        }
        let bits = self.id_bits.ok_or_else(|| Error::adapter("Adapter not initialized. Call connect() first."))?;
        let (priority, header) = if target == "ecm" || target == "functional" {
            ("18".to_string(), header_for(bits, &target).to_string())
        } else {
            let raw = parse_header(&target, Some(bits))?;
            if raw.len() == 8 {
                (raw[..2].to_string(), raw[2..].to_string())
            } else {
                ("18".to_string(), raw)
            }
        };
        if bits == 29 {
            self.at(&format!("ATCP{priority}"))?;
        }
        self.at(&format!("ATSH{header}"))?;
        self.target = Some(target);
        Ok(())
    }

    // -- requests

    /// Send one read-only request and return every module's reassembled reply.
    pub fn query(&mut self, service: u8, data: &[u8], target: &str, timeout: Option<Duration>) -> Result<Vec<Reply>> {
        if read_only(service).is_none() {
            return Err(Error::safety(format!("Service 0x{service:02X} is not read-only, so this app will never send it.")));
        }
        if self.id_bits.is_none() {
            return Err(Error::adapter("Adapter not initialized. Call connect() first."));
        }
        let cmd = format!("{service:02X}{}", hex_upper(data));
        self.set_target(target)?;
        let mut replies = Vec::new();
        for _attempt in 0..4 {
            let lines = self.send(&cmd, timeout)?;
            replies = self.parse(&lines)?;
            let pending = replies.iter().any(|r| r.payload.first() == Some(&0x7F) && r.negative_code() == Some(0x78));
            if !pending {
                return Ok(replies);
            }
            sleep(Duration::from_millis(250)); // module said "response pending" – ask again
        }
        Ok(replies.into_iter().filter(|r| r.negative_code() != Some(0x78)).collect())
    }

    /// Send one approved clear/reset/write request. See [`WritePermit`].
    pub fn write(
        &mut self,
        service: u8,
        data: &[u8],
        target: &str,
        permit: Option<WritePermit>,
        timeout: Option<Duration>,
    ) -> Result<Vec<Reply>> {
        if let Some(why) = never_service(service) {
            return Err(Error::safety(format!("0x{service:02X} ({why}) is never sent by this app.")));
        }
        if write_service(service).is_none() {
            return Err(Error::safety(format!("Service 0x{service:02X} isn't on the write list, so this app won't send it.")));
        }
        let Some(permit) = permit else {
            return Err(Error::safety("Writes need an approval from the safety checks."));
        };
        if self.id_bits.is_none() {
            return Err(Error::adapter("Adapter not initialized. Call connect() first."));
        }
        permit.consume(service)?;
        let cmd = format!("{service:02X}{}", hex_upper(data));
        self.set_target(target)?;
        // Sent exactly once, never retried: a blank line would make the ELM327 repeat it.
        // The adapter itself keeps listening when a module answers "response pending" (0x78).
        let lines = self.send(&cmd, Some(timeout.unwrap_or(Duration::from_secs(6))))?;
        self.parse(&lines)
    }

    fn parse(&self, lines: &[String]) -> Result<Vec<Reply>> {
        let hlen = if self.id_bits == Some(11) { 3 } else { 8 };
        let mut frames: HashMap<String, Vec<Vec<u8>>> = HashMap::new();
        let mut order: Vec<String> = Vec::new();
        for line in lines {
            let upper = line.to_uppercase();
            if matches!(upper.as_str(), "NO DATA" | "STOPPED" | "?" | "OK") {
                continue;
            }
            if ERROR_REPLIES.iter().any(|e| upper.contains(e)) {
                return Err(Error::adapter(format!("Adapter reported: {line}")));
            }
            let hexonly: String = upper.chars().filter(|c| c.is_ascii_hexdigit()).collect();
            if hexonly.len() <= hlen || (hexonly.len() - hlen) % 2 != 0 {
                continue; // unparseable line
            }
            let header = hexonly[..hlen].to_string();
            let Some(body) = crate::util::from_hex(&hexonly[hlen..]) else { continue };
            if !frames.contains_key(&header) {
                order.push(header.clone());
            }
            frames.entry(header).or_default().push(body);
        }
        let mut replies = Vec::new();
        for header in order {
            replies.extend(reassemble(&header, &frames[&header]));
        }
        Ok(replies)
    }

    pub fn close(&mut self) {
        self.t.close();
    }
}

/// ISO 15765-2 (ISO-TP) reassembly of single and multi-frame messages.
pub fn reassemble(header: &str, bodies: &[Vec<u8>]) -> Vec<Reply> {
    let module = responder(header).map(str::to_string).unwrap_or_else(|| header.to_string());
    let mut out = Vec::new();
    let mut buf: Vec<u8> = Vec::new();
    let mut expected = 0usize;
    for body in bodies {
        if body.is_empty() {
            continue;
        }
        match body[0] >> 4 {
            0 => {
                // single frame
                let length = (body[0] & 0x0F) as usize;
                let end = (1 + length).min(body.len());
                out.push(Reply { module: module.clone(), header: header.to_string(), payload: body[1..end].to_vec() });
            }
            1 if body.len() >= 2 => {
                // first frame
                expected = (((body[0] & 0x0F) as usize) << 8) | body[1] as usize;
                buf = body[2..].to_vec();
            }
            2 if expected > 0 => {
                // consecutive frame
                buf.extend_from_slice(&body[1..]);
                if buf.len() >= expected {
                    out.push(Reply { module: module.clone(), header: header.to_string(), payload: buf[..expected].to_vec() });
                    buf.clear();
                    expected = 0;
                }
            }
            _ => {}
        }
    }
    if expected > 0 && !buf.is_empty() {
        // truncated multi-frame – return what we have
        out.push(Reply { module, header: header.to_string(), payload: buf });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_tp_reassembly_with_padding() {
        let frames: Vec<Vec<u8>> =
            ["1014490201313233", "2134353637383930", "2241424344454647"].iter().map(|h| crate::util::from_hex(h).unwrap()).collect();
        let r = reassemble("18DAF110", &frames);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].module, "ECM");
        let mut want = vec![0x49, 0x02, 0x01];
        want.extend_from_slice(&b"1234567890ABCDEFG"[..0x14 - 3]);
        assert_eq!(r[0].payload, want);
    }

    #[test]
    fn header_injection_is_refused() {
        assert!(parse_header("7E0;ATMA", Some(11)).is_err());
        assert!(parse_header("18DA10F1", Some(29)).is_ok());
        assert!(parse_header("DA10F1", Some(29)).is_ok());
        assert!(parse_header("7E0", Some(29)).is_err());
    }

    #[test]
    fn at_allow_list() {
        for ok in ["ATZ", "ATSH7E0", "ATSHDA10F1", "ATCP18", "ATRV", "ATSP0"] {
            assert!(ALLOWED_AT.is_match(ok), "{ok}");
        }
        for bad in ["ATMA", "ATWS", "ATPP0CSV01", "ATBRD23", "ATSH7E0;04"] {
            assert!(!ALLOWED_AT.is_match(bad), "{bad}");
        }
    }
}
