//! A pretend ELM327 + Civic Si, so the app can be tried without the car.
//!
//! It speaks the same text protocol as a real adapter (29-bit CAN like a Honda,
//! ISO-TP multi-frame replies, multi-PID requests) and loops through a short
//! drive: idle -> cruise -> a boost pull -> cruise.

use std::any::Any;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::elm327::Transport;
use crate::error::Result;
use crate::util::round_int;

/// ECM -> tester
const HEADER: &str = "18DAF110";
/// Gauge cluster (combination meter), where the demo hides Honda's oil life.
const METER_REQ: &str = "DA60F1";
pub const METER_OIL_DID: u16 = 0x2210;
pub const DEMO_VIN: &str = "2HGFE1E54PH000001"; // synthetic 2023 Honda (Canada) VIN

/// 0xA6 (odometer) left out on purpose: like many Hondas, the demo car doesn't answer it.
/// Like the forum's 2017 Civic dump: 05/0F/10 not supported, 68 marked unsupported but answers anyway.
/// No 5C (oil temp): the 1.5T has no oil temperature sensor, so the demo doesn't either.
const SUPPORTED: &[u8] = &[
    0x01, 0x03, 0x04, 0x06, 0x07, 0x0B, 0x0C, 0x0D, 0x0E, 0x11, 0x15, 0x1C, 0x1F, 0x20, 0x21, 0x23, 0x24, 0x2F, 0x31, 0x33, 0x3C, 0x40,
    0x41, 0x42, 0x43, 0x44, 0x46, 0x47, 0x49, 0x4A, 0x4C, 0x51, 0x5E, 0x60, 0x67,
];

/// Demo ECU software version (mode 09 04) and its checksum (mode 09 06). Synthetic.
pub const DEMO_CALID: &str = "37805-6CT-A110";
pub const DEMO_CVN: [u8; 4] = [0x1A, 0x2B, 0x3C, 0x4D];

pub struct MockCar {
    pub t0: Instant,
    /// Ignition on, engine off: what clearing codes / resets need.
    pub engine_off: bool,
    pub mil: bool,
    /// The car has a stored code (P0301) until it's cleared.
    pub with_codes: bool,
    /// Honda's Maintenance Minder %, hidden in a cluster DID.
    pub oil_pct: u8,
    /// km since codes were last cleared.
    pub dsc_km_base: f64,
    /// Tests: pretend the battery reads this.
    pub volts_override: Option<f64>,
    /// Mode 06 misfire counts, cylinders 1-4: this drive (TID 0C) and 10-drive average (TID 0B).
    pub misfires: [u16; 4],
    pub misfire_avg: [u16; 4],
    /// Mode 06 unit/scaling ID the demo reports for misfire counts (0x24 = counts).
    pub misfire_uasid: u8,
}

#[derive(Debug, Clone, Copy)]
pub struct CarState {
    pub rpm: f64,
    pub kph: f64,
    pub throttle: f64,
    pub map: f64,
    pub baro: f64,
    pub load: f64,
    pub timing: f64,
    pub stft: f64,
    pub ltft: f64,
    pub ect: f64,
    pub iat1: f64,
    pub iat2: f64,
    pub rail_kpa: f64,
    pub lambda_cmd: f64,
    pub o2: f64,
    pub cat: f64,
    pub volts: f64,
    pub knock: f64,
}

impl Default for MockCar {
    fn default() -> Self {
        MockCar {
            t0: Instant::now(),
            engine_off: false,
            mil: false,
            with_codes: std::env::var("OBIDI_MOCK_DTC").as_deref() == Ok("1"),
            oil_pct: 73,
            dsc_km_base: 4210.0,
            volts_override: None,
            misfires: [0, 2, 0, 1],
            misfire_avg: [1, 1, 0, 1],
            misfire_uasid: 0x24,
        }
    }
}

impl MockCar {
    fn elapsed(&self) -> f64 {
        self.t0.elapsed().as_secs_f64()
    }

    /// Jump `secs` into the drive loop (tests: 40 s = mid boost pull).
    pub fn jump_to(&mut self, secs: u64) {
        self.t0 = Instant::now().checked_sub(Duration::from_secs(secs)).unwrap_or_else(Instant::now);
    }

    pub fn dsc_km(&self) -> i64 {
        (self.dsc_km_base + self.elapsed() * 0.018) as i64
    }

    pub fn fuel_pct(&self) -> f64 {
        (62.0 - self.elapsed() * 0.002).max(3.0)
    }

    pub fn state(&self) -> CarState {
        let t = self.elapsed() % 60.0; // 60-second drive loop
        let warm = (self.elapsed() / 120.0).min(1.0);
        let (rpm, mph, thr, map_kpa) = if self.engine_off {
            (0.0, 0.0, 0.0, 101.0)
        } else if t < 10.0 {
            (750.0, 0.0, 0.0, 32.0) // idle
        } else if t < 35.0 {
            (2100.0 + 100.0 * t.sin(), 45.0, 14.0, 55.0) // cruise
        } else if t < 42.0 {
            let k = (t - 35.0) / 7.0; // boost pull
            (2500.0 + 4000.0 * k, 45.0 + 35.0 * k, 95.0, 100.0 + 95.0 * (k * 2.0).min(1.0))
        } else if t < 46.0 {
            (3000.0 - 200.0 * (t - 42.0), 75.0 - 3.0 * (t - 42.0), 0.0, 25.0) // coasting off the pull: fuel cut
        } else {
            (2200.0, 60.0, 16.0, 58.0) // back to cruise
        };
        let boosting = map_kpa > 101.0;
        let fuel_cut = !self.engine_off && thr == 0.0 && rpm > 1500.0;
        let ambient_c = 12.0;
        CarState {
            rpm,
            kph: mph / 0.621371,
            throttle: thr,
            map: map_kpa,
            baro: 101.0,
            load: if self.engine_off { 0.0 } else { (map_kpa / 2.0).min(100.0) },
            timing: if boosting { 8.0 } else { 22.0 },
            stft: 2.0 * (t * 1.7).sin(),
            ltft: -1.6,
            ect: 20.0 + 70.0 * warm,
            iat1: ambient_c + 3.0,
            iat2: if boosting { ambient_c + 6.0 + (map_kpa - 100.0) * 0.12 } else { ambient_c + 6.0 },
            rail_kpa: if boosting { 18000.0 } else { 5000.0 },
            lambda_cmd: if fuel_cut {
                1.999
            } else if boosting {
                0.82
            } else {
                1.0
            },
            o2: if fuel_cut {
                1.999
            } else if boosting {
                0.83
            } else {
                1.0 + 0.01 * (t * 3.0).sin()
            },
            cat: 450.0 + 100.0 * warm,
            volts: self.volts_override.unwrap_or(if self.engine_off { 12.6 } else { 14.2 }),
            knock: if boosting { 0.5 } else { 0.3 },
        }
    }

    pub fn pid_data(&self, pid: u8) -> Option<Vec<u8>> {
        let s = self.state();
        let u16b = |v: f64| (v.clamp(0.0, 65535.0) as u16).to_be_bytes().to_vec();
        let u8b = |v: f64| vec![round_int(v).clamp(0, 255) as u8];
        if matches!(pid, 0x00 | 0x20 | 0x40 | 0x60 | 0x80) {
            let mut bits: u32 = 0;
            for i in 0..32u32 {
                let n = pid as u32 + i + 1;
                if n <= 0xFF && SUPPORTED.contains(&(n as u8)) {
                    bits |= 1 << (31 - i);
                }
            }
            return Some(bits.to_be_bytes().to_vec());
        }
        Some(match pid {
            0x04 => u8b(s.load * 255.0 / 100.0),
            0x06 => u8b(s.stft * 128.0 / 100.0 + 128.0),
            0x07 => u8b(s.ltft * 128.0 / 100.0 + 128.0),
            0x0B => u8b(s.map),
            0x0C => u16b(s.rpm * 4.0),
            0x0D => u8b(s.kph),
            0x0E => u8b((s.timing + 64.0) * 2.0),
            0x11 => u8b(s.throttle * 255.0 / 100.0),
            0x1F => u16b(self.elapsed()),
            0x23 => u16b(s.rail_kpa / 10.0),
            0x24 => {
                let mut v = u16b(s.o2 * 65536.0 / 2.0);
                v.extend_from_slice(&[0x80, 0x00]);
                v
            }
            0x01 => vec![if self.mil { 0x81 } else { 0x00 }, 0x07, 0xE5, 0x00],
            // This drive cycle: misfire/fuel/components on; catalyst, evap, O2, heater enabled, catalyst + O2 not done yet
            0x41 => vec![0x00, 0x07, 0x65, 0x21],
            0x15 => vec![u8b(if s.o2 > 1.5 { 0.05 } else { 0.68 } * 200.0)[0], 0xFF],
            0x46 => u8b(12.0 + 40.0),
            0x4C => u8b(s.throttle.max(if self.engine_off { 0.0 } else { 3.0 }) * 255.0 / 100.0),
            0x5E => u16b(if self.engine_off || s.o2 > 1.5 { 0.0 } else { (0.6 + s.map / 30.0) * 20.0 }),
            0x2F => u8b(self.fuel_pct() * 255.0 / 100.0),
            0x31 => u16b(self.dsc_km() as f64),
            0x33 => u8b(s.baro),
            0x3C => u16b((s.cat + 40.0) * 10.0),
            0x42 => u16b(s.volts * 1000.0),
            0x43 => u16b(s.load * 255.0 / 100.0),
            0x44 => u16b(s.lambda_cmd * 32768.0),
            0x47 | 0x49 => u8b(s.throttle * 255.0 / 100.0),
            0x4A => u8b(s.throttle * 255.0 / 200.0),
            0x67 => {
                let mut v = vec![0x01];
                v.extend(u8b(s.ect + 40.0));
                v.push(0x00);
                v
            }
            0x68 => {
                let mut v = vec![0x03];
                v.extend(u8b(s.iat1 + 40.0));
                v.extend(u8b(s.iat2 + 40.0));
                v.extend_from_slice(&[0, 0, 0, 0]);
                v
            }
            _ => return None,
        })
    }
}

impl MockCar {
    /// Mode 06 reply (CAN format): 46 then 9-byte records [MID TID UASID value min max].
    /// MID A0 = which misfire MIDs exist; A2-A5 = cylinders 1-4.
    pub fn mode06(&self, mid: u8) -> Option<Vec<u8>> {
        match mid {
            0xA0 => Some(vec![0x46, 0xA0, 0xF8, 0x00, 0x00, 0x00]), // A1-A5
            0xA2..=0xA5 => {
                let i = (mid - 0xA2) as usize;
                let mut v = vec![0x46];
                for (tid, val) in [(0x0B, self.misfire_avg[i]), (0x0C, self.misfires[i])] {
                    v.extend_from_slice(&[mid, tid, self.misfire_uasid]);
                    v.extend_from_slice(&val.to_be_bytes());
                    v.extend_from_slice(&[0, 0, 0xFF, 0xFF]);
                }
                Some(v)
            }
            _ => None,
        }
    }
}

pub struct MockTransport {
    pub car: Arc<Mutex<MockCar>>,
    pub id_bits: u8,
    pub multi_pid: bool,
    headers: bool,
    spaces: bool,
    out: String,
    /// Everything the app sent (used by tests).
    pub sent: Arc<Mutex<Vec<String>>>,
    /// What ATSH last set (without priority).
    req_header: String,
}

impl Default for MockTransport {
    fn default() -> Self {
        Self::new(29, true)
    }
}

impl MockTransport {
    pub fn new(id_bits: u8, multi_pid: bool) -> Self {
        MockTransport {
            car: Arc::new(Mutex::new(MockCar::default())),
            id_bits,
            multi_pid,
            headers: false,
            spaces: true,
            out: String::new(),
            sent: Arc::new(Mutex::new(Vec::new())),
            req_header: "DB33F1".into(),
        }
    }

    fn handle(&mut self, cmd: &str) -> String {
        if let Some(body) = cmd.strip_prefix("AT") {
            match body {
                "Z" => {
                    self.headers = false;
                    self.spaces = true;
                    return "ELM327 v1.5 (mock)".into();
                }
                "RV" => return format!("{:.1}V", self.car.lock().unwrap().state().volts),
                "DPN" => return if self.id_bits == 29 { "A7".into() } else { "A6".into() },
                "H1" | "H0" => self.headers = body == "H1",
                "S0" | "S1" => self.spaces = body == "S1",
                _ => {}
            }
            if let Some(h) = body.strip_prefix("SH") {
                self.req_header = h.to_string();
            }
            return "OK".into();
        }
        let Some(raw) = crate::util::from_hex(cmd) else { return "?".into() };
        if raw.is_empty() {
            return "?".into();
        }
        let (service, args) = (raw[0], &raw[1..]);
        {
            let mut car = self.car.lock().unwrap();
            car.mil = car.with_codes;
        }
        if self.req_header.ends_with(METER_REQ) {
            return self.meter(service, args);
        }
        match self.respond(service, args) {
            None => "NO DATA".into(),
            Some(p) => self.frames(&p, None).join("\r"),
        }
    }

    fn respond(&mut self, service: u8, args: &[u8]) -> Option<Vec<u8>> {
        let mut car = self.car.lock().unwrap();
        Some(match service {
            0x01 => {
                let mut out = vec![0x41];
                let args = if self.multi_pid { args } else { &args[..args.len().min(1)] };
                for &pid in args {
                    if let Some(d) = car.pid_data(pid) {
                        out.push(pid);
                        out.extend(d);
                    }
                }
                if out.len() > 1 {
                    out
                } else {
                    return None;
                }
            }
            0x03 => {
                if car.with_codes {
                    vec![0x43, 0x01, 0x03, 0x01] // P0301
                } else {
                    vec![0x43, 0x00]
                }
            }
            0x07 | 0x0A => vec![service + 0x40, 0x00],
            0x04 => {
                // clear codes: only with the engine off, like the real thing
                if !car.engine_off {
                    return Some(vec![0x7F, 0x04, 0x22]);
                }
                car.with_codes = false;
                vec![0x44]
            }
            0x14 => {
                car.with_codes = false;
                vec![0x54]
            }
            0x11 if matches!(args.first(), Some(1..=3)) => vec![0x51, args[0]],
            0x10 if matches!(args.first(), Some(1) | Some(3)) => vec![0x50, args[0], 0x00, 0x32, 0x01, 0xF4],
            0x3E => vec![0x7E, 0x00],
            0x2E => vec![0x7F, 0x2E, 0x33], // security access denied: locked, like a real ECU
            0x02 => {
                let mut v = vec![0x42];
                v.extend_from_slice(&args[..args.len().min(2)]);
                v.extend_from_slice(if car.with_codes { &[0x03, 0x01] } else { &[0x00, 0x00] });
                v
            }
            0x06 => return car.mode06(args.first().copied()?),
            0x09 if args == [0x04] => {
                let mut v = vec![0x49, 0x04, 0x01];
                let mut cal = DEMO_CALID.as_bytes().to_vec();
                cal.resize(16, 0);
                v.extend(cal);
                v
            }
            0x09 if args == [0x06] => {
                let mut v = vec![0x49, 0x06, 0x01];
                v.extend_from_slice(&DEMO_CVN);
                v
            }
            0x09 if args == [0x02] => {
                let mut v = vec![0x49, 0x02, 0x01];
                v.extend_from_slice(DEMO_VIN.as_bytes());
                v
            }
            0x22 => {
                if args == [0x26, 0x62] {
                    vec![0x62, 0x26, 0x62, (car.state().knock * 255.0 / 1.99) as u8]
                } else {
                    vec![0x7F, 0x22, 0x31]
                }
            }
            _ => vec![0x7F, service, 0x11],
        })
    }

    /// The gauge cluster: answers manufacturer reads only. Oil life sits in DID 2210.
    fn meter(&self, service: u8, args: &[u8]) -> String {
        if service != 0x22 || args.len() != 2 {
            return "NO DATA".into();
        }
        let did = u16::from_be_bytes([args[0], args[1]]);
        let mut payload = vec![0x62, args[0], args[1]];
        match did {
            METER_OIL_DID => payload.extend_from_slice(&[0x01, 0x7F, self.car.lock().unwrap().oil_pct, 0x00]),
            0x2211 => payload.extend_from_slice(&[0x03, (crate::util::unix_now() as u64 % 7) as u8]),
            0xF190 => payload.extend_from_slice(DEMO_VIN.as_bytes()),
            _ => payload = vec![0x7F, 0x22, 0x31],
        }
        self.frames(&payload, Some("18DAF160")).join("\r")
    }

    fn frames(&self, payload: &[u8], header: Option<&str>) -> Vec<String> {
        let mut frames: Vec<Vec<u8>> = Vec::new();
        if payload.len() <= 7 {
            let mut f = vec![payload.len() as u8];
            f.extend_from_slice(payload);
            frames.push(f);
        } else {
            let n = payload.len();
            let mut f = vec![0x10 | (n >> 8) as u8, (n & 0xFF) as u8];
            f.extend_from_slice(&payload[..6]);
            frames.push(f);
            let mut rest = &payload[6..];
            let mut seq = 1u8;
            while !rest.is_empty() {
                let take = rest.len().min(7);
                let mut f = vec![0x20 | (seq & 0xF)];
                f.extend_from_slice(&rest[..take]);
                frames.push(f);
                rest = &rest[take..];
                seq = seq.wrapping_add(1);
            }
        }
        frames
            .into_iter()
            .map(|mut f| {
                f.resize(f.len().max(8), 0); // CAN padding
                let mut hexs = crate::util::hex_upper(&f);
                if self.spaces {
                    hexs = crate::util::hex_spaced(&f);
                }
                if self.headers {
                    let h = header.unwrap_or(if self.id_bits == 29 { HEADER } else { "7E8" });
                    hexs = format!("{h}{}{hexs}", if self.spaces { " " } else { "" });
                }
                hexs
            })
            .collect()
    }
}

impl Transport for MockTransport {
    fn write(&mut self, text: &str) -> Result<()> {
        let cmd = text.trim().to_uppercase().replace(' ', "");
        self.sent.lock().unwrap().push(cmd.clone());
        self.out = self.handle(&cmd) + "\r\r>";
        Ok(())
    }

    fn read_until_prompt(&mut self, _timeout: Duration) -> Result<String> {
        std::thread::sleep(Duration::from_millis(2));
        let out = std::mem::take(&mut self.out);
        Ok(out.split('>').next().unwrap_or("").to_string())
    }

    fn port(&self) -> String {
        "mock".into()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}
