use std::fmt;

use serde_json::{json, Value};

/// One of the service safety checks, read live from the car.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Check {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug)]
pub enum Error {
    /// The adapter or car did not respond the way we expected.
    Adapter(String),
    /// A command was refused by the safety rules.
    Safety(String),
    /// A clear/reset/write was refused; `checks` says which safety check failed.
    ServiceRefused {
        message: String,
        checks: Vec<Check>,
    },
    NotConnected(String),
    Bluetooth(String),
    /// Bad input (the Python version's ValueError).
    Value(String),
    NotFound(String),
    Io(std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn adapter(m: impl Into<String>) -> Self {
        Error::Adapter(m.into())
    }
    pub fn safety(m: impl Into<String>) -> Self {
        Error::Safety(m.into())
    }
    pub fn value(m: impl Into<String>) -> Self {
        Error::Value(m.into())
    }
    pub fn refused(m: impl Into<String>) -> Self {
        Error::ServiceRefused { message: m.into(), checks: vec![] }
    }

    /// Short type name, used in the Claude connector's error replies.
    pub fn kind(&self) -> &'static str {
        match self {
            Error::Adapter(_) => "AdapterError",
            Error::Safety(_) => "SafetyBlock",
            Error::ServiceRefused { .. } => "ServiceRefused",
            Error::NotConnected(_) => "NotConnected",
            Error::Bluetooth(_) => "BluetoothError",
            Error::Value(_) => "ValueError",
            Error::NotFound(_) => "FileNotFoundError",
            Error::Io(_) => "OSError",
        }
    }

    /// True for anything the safety rules refused (SafetyBlock and its subclass ServiceRefused).
    pub fn is_safety(&self) -> bool {
        matches!(self, Error::Safety(_) | Error::ServiceRefused { .. })
    }

    /// HTTP status + JSON body for the local dashboard's API.
    pub fn to_http(&self) -> (u16, Value) {
        match self {
            Error::ServiceRefused { message, checks } => (409, json!({"error": message, "checks": checks})),
            Error::Safety(m) => (409, json!({"error": m})),
            other => (400, json!({"error": other.to_string()})),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Adapter(m) | Error::Safety(m) | Error::NotConnected(m) | Error::Bluetooth(m) | Error::Value(m) | Error::NotFound(m) => {
                f.write_str(m)
            }
            Error::ServiceRefused { message, .. } => f.write_str(message),
            Error::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Value(e.to_string())
    }
}
