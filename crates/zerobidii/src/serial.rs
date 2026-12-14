//! Real adapters: serial ports (Bluetooth SPP, USB) and, on Linux, RFCOMM sockets
//! straight to a paired adapter (no `rfcomm bind`, no root).

use std::any::Any;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::elm327::Transport;
use crate::error::{Error, Result};

// ---------------------------------------------------------------------------
// Serial
// ---------------------------------------------------------------------------

/// Bluetooth (SPP), USB or any serial ELM327 adapter.
pub struct SerialTransport {
    port: String,
    ser: Box<dyn serialport::SerialPort>,
}

impl SerialTransport {
    pub fn open(port: &str, baudrate: u32) -> Result<Self> {
        match serialport::new(port, baudrate).timeout(Duration::from_millis(50)).open() {
            Ok(ser) => Ok(SerialTransport { port: port.to_string(), ser }),
            Err(e) => {
                let text = e.to_string();
                let hint = if text.contains("Permission denied") || text.contains("os error 13") {
                    " Your user can't open serial ports. On Linux run 'sudo usermod -aG dialout $USER' (Arch: 'uucp' group), then log out and back in."
                } else if text.contains("No such file") || text.contains("os error 2") || matches!(e.kind, serialport::ErrorKind::NoDevice)
                {
                    " That port doesn't exist. Run '0bidii ports' to see what's there."
                } else {
                    ""
                };
                Err(Error::adapter(format!("Couldn't open {port}: {text}.{hint}")))
            }
        }
    }
}

impl Transport for SerialTransport {
    fn write(&mut self, text: &str) -> Result<()> {
        let _ = self.ser.clear(serialport::ClearBuffer::Input);
        self.ser.write_all(text.as_bytes()).map_err(|e| Error::adapter(format!("Writing to {} failed: {e}", self.port)))?;
        let _ = self.ser.flush();
        Ok(())
    }

    fn read_until_prompt(&mut self, timeout: Duration) -> Result<String> {
        let deadline = Instant::now() + timeout;
        let mut buf = Vec::new();
        let mut chunk = [0u8; 512];
        while Instant::now() < deadline {
            match self.ser.read(&mut chunk) {
                Ok(0) => {}
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(i) = buf.iter().position(|&b| b == b'>') {
                        return Ok(String::from_utf8_lossy(&buf[..i]).into_owned());
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut || e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(Error::adapter(format!("Reading from {} failed: {e}", self.port))),
            }
        }
        Err(Error::adapter(format!(
            "Adapter didn't answer within {:.1}s on {}. Is the car's ignition on and the adapter paired?",
            timeout.as_secs_f64(),
            self.port
        )))
    }

    fn port(&self) -> String {
        self.port.clone()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

// ---------------------------------------------------------------------------
// RFCOMM (Linux)
// ---------------------------------------------------------------------------

/// Can this build open RFCOMM sockets directly (no rfcomm bind / root)?
pub fn rfcomm_supported() -> bool {
    cfg!(target_os = "linux")
}

#[cfg(target_os = "linux")]
mod rfcomm {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    const AF_BLUETOOTH: libc::c_int = 31;
    const BTPROTO_RFCOMM: libc::c_int = 3;

    #[repr(C)]
    struct SockaddrRc {
        family: libc::sa_family_t,
        bdaddr: [u8; 6],
        channel: u8,
    }

    /// Classic Bluetooth (SPP) straight to the adapter by its address.
    pub struct RfcommTransport {
        port: String,
        sock: std::fs::File,
    }

    fn os_err(what: &str, mac: &str, err: std::io::Error) -> Error {
        let code = err.raw_os_error();
        let hint = if matches!(code, Some(111) | Some(112) | Some(113)) || err.to_string().to_lowercase().contains("refused") {
            " Is the ignition on, and is your phone disconnected from the adapter?"
        } else if code == Some(13) {
            " Pair it first (Pairing mode), then try again."
        } else {
            ""
        };
        Error::adapter(format!("Couldn't {what} {mac} over Bluetooth: {err}.{hint}"))
    }

    impl RfcommTransport {
        pub fn connect(mac: &str, channel: u8, connect_timeout: Duration) -> Result<Self> {
            let mut bdaddr = [0u8; 6];
            for (i, part) in mac.split(':').enumerate().take(6) {
                bdaddr[5 - i] = u8::from_str_radix(part, 16).map_err(|_| Error::Bluetooth(format!("{mac} isn't a Bluetooth address.")))?;
            }
            // SAFETY: plain socket syscalls on a descriptor we own.
            let fd = unsafe { libc::socket(AF_BLUETOOTH, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, BTPROTO_RFCOMM) };
            if fd < 0 {
                let e = std::io::Error::last_os_error();
                return Err(Error::adapter(format!(
                    "This computer can't open Bluetooth sockets ({e}). Create a serial port for the adapter instead: run 'sudo rfcomm bind 0 {mac} {channel}' in a terminal, then connect to /dev/rfcomm0."
                )));
            }
            let owned = unsafe { OwnedFd::from_raw_fd(fd) };
            let addr = SockaddrRc { family: AF_BLUETOOTH as libc::sa_family_t, bdaddr, channel };
            unsafe {
                let flags = libc::fcntl(fd, libc::F_GETFL);
                libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
            }
            let rc = unsafe {
                libc::connect(fd, &addr as *const SockaddrRc as *const libc::sockaddr, std::mem::size_of::<SockaddrRc>() as libc::socklen_t)
            };
            if rc < 0 {
                let e = std::io::Error::last_os_error();
                if e.raw_os_error() != Some(libc::EINPROGRESS) {
                    return Err(os_err("connect to", mac, e));
                }
                let mut pfd = libc::pollfd { fd, events: libc::POLLOUT, revents: 0 };
                let ms = connect_timeout.as_millis().min(i32::MAX as u128) as i32;
                let n = unsafe { libc::poll(&mut pfd, 1, ms) };
                if n == 0 {
                    return Err(Error::adapter(format!(
                        "Couldn't connect to {mac} over Bluetooth: timed out. Is the ignition on, and is your phone disconnected from the adapter?"
                    )));
                }
                let mut err: libc::c_int = 0;
                let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
                unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_ERROR, &mut err as *mut _ as *mut libc::c_void, &mut len) };
                if n < 0 || err != 0 {
                    let e = if n < 0 { std::io::Error::last_os_error() } else { std::io::Error::from_raw_os_error(err) };
                    return Err(os_err("connect to", mac, e));
                }
            }
            unsafe {
                let flags = libc::fcntl(fd, libc::F_GETFL);
                libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK);
                let tv = libc::timeval { tv_sec: 0, tv_usec: 50_000 };
                libc::setsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_RCVTIMEO,
                    &tv as *const _ as *const libc::c_void,
                    std::mem::size_of::<libc::timeval>() as libc::socklen_t,
                );
            }
            Ok(RfcommTransport { port: format!("bt:{mac}"), sock: std::fs::File::from(owned) })
        }

        fn drain(&mut self) {
            let fd = self.sock.as_raw_fd();
            let mut buf = [0u8; 4096];
            loop {
                let n = unsafe { libc::recv(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len(), libc::MSG_DONTWAIT) };
                if n <= 0 {
                    break;
                }
            }
        }
    }

    impl Transport for RfcommTransport {
        fn write(&mut self, text: &str) -> Result<()> {
            self.drain(); // drop anything left over from a previous reply
            self.sock.write_all(text.as_bytes()).map_err(|e| Error::adapter(format!("Bluetooth write failed: {e}")))
        }

        fn read_until_prompt(&mut self, timeout: Duration) -> Result<String> {
            let deadline = Instant::now() + timeout;
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            while Instant::now() < deadline {
                match self.sock.read(&mut chunk) {
                    Ok(0) => return Err(Error::adapter("The Bluetooth connection to the adapter closed.")),
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(i) = buf.iter().position(|&b| b == b'>') {
                            return Ok(String::from_utf8_lossy(&buf[..i]).into_owned());
                        }
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted
                        ) => {}
                    Err(e) => return Err(Error::adapter(format!("Bluetooth read failed: {e}"))),
                }
            }
            Err(Error::adapter(format!("Adapter didn't answer within {:.1}s over Bluetooth.", timeout.as_secs_f64())))
        }

        fn port(&self) -> String {
            self.port.clone()
        }

        fn as_any(&self) -> &dyn Any {
            self
        }
    }
}

/// Open an RFCOMM connection to a paired adapter (Linux only).
pub fn open_rfcomm(mac: &str) -> Result<Box<dyn Transport>> {
    #[cfg(target_os = "linux")]
    {
        Ok(Box::new(rfcomm::RfcommTransport::connect(mac, 1, Duration::from_secs(12))?))
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(Error::adapter(format!(
            "Connecting straight to {mac} over Bluetooth only works on Linux. Pair it in your system settings and connect to its serial port instead."
        )))
    }
}

// ---------------------------------------------------------------------------
// Listing ports
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PortInfo {
    pub device: String,
    pub description: String,
    pub likely_obd_adapter: bool,
}

const HINTS: &[&str] = &["veepeak", "obd", "elm", "vlink", "obdlink", "bluetooth", "rfcomm"];

/// Serial ports on this computer, with a guess at which one is the adapter.
pub fn list_serial_ports() -> Vec<PortInfo> {
    let mut ports: Vec<PortInfo> = raw_ports()
        .into_iter()
        .map(|(device, description, hwid)| {
            let text = format!("{device} {description} {hwid}").to_lowercase();
            PortInfo { likely_obd_adapter: HINTS.iter().any(|h| text.contains(h)), device, description }
        })
        .collect();
    ports.sort_by_key(|p| !p.likely_obd_adapter);
    ports
}

/// (device, description, hardware id)
#[cfg(target_os = "linux")]
fn raw_ports() -> Vec<(String, String, String)> {
    use std::fs;
    use std::path::Path;

    let read = |p: &Path| fs::read_to_string(p).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let mut out = Vec::new();
    let prefixes = ["ttyS", "ttyUSB", "ttyXRUSB", "ttyACM", "ttyAMA", "rfcomm", "ttyAP", "ttyGS"];
    let Ok(dir) = fs::read_dir("/dev") else { return out };
    let mut names: Vec<String> = dir.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    for name in names {
        if !prefixes.iter().any(|p| name.starts_with(p)) {
            continue;
        }
        let device = format!("/dev/{name}");
        let sys = Path::new("/sys/class/tty").join(&name).join("device");
        let (mut description, mut hwid) = ("n/a".to_string(), "n/a".to_string());
        if let Ok(dev_path) = fs::canonicalize(&sys) {
            let subsystem = fs::canonicalize(dev_path.join("subsystem"))
                .ok()
                .and_then(|p| p.file_name().map(|f| f.to_string_lossy().into_owned()))
                .unwrap_or_default();
            if subsystem == "platform" {
                continue; // built-in UART placeholders
            }
            let iface = if subsystem == "usb-serial" {
                dev_path.parent().map(Path::to_path_buf)
            } else if subsystem == "usb" {
                Some(dev_path.clone())
            } else {
                None
            };
            if let Some(iface) = iface {
                if let Some(usb) = iface.parent() {
                    let product = read(&usb.join("product"));
                    let interface = read(&iface.join("interface"));
                    description = match (product, interface) {
                        (Some(p), Some(i)) => format!("{p} - {i}"),
                        (Some(p), None) => p,
                        (None, Some(i)) => i,
                        (None, None) => name.clone(),
                    };
                    if let (Some(v), Some(p)) = (read(&usb.join("idVendor")), read(&usb.join("idProduct"))) {
                        hwid = format!("USB VID:PID={v}:{p}");
                        if let Some(s) = read(&usb.join("serial")) {
                            hwid.push_str(&format!(" SER={s}"));
                        }
                    }
                }
            } else if subsystem == "pnp" || subsystem == "amba" {
                description = name.clone();
            }
        } else if name.starts_with("ttyS") {
            continue; // no device behind it
        }
        out.push((device, description, hwid));
    }
    out
}

#[cfg(not(target_os = "linux"))]
fn raw_ports() -> Vec<(String, String, String)> {
    let Ok(ports) = serialport::available_ports() else { return vec![] };
    ports
        .into_iter()
        .map(|p| {
            let (desc, hwid) = match &p.port_type {
                serialport::SerialPortType::UsbPort(u) => {
                    (u.product.clone().unwrap_or_else(|| "USB serial".into()), format!("USB VID:PID={:04X}:{:04X}", u.vid, u.pid))
                }
                serialport::SerialPortType::BluetoothPort => ("Standard Serial over Bluetooth link".into(), "BTHENUM".into()),
                serialport::SerialPortType::PciPort => ("PCI serial port".into(), "PCI".into()),
                serialport::SerialPortType::Unknown => (p.port_name.clone(), "n/a".into()),
            };
            (p.port_name, desc, hwid)
        })
        .collect()
}
