//! Claude Desktop connector (MCP server) for 0BIDII.
//!
//! Claude Desktop launches this over stdio. Nothing may be printed to stdout
//! except MCP traffic (newline-delimited JSON-RPC 2.0), so all logging goes to stderr.
//!
//! Every tool here is read-only. This module never imports the service module and has
//! no path to the adapter's write choke point; a test checks that.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::pids::{self, READINGS};
use crate::serial::list_serial_ports;
use crate::session::{summarize_log, Session};
use crate::VERSION;

pub const INSTRUCTIONS: &str = "\
Tools for reading live data from the user's 2023 Honda Civic Si through a Veepeak
OBDCheck BLE (ELM327) adapter. Every tool here is READ-ONLY by design: you cannot
clear codes, reset modules or write anything. The user can do those themselves in the
0BIDII window (Service) or with `0bidii clear-codes` / `reset-module` / `send` in a
terminal, behind safety checks (car stopped, engine off, ignition on, battery 12 V+)
and a typed confirmation. If clearing makes sense, say so and point them there, and
mention that clearing resets readiness monitors (an emissions inspection will fail
until they finish). Typical flow: connect -> snapshot / read_values -> start_logging for a
drive -> stop_logging -> trip_summary. Prefer trip_summary (compact: min/avg/max per
value, events like fuel cut / cold start / wide-open throttle, pulls, fuel-trim trend,
misfire rate, readiness, pending codes, ECU calibration) over the raw CSV, and
trip_history to compare drives over weeks (trim drift, misfire rate, calibration changes).
summarize_log still reads a raw CSV when you need it. Misfire counts are judged as a rate
per 1,000 engine revs: a few sporadic misfires on a healthy engine are normal and come back
as level 'neutral'; only 'amber'/'red' deserve attention, and 'units' means the car reported
an unexpected unit, so don't read the numbers as counts. Readings marked
confirmed_on_11th_gen=false came from forum posts about other Hondas; treat their values
with suspicion until a discovery run shows they track reality. The 1.5T has no oil
temperature sensor.
Never encourage the user to look at the screen while driving; logging runs
hands-free and can be reviewed after parking.
";

const PROTOCOLS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": properties, "required": required},
    })
}

pub fn tools() -> Vec<Value> {
    vec![
        tool("list_ports", "List serial ports on this computer and flag the one that looks like the OBD adapter.", json!({}), &[]),
        tool(
            "connect",
            "Connect to the car. Leave port empty to auto-detect (or use OBIDI_PORT).\nSet mock=true to use a simulated Civic Si for testing without the car.",
            json!({"port": {"type": ["string", "null"], "default": null}, "mock": {"type": "boolean", "default": false}}),
            &[],
        ),
        tool("disconnect", "Stop any logging and release the adapter.", json!({}), &[]),
        tool("vehicle_info", "VIN, adapter, protocol, battery voltage, and which readings this car answers.", json!({}), &[]),
        tool("list_readings", "Catalog of every reading the app knows, with formula source and whether it's\nconfirmed on an 11th-gen Civic.", json!({}), &[]),
        tool("snapshot", "Read the main engine values right now (rpm, boost, trims, temps, voltage...).", json!({}), &[]),
        tool(
            "read_values",
            "Read specific values by key (see list_readings). samples>1 takes several readings\nin a row (max 40) so short trends are visible.",
            json!({"keys": {"type": "array", "items": {"type": "string"}}, "samples": {"type": "integer", "default": 1}, "interval_s": {"type": "number", "default": 0.5}}),
            &["keys"],
        ),
        tool("read_trouble_codes", "Stored, pending and permanent trouble codes. Read-only: does not clear anything.", json!({}), &[]),
        tool(
            "read_diagnostics",
            "Stored/pending/permanent codes, readiness monitors (since clear and this drive cycle),\nMode 06 misfire counters with a rate-based assessment, and the ECU calibration ID/CVN.\nRead-only.",
            json!({}),
            &[],
        ),
        tool(
            "start_logging",
            "Start recording a drive to a CSV in the background (~/0BIDII/logs). Keeps going\nuntil stop_logging, which also writes a trip summary. Leave keys empty for the tiered\ndefault log (fast/medium/slow groups, pull mode at wide-open throttle, misfire counters);\ninterval_s only applies when keys are given.",
            json!({"interval_s": {"type": "number", "default": 0.5}, "keys": {"type": ["array", "null"], "items": {"type": "string"}, "default": null}, "label": {"type": "string", "default": "drive"}}),
            &[],
        ),
        tool("logging_status", "Is a log running, how many rows, which file.", json!({}), &[]),
        tool("stop_logging", "Stop the background log and return where it was saved.", json!({}), &[]),
        tool(
            "trip_summary",
            "Compact summary of a logged drive (latest when path is empty): min/avg/max per value,\nevents, pulls, fuel-trim trend, misfire assessment, readiness and pending codes at trip\nstart and end, ECU calibration. Use this instead of the raw log.",
            json!({"path": {"type": ["string", "null"], "default": null}}),
            &[],
        ),
        tool(
            "trip_history",
            "One line per logged drive (oldest first, up to limit) plus trends across them:\nlong/short-term trim drift, misfire rate change, whether the ECU calibration changed.",
            json!({"limit": {"type": "integer", "default": 20}}),
            &[],
        ),
        tool(
            "summarize_log",
            "Min/avg/max for every column of a drive log plus plain-English flags.\nLeave path empty for the most recent log.",
            json!({"path": {"type": ["string", "null"], "default": null}}),
            &[],
        ),
        tool(
            "discover",
            "Read-only discovery run: tests the forum Honda readings and scans a range of\nmanufacturer (mode 22) IDs on the engine computer, up to 512 IDs per run.\nBest with the engine idling and warm. Saves a JSON report in ~/0BIDII/discovery.",
            json!({"did_start": {"type": "string", "default": "2600"}, "did_end": {"type": "string", "default": "26FF"}}),
            &[],
        ),
    ]
}

fn arg_str(args: &Value, k: &str) -> Option<String> {
    args.get(k).and_then(Value::as_str).map(str::to_string).filter(|s| !s.is_empty())
}

fn parse_hex16(s: &str) -> Result<u16> {
    u16::from_str_radix(s.trim(), 16)
        .map_err(|_| Error::value(format!("invalid literal for int() with base 16: {}", crate::util::py_repr(s))))
}

/// Run one tool. Errors come back as a readable dict instead of a crashed tool.
pub fn call_tool(session: &Arc<Session>, name: &str, args: &Value) -> Value {
    let r: Result<Value> = (|| {
        Ok(match name {
            "list_ports" => json!({"ports": list_serial_ports(), "default_port": crate::env("PORT")}),
            "connect" => {
                let mock = args.get("mock").and_then(Value::as_bool).unwrap_or(false) || crate::env("MOCK").as_deref() == Some("1");
                session.connect(arg_str(args, "port").as_deref(), mock)?
            }
            "disconnect" => {
                session.disconnect();
                json!({"connected": false})
            }
            "vehicle_info" => session.info()?,
            "list_readings" => {
                let mut items: Vec<Value> = READINGS.iter().map(|r| r.describe()).collect();
                for d in pids::DERIVED {
                    items.push(json!({"key": d.key, "name": d.name, "unit": d.unit, "derived_from": d.needs}));
                }
                let available = if session.connected() { json!(session.available_keys()) } else { Value::Null };
                json!({"readings": items, "available_on_this_car": available})
            }
            "snapshot" => session.snapshot()?,
            "read_values" => {
                let keys: Vec<String> = args
                    .get("keys")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(|k| k.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                let unknown: Vec<&String> = keys.iter().filter(|k| !pids::is_known(k)).collect();
                let samples = args.get("samples").and_then(Value::as_i64).unwrap_or(1).clamp(1, 40);
                let interval = args.get("interval_s").and_then(Value::as_f64).unwrap_or(0.5).max(0.0);
                let mut rows = Vec::new();
                for i in 0..samples {
                    // an empty list means "the defaults" for read(); keep the Python behavior
                    rows.push(json!(session.read(Some(&keys))?));
                    if i < samples - 1 {
                        sleep(Duration::from_secs_f64(interval));
                    }
                }
                json!({"samples": rows, "unknown_keys": unknown})
            }
            "read_trouble_codes" => session.trouble_codes()?,
            "read_diagnostics" => {
                let mut d = session.diagnostics()?;
                d["misfires"] = session.misfires(None)?;
                d
            }
            "start_logging" => {
                let keys = args
                    .get("keys")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(|k| k.as_str().map(str::to_string)).collect::<Vec<_>>());
                let label = arg_str(args, "label").unwrap_or_else(|| "drive".into());
                session.start_logging(args.get("interval_s").and_then(Value::as_f64).unwrap_or(0.5), keys, &label)?
            }
            "logging_status" => session.logging_status().unwrap_or(json!({"logging": false})),
            "stop_logging" => session.stop_logging().unwrap_or(json!({"logging": false, "note": "No log was running."})),
            "trip_summary" => {
                crate::trip::load(&crate::trip::trips_dir(&session.paths.root), arg_str(args, "path").map(PathBuf::from).as_deref())?
            }
            "trip_history" => {
                let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20).clamp(1, 200) as usize;
                crate::trip::history(&crate::trip::trips_dir(&session.paths.root), limit)
            }
            "summarize_log" => summarize_log(arg_str(args, "path").map(PathBuf::from).as_deref(), &session.paths.logs())?,
            "discover" => {
                let start = parse_hex16(&arg_str(args, "did_start").unwrap_or_else(|| "2600".into()))?;
                let end = parse_hex16(&arg_str(args, "did_end").unwrap_or_else(|| "26FF".into()))?;
                session.discover(start, end)?
            }
            other => return Err(Error::value(format!("Unknown tool: {other}"))),
        })
    })();
    r.unwrap_or_else(|e| json!({"error": e.kind(), "message": e.to_string()}))
}

/// Answer one JSON-RPC message. None for notifications.
pub fn handle_message(session: &Arc<Session>, msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let id = id?; // notifications (initialized, cancelled, ...) get no reply
    let ok = |result: Value| json!({"jsonrpc": "2.0", "id": id, "result": result});
    let err = |code: i64, message: &str| json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}});
    Some(match method {
        "initialize" => {
            let asked = msg.pointer("/params/protocolVersion").and_then(Value::as_str).unwrap_or("");
            let version = if PROTOCOLS.contains(&asked) { asked } else { PROTOCOLS[1] };
            ok(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "0bidii", "version": VERSION},
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => ok(json!({})),
        "tools/list" => ok(json!({"tools": tools()})),
        "tools/call" => {
            let name = msg.pointer("/params/name").and_then(Value::as_str).unwrap_or("");
            if !tools().iter().any(|t| t["name"] == name) {
                return Some(err(-32602, &format!("Unknown tool: {name}")));
            }
            let args = msg.pointer("/params/arguments").cloned().unwrap_or(json!({}));
            let result = call_tool(session, name, &args);
            let is_error = result.get("error").is_some() && result.get("message").is_some();
            ok(json!({
                "content": [{"type": "text", "text": serde_json::to_string_pretty(&result).unwrap_or_default()}],
                "structuredContent": result,
                "isError": is_error,
            }))
        }
        "resources/list" => ok(json!({"resources": []})),
        "prompts/list" => ok(json!({"prompts": []})),
        _ => err(-32601, &format!("Method not found: {method}")),
    })
}

/// Serve MCP over stdin/stdout until stdin closes.
pub fn run(session: Arc<Session>) -> std::io::Result<()> {
    if crate::env("MOCK").as_deref() == Some("1") {
        eprintln!("0bidii: mock mode enabled via OBIDI_MOCK=1");
    }
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(Value::Array(batch)) => {
                let replies: Vec<Value> = batch.iter().filter_map(|m| handle_message(&session, m)).collect();
                if replies.is_empty() {
                    None
                } else {
                    Some(Value::Array(replies))
                }
            }
            Ok(msg) => handle_message(&session, &msg),
            Err(e) => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("Parse error: {e}")}})),
        };
        if let Some(r) = reply {
            stdout.write_all(format!("{r}\n").as_bytes())?;
            stdout.flush()?;
        }
    }
    session.disconnect();
    Ok(())
}
