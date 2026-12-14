//! 0BIDII: OBD-II tools for a 2023 Honda Civic Si (Veepeak / ELM327 adapters).
//!
//! Read-only by default. Every request to the car goes through one of three choke
//! points in [`elm327`]: adapter commands (allow-listed), reads (read-only services)
//! and writes (single-use permits handed out by [`service`] after its safety checks).

pub mod appwindow;
pub mod bluetooth;
pub mod cli;
pub mod cluster;
pub mod config;
pub mod derive;
pub mod diag;
pub mod elm327;
pub mod error;
pub mod link;
pub mod mcp;
pub mod misfire;
pub mod mock;
pub mod pids;
pub mod poller;
pub mod qr;
pub mod serial;
pub mod service;
pub mod session;
pub mod term;
pub mod trip;
pub mod util;
pub mod vin;
pub mod webdash;

pub use error::{Error, Result};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const APP_NAME: &str = "0BIDII";
pub const COMMAND: &str = "0bidii";
/// App IDs can't start with a digit, so the 0 is spelled out.
pub const APP_ID: &str = "io.github.zerobidii.ZeroBIDII";

/// Setting from the `OBIDI_<name>` environment variable (empty counts as unset).
pub fn env(name: &str) -> Option<String> {
    std::env::var(format!("OBIDI_{name}")).ok().filter(|v| !v.is_empty())
}
