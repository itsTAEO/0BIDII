//! The Claude Desktop connector speaks MCP and stays read-only.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;

use serde_json::{json, Value};
use zerobidii::config::Paths;
use zerobidii::mcp::handle_message;
use zerobidii::session::Session;

#[test]
fn tools_answer_over_json_rpc() {
    let dir = tempfile::tempdir().unwrap();
    let s = Arc::new(Session::new(Paths::new(dir.path())));
    let init = handle_message(&s, &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}})).unwrap();
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "0bidii");
    assert!(init["result"]["instructions"].as_str().unwrap().contains("READ-ONLY"));
    assert!(handle_message(&s, &json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).is_none());

    let tools = handle_message(&s, &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).unwrap();
    let names: Vec<&str> = tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"snapshot") && names.contains(&"read_trouble_codes"));
    assert!(!names.iter().any(|n| n.contains("clear") || n.contains("reset") || n.contains("write") || n.contains("send")));

    let call = |id: i64, name: &str, args: Value| -> Value {
        let r =
            handle_message(&s, &json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": args}}))
                .unwrap();
        r["result"]["structuredContent"].clone()
    };
    // not connected yet: a readable error, not a crash
    let e = call(3, "snapshot", json!({}));
    assert_eq!(e["error"], "NotConnected");
    let info = call(4, "connect", json!({"mock": true}));
    assert_eq!(info["vin"], "2HGFE1E54PH000001");
    let snap = call(5, "snapshot", json!({}));
    assert!(snap["readings"].as_array().unwrap().iter().any(|r| r["key"] == "rpm" && r["value"].is_number()));
    let vals = call(6, "read_values", json!({"keys": ["rpm", "nope"], "samples": 2, "interval_s": 0}));
    assert_eq!(vals["samples"].as_array().unwrap().len(), 2);
    assert_eq!(vals["unknown_keys"], json!(["nope"]));
    assert_eq!(call(7, "read_trouble_codes", json!({}))["stored"], json!([]));
    assert!(call(8, "list_readings", json!({}))["available_on_this_car"].is_array());
    let diag = call(20, "read_diagnostics", json!({}));
    assert_eq!(diag["calibration"]["calibration_ids"], json!(["37805-6CT-A110"]));
    assert_eq!(diag["misfires"]["supported"], true);
    assert_eq!(diag["readiness"]["since_clear"]["mil"], false);
    assert_eq!(call(21, "trip_summary", json!({}))["error"], "FileNotFoundError");
    call(22, "start_logging", json!({"label": "mcp"}));
    std::thread::sleep(std::time::Duration::from_millis(400));
    let stopped = call(23, "stop_logging", json!({}));
    assert!(stopped["summary_file"].is_string());
    let trip = call(24, "trip_summary", json!({}));
    assert_eq!(trip["kind"], "0bidii_trip_summary");
    assert_eq!(trip["label"], "mcp");
    assert_eq!(call(25, "trip_history", json!({"limit": 5}))["trips"].as_array().unwrap().len(), 1);
    let unknown =
        handle_message(&s, &json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": "clear_codes"}})).unwrap();
    assert!(unknown["error"].is_object());
    s.disconnect();
}

#[test]
fn the_binary_speaks_mcp_on_stdio() {
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_0bidii"))
        .args(["mcp", "--mock"])
        .env("OBIDI_HOME", dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut ask = |msg: Value| -> Value {
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };
    let init = ask(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05"}}));
    assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
    let r = ask(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "connect", "arguments": {}}}));
    assert_eq!(r["result"]["isError"], false); // OBIDI_MOCK from --mock
    let r = ask(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "vehicle_info", "arguments": {}}}));
    assert_eq!(r["result"]["structuredContent"]["mock"], true);
    drop(stdin);
    assert!(child.wait().unwrap().success());
}
