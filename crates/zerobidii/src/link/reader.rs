//! The small, read-only interface the Link features need from the adapter.
//!
//! 0BIDII's Session gets a thin wrapper ([`SessionReader`]). Tests use a fake. Nothing above
//! this layer cares whether the adapter is on a laptop or a Pi living in the car.

use std::time::Duration;

use crate::error::{Error, Result};
use crate::session::Session;

/// Answer to a UDS ReadDataByIdentifier (0x22) request.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DidReply {
    pub ok: bool,
    /// payload after "62 <DID hi> <DID lo>"
    pub data: Vec<u8>,
    /// negative response code when a module said no
    pub nrc: Option<u8>,
    /// nobody answered
    pub timeout: bool,
}

impl DidReply {
    pub fn data(d: Vec<u8>) -> Self {
        DidReply { ok: true, data: d, ..Default::default() }
    }
    pub fn nrc(code: u8) -> Self {
        DidReply { nrc: Some(code), ..Default::default() }
    }
    pub fn timed_out() -> Self {
        DidReply { timeout: true, ..Default::default() }
    }
}

pub trait Reader {
    /// Standard OBD request. Data bytes after the "4x <pid>" echo, or None.
    fn obd(&self, mode: u8, pid: u8) -> Result<Option<Vec<u8>>>;
    /// 12 V system voltage as the adapter measures it (ELM327 ATRV).
    fn battery_volts(&self) -> Result<Option<f64>>;
    /// UDS 0x22 read of one data identifier from the module at `header`.
    fn read_did(&self, header: &str, did: u16) -> Result<DidReply>;
}

/// The only request did_hunt ever builds: 22 <hi> <lo>.
pub fn read_request_bytes(did: u16) -> [u8; 3] {
    [0x22, (did >> 8) as u8, (did & 0xFF) as u8]
}

/// Reader on top of a connected 0BIDII Session. Reads only, via `Elm327::query()`.
pub struct SessionReader<'a> {
    pub session: &'a Session,
}

impl<'a> SessionReader<'a> {
    pub fn new(session: &'a Session) -> Self {
        SessionReader { session }
    }

    fn need(&self) -> Result<()> {
        if self.session.connected() {
            Ok(())
        } else {
            Err(Error::adapter("Not connected to the car."))
        }
    }
}

impl Reader for SessionReader<'_> {
    fn obd(&self, mode: u8, pid: u8) -> Result<Option<Vec<u8>>> {
        self.need()?;
        for rep in self.session.query(mode, &[pid], "ecm", None)? {
            let p = &rep.payload;
            if rep.positive() && p.len() >= 2 && p[0] == 0x40 + mode && p[1] == pid {
                return Ok(Some(p[2..].to_vec()));
            }
        }
        Ok(None)
    }

    fn battery_volts(&self) -> Result<Option<f64>> {
        self.need()?;
        Ok(self.session.voltage())
    }

    fn read_did(&self, header: &str, did: u16) -> Result<DidReply> {
        self.need()?;
        let req = read_request_bytes(did);
        let replies = self.session.query(req[0], &req[1..], header, Some(Duration::from_secs(1)))?;
        if replies.is_empty() {
            return Ok(DidReply::timed_out());
        }
        for rep in &replies {
            let p = &rep.payload;
            if rep.positive() && p.len() >= 3 && p[..3] == [0x62, req[1], req[2]] {
                return Ok(DidReply::data(p[3..].to_vec()));
            }
        }
        Ok(DidReply { nrc: replies[0].negative_code(), ..Default::default() })
    }
}
