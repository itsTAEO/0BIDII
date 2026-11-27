//! `0bidii` command line: live gauges, logging, codes, discovery, service tools,
//! Claude setup and 0BIDII Link.

use std::fs;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use clap::{Args, Parser, Subcommand};
use serde_json::{json, Map, Value};

use crate::appwindow::{self, WindowAttempt};
use crate::config::{obj, Paths};
use crate::error::{Error, Result};
use crate::link::did_hunt::{self, Snapshot};
use crate::link::monitor::{apply_calibration, compose, LinkMonitor};
use crate::link::reader::SessionReader;
use crate::link::server as link_server;
use crate::link::store::LinkStore;
use crate::serial::list_serial_ports;
use crate::session::{summarize_log, Session};
use crate::term::say;
use crate::util::{self, py_float, Event};
use crate::vin::MAKES;
use crate::webdash::{self, ServeOptions, LOGO_TYPES};
use crate::{cluster, mcp, qr, service, VERSION};

/// Set by Ctrl+C. Long-running commands check it and wind down cleanly.
pub static INTERRUPTED: LazyLock<Event> = LazyLock::new(Event::new);

pub fn interrupted() -> bool {
    INTERRUPTED.is_set()
}

// ------------------------------------------------------------------ arguments

#[derive(Parser, Debug)]
#[command(name = "0bidii", version = VERSION, about = "0BIDII: OBD-II tools for the Civic Si. Read-only unless you ask for a service action.")]
pub struct Cli {
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(Args, Debug, Clone, Default)]
pub struct Common {
    /// Adapter port, e.g. COM5, /dev/cu.VEEPEAK or bt:00:1D:A5:68:98:8B (auto-detect if omitted)
    #[arg(long)]
    pub port: Option<String>,
    /// Use the simulated Civic instead of the car
    #[arg(long)]
    pub mock: bool,
}

#[derive(Args, Debug, Clone, Default)]
pub struct SvcArgs {
    /// The confirmation word, for scripts (CLEAR, RESET or WRITE)
    #[arg(long)]
    pub confirm: Option<String>,
    /// With --mock: switch the demo engine off first
    #[arg(long)]
    pub demo_engine_off: bool,
}

#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// List serial ports / find the adapter
    Ports,
    /// VIN, protocol, supported readings
    Info(#[command(flatten)] Common),
    /// Live cluster in the terminal
    Dash {
        #[command(flatten)]
        common: Common,
        #[arg(long, default_value_t = 0.3)]
        interval: f64,
        /// Comma list of reading keys (default: the dashboard set)
        #[arg(long)]
        keys: Option<String>,
        /// Also record to CSV
        #[arg(long)]
        log: bool,
        #[arg(long, default_value = "dash")]
        label: String,
        /// Plain table instead of the Civic cluster look
        #[arg(long)]
        classic: bool,
    },
    /// Open the 0BIDII app window (default)
    App {
        #[command(flatten)]
        common: Common,
        /// Local port the window talks to
        #[arg(long, default_value_t = 8088)]
        http_port: u16,
        /// Don't reconnect to the remembered adapter
        #[arg(long)]
        no_auto_connect: bool,
    },
    /// Open 0BIDII in a browser tab instead of its own window
    Gauge {
        #[command(flatten)]
        common: Common,
        #[arg(long, default_value_t = 8088)]
        http_port: u16,
        /// Don't open the browser automatically
        #[arg(long)]
        no_browser: bool,
        /// Don't reconnect to the remembered adapter
        #[arg(long)]
        no_auto_connect: bool,
        /// Quit about a minute after the last tab closes
        #[arg(long)]
        exit_when_idle: bool,
    },
    /// Record a drive to CSV (hands-free)
    Log {
        #[command(flatten)]
        common: Common,
        /// Stop after N seconds (default: until Ctrl+C)
        #[arg(long, default_value_t = 0.0)]
        seconds: f64,
        /// Seconds between rows, only with --keys. The default log is tiered and reads as fast as
        /// the car answers (rates: "polling" in ~/0BIDII/config.json)
        #[arg(long, default_value_t = 0.5)]
        interval: f64,
        /// Log only these readings (comma-separated) instead of the tiered default set
        #[arg(long)]
        keys: Option<String>,
        #[arg(long, default_value = "drive")]
        label: String,
    },
    /// Clear trouble codes and the check-engine light (engine off, ignition on)
    ClearCodes {
        #[command(flatten)]
        common: Common,
        #[command(flatten)]
        svc: SvcArgs,
    },
    /// Restart a module (engine off, ignition on)
    ResetModule {
        #[command(flatten)]
        common: Common,
        #[command(flatten)]
        svc: SvcArgs,
        /// ecm, all, or a request header like 18DA10F1
        #[arg(long, default_value = "ecm")]
        module: String,
        #[arg(long, default_value = "soft", value_parser = ["soft", "hard", "key"])]
        kind: String,
    },
    /// Expert: send one raw request, e.g. 0bidii send 18DA10F1 '22 F1 90'
    Send {
        #[command(flatten)]
        common: Common,
        #[command(flatten)]
        svc: SvcArgs,
        /// Module request header, or ecm / functional
        header: String,
        /// Hex bytes, service first
        data: String,
    },
    /// Every clear, reset and write, including refused ones
    ServiceLog {
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// Check whether the app window can open here
    Doctor,
    /// Decode a VIN: make, model year, country, check digit
    Vin { vin: String },
    /// Where to put make logos, and which makes 0BIDII recognizes
    Logos {
        /// Create the logo folder
        #[arg(long)]
        create: bool,
    },
    /// Summarize a log (default: latest)
    Summary { file: Option<PathBuf> },
    /// Read trouble codes (never clears)
    Codes(#[command(flatten)] Common),
    /// Test forum PIDs + scan mode 22 IDs (read-only)
    Discover {
        #[command(flatten)]
        common: Common,
        /// First mode 22 ID (hex)
        #[arg(long, default_value = "2600")]
        start: String,
        /// Last mode 22 ID (hex, max 512 per run)
        #[arg(long, default_value = "26FF")]
        end: String,
    },
    /// Run the Claude Desktop connector (stdio)
    Mcp {
        #[arg(long)]
        mock: bool,
        /// Adapter port the connector should use by default
        #[arg(long)]
        port: Option<String>,
    },
    /// Hook this app into Claude Desktop
    ClaudeSetup {
        /// Pin the adapter port in the config
        #[arg(long)]
        port: Option<String>,
        /// Configure Claude to use the simulated car
        #[arg(long)]
        mock: bool,
        /// Edit the config file for you (makes a backup)
        #[arg(long)]
        write: bool,
    },
    /// 0BIDII Link: fuel, range, mileage, oil life and lights, on your phone
    #[command(subcommand)]
    Link(LinkCmd),
}

#[derive(Args, Debug, Clone)]
pub struct ServerArgs {
    /// Port phones connect to
    #[arg(long, default_value_t = 8099)]
    pub http_port: u16,
    /// Address to listen on (default: every network)
    #[arg(long, default_value = "0.0.0.0")]
    pub bind: String,
    /// Address phones use, e.g. https://xnas2.your-tailnet.ts.net
    #[arg(long)]
    pub public_url: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum LinkCmd {
    /// Read fuel, mileage, oil life, lights and battery once
    Status {
        #[command(flatten)]
        common: Common,
        #[arg(long)]
        json: bool,
    },
    /// Log an oil change (oil life back to 100 %)
    OilChange {
        /// Miles at the change (default: current)
        #[arg(long)]
        odometer: Option<f64>,
    },
    /// Tell Link what oil life % the dash shows (it learns from this)
    DashOil { pct: f64 },
    /// Set the mileage once from the dash, if the car doesn't report it
    SetOdometer { miles: f64 },
    /// Show the Link key phones use (--new makes a fresh one)
    Key {
        #[arg(long)]
        new: bool,
    },
    /// No window: read the car and serve Link to phones (car box)
    Serve {
        #[command(flatten)]
        common: Common,
        #[command(flatten)]
        server: ServerArgs,
        /// Also send status to a relay, e.g. https://xnas2.your-tailnet.ts.net
        #[arg(long, value_name = "URL")]
        push: Option<String>,
        /// The relay's Link key (default: this machine's)
        #[arg(long)]
        push_key: Option<String>,
        /// Seconds between full reads and pushes
        #[arg(long, default_value_t = 60.0)]
        interval: f64,
    },
    /// Run the always-on relay (XNAS2) the car box reports to
    Relay {
        #[command(flatten)]
        server: ServerArgs,
    },
    /// Find Honda's real oil-life number in the car's modules (read-only)
    #[command(subcommand)]
    Hunt(HuntCmd),
}

#[derive(Subcommand, Debug)]
pub enum HuntCmd {
    /// Read every data ID from a module (about an hour)
    Sweep {
        #[command(flatten)]
        common: Common,
        /// meter (gauge cluster), engine, engine-11bit, or a header like 18DA60F1
        #[arg(long, default_value = "meter")]
        module: String,
        #[arg(long, default_value = "0000")]
        start: String,
        #[arg(long, default_value = "FFFF")]
        end: String,
    },
    /// Re-read the IDs that answered, with the dash % noted
    Snapshot {
        #[command(flatten)]
        common: Common,
        #[arg(long, default_value = "meter")]
        module: String,
        /// Oil life % the dash shows right now
        #[arg(long)]
        dash: f64,
    },
    /// Find the byte that tracks the dash % (needs 2+ snapshots)
    Rank {
        #[arg(long, default_value = "meter")]
        module: String,
    },
    /// Have Link show Honda's number from a ranked candidate
    Use {
        rank: usize,
        #[arg(long, default_value = "meter")]
        module: String,
    },
}

// ------------------------------------------------------------------ entry

/// Plain `0bidii` (or `0bidii --mock`, `0bidii --port X`) opens the app window.
pub fn default_to_app(raw: &[String]) -> Vec<String> {
    match raw.first() {
        None => vec!["app".into()],
        Some(f) if f.starts_with('-') && !["-h", "--help", "-V", "--version"].contains(&f.as_str()) => {
            let mut v = vec!["app".to_string()];
            v.extend(raw.iter().cloned());
            v
        }
        _ => raw.to_vec(),
    }
}

pub fn main_with(args: Vec<String>) -> i32 {
    let _ = ctrlc::set_handler(|| {
        if INTERRUPTED.is_set() {
            std::process::exit(130); // second Ctrl+C: give up right away
        }
        INTERRUPTED.set();
    });
    let mut argv = vec!["0bidii".to_string()];
    argv.extend(default_to_app(&args));
    let cli = match Cli::try_parse_from(argv) {
        Ok(c) => c,
        Err(e) => {
            let _ = e.print();
            return if e.use_stderr() { 2 } else { 0 };
        }
    };
    let paths = Paths::from_env();
    match run(cli.cmd, &paths) {
        Ok(()) => 0,
        Err(Error::ServiceRefused { message, .. }) => {
            say(&format!("[red]Not done:[/] {message}"));
            2
        }
        Err(e) => {
            say(&format!("[red]{e}[/red]"));
            1
        }
    }
}

pub fn run(cmd: Cmd, paths: &Paths) -> Result<()> {
    match cmd {
        Cmd::Ports => cmd_ports(),
        Cmd::Info(c) => cmd_info(&c, paths),
        Cmd::Dash { common, interval, keys, log, label, classic } => cmd_dash(&common, paths, interval, keys, log, &label, classic),
        Cmd::App { common, http_port, no_auto_connect } => cmd_app(&common, paths, http_port, no_auto_connect),
        Cmd::Gauge { common, http_port, no_browser, no_auto_connect, exit_when_idle } => {
            cmd_gauge(&common, paths, http_port, no_browser, no_auto_connect, exit_when_idle)
        }
        Cmd::Log { common, seconds, interval, keys, label } => cmd_log(&common, paths, seconds, interval, keys, &label),
        Cmd::ClearCodes { common, svc } => cmd_clear_codes(&common, &svc, paths),
        Cmd::ResetModule { common, svc, module, kind } => cmd_reset_module(&common, &svc, paths, &module, &kind),
        Cmd::Send { common, svc, header, data } => cmd_send(&common, &svc, paths, &header, &data),
        Cmd::ServiceLog { limit } => cmd_service_log(paths, limit),
        Cmd::Doctor => cmd_doctor(paths),
        Cmd::Vin { vin } => cmd_vin(&vin),
        Cmd::Logos { create } => cmd_logos(paths, create),
        Cmd::Summary { file } => {
            print_summary(file.as_deref(), paths);
            Ok(())
        }
        Cmd::Codes(c) => cmd_codes(&c, paths),
        Cmd::Discover { common, start, end } => cmd_discover(&common, paths, &start, &end),
        Cmd::Mcp { mock, port } => {
            if mock {
                std::env::set_var("OBIDI_MOCK", "1");
            }
            if let Some(p) = port {
                std::env::set_var("OBIDI_PORT", p);
            }
            mcp::run(Arc::new(Session::new(paths.clone())))?;
            Ok(())
        }
        Cmd::ClaudeSetup { port, mock, write } => cmd_claude_setup(port.as_deref(), mock, write),
        Cmd::Link(l) => run_link(l, paths),
    }
}

fn connect(c: &Common, paths: &Paths) -> Result<Arc<Session>> {
    let s = Arc::new(Session::new(paths.clone()));
    say("[dim]Connecting...[/dim]");
    let info = s.connect(c.port.as_deref(), c.mock)?;
    say(&format!(
        "Connected: {} on {}  ·  protocol {}  ·  VIN {}",
        info["adapter"].as_str().unwrap_or(""),
        info["port"].as_str().unwrap_or(""),
        info["protocol"],
        info["vin"].as_str().unwrap_or("None")
    ));
    Ok(s)
}

fn parse_keys(keys: Option<String>) -> Option<Vec<String>> {
    keys.map(|k| k.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
}

// ------------------------------------------------------------------ commands

fn cmd_ports() -> Result<()> {
    let ports = list_serial_ports();
    if ports.is_empty() {
        say("No serial ports found. Pair the Veepeak in your Bluetooth settings first.");
    }
    for p in ports {
        let flag = if p.likely_obd_adapter { "  <- probably the adapter" } else { "" };
        say(&format!("{:<32} {}{flag}", p.device, p.description));
    }
    Ok(())
}

fn cmd_info(c: &Common, paths: &Paths) -> Result<()> {
    let s = connect(c, paths)?;
    let info = s.info()?;
    println!("{}", serde_json::to_string_pretty(&info)?);
    s.disconnect();
    Ok(())
}

fn cmd_dash(c: &Common, paths: &Paths, interval: f64, keys: Option<String>, log: bool, label: &str, classic: bool) -> Result<()> {
    use crossterm::{cursor, execute, terminal};

    let s = connect(c, paths)?;
    let picked = parse_keys(keys);
    let keys = picked.clone().unwrap_or_else(webdash::stream_keys);
    let mut meta = cluster::Meta { mock: s.is_mock(), started: util::unix_now(), logging: false };
    if log {
        // Keys picked by hand log just those; otherwise the tiered default log.
        let st = s.start_logging(interval, picked, label)?;
        meta.logging = true;
        say(&format!("Also logging to {}", st["file"].as_str().unwrap_or("")));
    }
    let tty = std::io::stdout().is_terminal();
    let color = crate::term::color_enabled();
    let mut out = std::io::stdout();
    if tty && !classic {
        let _ = execute!(out, terminal::EnterAlternateScreen, cursor::Hide);
    }
    let mut last = Instant::now();
    let result = (|| -> Result<()> {
        while !interrupted() {
            // While logging, show what the logger reads instead of asking the car twice.
            let values = if s.logging_active() { s.live_values(&keys, 3.0) } else { s.read(Some(&keys))? };
            let now = Instant::now();
            let rate = 1.0 / (now - last).as_secs_f64().max(1e-3);
            last = now;
            if !tty {
                println!("{}", serde_json::to_string(&values)?);
            } else {
                let width = terminal::size().map(|(w, _)| w as usize).unwrap_or(80);
                let lines = if classic || width < cluster::MIN_WIDTH {
                    cluster::gauge_table(&values, rate, color)
                } else {
                    cluster::render_dashboard(&values, &meta, rate, color)
                };
                let mut frame = String::from("\x1b[H");
                for l in lines {
                    frame.push_str(&l);
                    frame.push_str("\x1b[K\r\n");
                }
                frame.push_str("\x1b[J");
                let _ = out.write_all(frame.as_bytes());
                let _ = out.flush();
            }
            INTERRUPTED.wait(Duration::from_secs_f64((interval - 0.05).max(0.0)));
        }
        Ok(())
    })();
    if tty && !classic {
        let _ = execute!(out, cursor::Show, terminal::LeaveAlternateScreen);
    }
    if let Some(st) = s.stop_logging() {
        say(&format!("Saved {} rows to {}", st["rows"], st["file"].as_str().unwrap_or("")));
    }
    s.disconnect();
    result
}

fn serve_opts(c: &Common, http_port: u16, open_browser: bool, no_auto_connect: bool, exit_when_idle: bool) -> ServeOptions {
    ServeOptions {
        http_port,
        open_browser,
        connect_port: c.port.clone(),
        connect_mock: c.mock,
        auto_connect: !no_auto_connect,
        exit_when_idle,
        ..Default::default()
    }
}

/// Stop the dashboard on Ctrl+C.
fn stop_on_ctrl_c(dash: &Arc<webdash::Dash>) {
    let d = dash.clone();
    std::thread::spawn(move || {
        while !d.stopping.wait(Duration::from_millis(300)) {
            if interrupted() {
                d.stop();
            }
        }
    });
}

fn finish_session(s: &Session) {
    if let Some(st) = s.stop_logging() {
        say(&format!("Saved {} rows to {}", st["rows"], st["file"].as_str().unwrap_or("")));
    }
    s.disconnect();
}

fn cmd_gauge(c: &Common, paths: &Paths, http_port: u16, no_browser: bool, no_auto_connect: bool, exit_when_idle: bool) -> Result<()> {
    if let Some(running) = webdash::find_running(http_port) {
        // already open (e.g. launched twice from the app menu): just show it
        say(&format!("0BIDII is already running at {running}"));
        if !no_browser {
            appwindow::open_browser(&running);
        }
        return Ok(());
    }
    let s = Arc::new(Session::new(paths.clone()));
    let served = webdash::serve(s.clone(), serve_opts(c, http_port, !no_browser, no_auto_connect, exit_when_idle))?;
    say(&format!("0BIDII dashboard: {}  (Ctrl+C to stop)", served.url));
    stop_on_ctrl_c(&served.dash);
    served.wait();
    finish_session(&s);
    Ok(())
}

fn cmd_app(c: &Common, paths: &Paths, http_port: u16, no_auto_connect: bool) -> Result<()> {
    let mut attempt = WindowAttempt::default();
    if let Some(running) = webdash::find_running(http_port) {
        // already open: show it again
        if appwindow::open_window(&running, paths, &mut attempt).is_none() {
            appwindow::open_browser(&running);
        }
        return Ok(());
    }
    let s = Arc::new(Session::new(paths.clone()));
    let mut served = webdash::serve(s.clone(), serve_opts(c, http_port, false, no_auto_connect, true))?;
    stop_on_ctrl_c(&served.dash);
    let window_log = paths.root.join("window.log");
    let _ = fs::remove_file(&window_log); // only keep the reason from the latest launch
    let started = Instant::now();
    match appwindow::open_window(&served.url, paths, &mut attempt) {
        Some(_) if started.elapsed() > Duration::from_secs(5) => served.shutdown(), // window closed: done
        Some(_) => served.wait(), // handed off to a browser that was already running: quit when idle
        None => {
            let reasons = if attempt.errors.is_empty() { "no window backend available".to_string() } else { attempt.errors.join("; ") };
            let note = format!(
                "Opened in the browser because the 0BIDII window couldn't start ({reasons}). Fix: {}. Details: run 0bidii doctor",
                appwindow::install_hint()
            );
            *served.dash.window_note.lock().unwrap() = Some(note.clone());
            say(&format!("[yellow]The 0BIDII window couldn't start, so it opened in your browser: {}[/]", served.url));
            for r in &attempt.errors {
                say(&format!("  - {r}"));
            }
            say(&format!("Fix: {}   (details: 0bidii doctor)", appwindow::install_hint()));
            let _ = fs::create_dir_all(&paths.root);
            let _ = fs::write(&window_log, format!("{note}\n"));
            appwindow::open_browser(&served.url);
            served.wait(); // until the tab has been closed for a while, or Ctrl+C
        }
    }
    finish_session(&s);
    Ok(())
}

fn cmd_doctor(paths: &Paths) -> Result<()> {
    let fp = std::env::var("FLATPAK_ID").map(|f| format!("  (Flatpak {f})")).unwrap_or_default();
    say(&format!("0BIDII {VERSION}{fp}"));
    for (check, ok, detail) in appwindow::diagnose() {
        say(&format!("  {} {check:<22} {detail}", if ok { "[green]OK[/]  " } else { "[red]NO[/]  " }));
    }
    say("");
    if appwindow::available_backends().is_empty() {
        say(&format!("[yellow]App window: not available, so 0BIDII will open in the browser.[/] Fix: {}", appwindow::install_hint()));
    } else {
        say("App window: will use Chrome/Chromium/Edge/Brave app mode.");
    }
    if let Some(r) = webdash::find_running(8088) {
        say(&format!("A 0BIDII dash is already running at {r}; launching again reuses it."));
    }
    let log = paths.root.join("window.log");
    if let Ok(t) = fs::read_to_string(&log) {
        say(&format!("Last fallback reason ({}):\n  {}", log.display(), t.trim()));
    }
    Ok(())
}

fn cmd_vin(vin: &str) -> Result<()> {
    let v = crate::vin::decode(Some(vin));
    let Some(v) = v.filter(|v| v["valid"] == true) else {
        say(&format!("{} isn't a standard 17-character VIN (letters I, O and Q are never used).", util::py_repr(vin)));
        return Ok(());
    };
    let s = |k: &str| v[k].as_str().map(str::to_string);
    say(&s("vin").unwrap_or_default());
    say(&format!(
        "  Make        {}{}",
        s("make").unwrap_or_else(|| "not in the database".into()),
        s("maker").map(|m| format!("  ({m})")).unwrap_or_default()
    ));
    say(&format!("  Model year  {}", v["year"].as_i64().map(|y| y.to_string()).unwrap_or_else(|| "unknown".into())));
    say(&format!(
        "  Built in    {}   (WMI {}, plant code {})",
        s("country").unwrap_or_else(|| "unknown".into()),
        s("wmi").unwrap_or_default(),
        s("plant_code").unwrap_or_default()
    ));
    say(&format!("  Check digit {}", if v["check_digit_ok"] == true { "OK" } else { "does not match (normal outside North America)" }));
    Ok(())
}

fn cmd_logos(paths: &Paths, create: bool) -> Result<()> {
    let folder = paths.logos();
    if create {
        fs::create_dir_all(&folder)?;
    }
    say(&format!("Logo folder: {}{}", folder.display(), if folder.exists() { "" } else { "  (not created yet; run with --create)" }));
    let exts: Vec<String> = LOGO_TYPES.iter().map(|(e, _)| format!(".{e}")).collect();
    say(&format!(
        "Save a logo with a transparent background as <name>{}. When 0BIDII detects that make from the VIN, it shows the logo in the middle of the dash, recolored to match the theme.\n",
        exts.join("/")
    ));
    for (slug, name) in MAKES {
        let mark = match webdash::brand_logo_path(paths, slug) {
            Some((p, _)) => format!("found: {}", p.file_name().unwrap_or_default().to_string_lossy()),
            None => "-".into(),
        };
        say(&format!("  {name:<15} {:<20} {mark}", format!("{slug}.svg")));
    }
    Ok(())
}

fn cmd_log(c: &Common, paths: &Paths, seconds: f64, interval: f64, keys: Option<String>, label: &str) -> Result<()> {
    let s = connect(c, paths)?;
    let st = s.start_logging(interval, parse_keys(keys), label)?;
    say(&format!(
        "Logging to {}  ({})",
        st["file"].as_str().unwrap_or(""),
        if seconds > 0.0 { format!("{}s", util::fmt_g(seconds)) } else { "until Ctrl+C".into() }
    ));
    let end = (seconds > 0.0).then(|| Instant::now() + Duration::from_secs_f64(seconds));
    while end.is_none_or(|e| Instant::now() < e) && !interrupted() {
        INTERRUPTED.wait(Duration::from_secs(1));
        let cur = s.logging_status().unwrap_or(json!({}));
        print!("\r  {} rows · {:.0}s · errors {}   ", cur["rows"], cur["seconds"].as_f64().unwrap_or(0.0), cur["errors"]);
        let _ = std::io::stdout().flush();
        if cur["logging"] != true {
            break;
        }
    }
    println!();
    let st = s.stop_logging().unwrap_or(json!({}));
    s.disconnect();
    let file = st["file"].as_str().unwrap_or("").to_string();
    say(&format!("Saved {} rows to {file}", st["rows"]));
    print_summary(Some(Path::new(&file)), paths);
    if let Some(sf) = st["summary_file"].as_str() {
        say(&format!("Trip summary (what Claude reads): {sf}"));
    }
    Ok(())
}

fn print_summary(path: Option<&Path>, paths: &Paths) {
    match summarize_log(path, &paths.logs()) {
        Err(e) => say(&e.to_string()),
        Ok(summ) => {
            let peak = summ["peak_boost_psi"].as_f64().map(py_float).unwrap_or_else(|| "--".into());
            say(&format!("\n{} rows · {:.0}s · peak boost {peak} psi", summ["rows"], summ["duration_s"].as_f64().unwrap_or(0.0)));
            for f in summ["flags"].as_array().into_iter().flatten() {
                say(&format!("  • {}", f.as_str().unwrap_or("")));
            }
        }
    }
}

fn cmd_codes(c: &Common, paths: &Paths) -> Result<()> {
    let s = connect(c, paths)?;
    let codes = s.trouble_codes();
    s.disconnect();
    let codes = codes?;
    for label in ["stored", "pending", "permanent"] {
        let items: Vec<String> = codes[label]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| format!("{} ({})", c["code"].as_str().unwrap_or(""), c["module"].as_str().unwrap_or("")))
            .collect();
        let mut title = label.to_string();
        title[..1].make_ascii_uppercase();
        say(&format!("{title:<10} {}", if items.is_empty() { "none".into() } else { items.join(", ") }));
    }
    say(codes["mil_note"].as_str().unwrap_or(""));
    Ok(())
}

// ---------------------------------------------------------------- service (writes)

fn service_session(c: &Common, svc: &SvcArgs, paths: &Paths) -> Result<Arc<Session>> {
    let s = connect(c, paths)?;
    if c.mock && svc.demo_engine_off {
        s.set_demo_engine(true)?;
    }
    say("Safety checks (read from the car just now):");
    for ch in service::preflight(&s)? {
        say(&format!("  {}  {:<26} {}", if ch.ok { "[green]OK[/]" } else { "[red]NO[/]" }, ch.name, ch.detail));
    }
    Ok(s)
}

fn ask(word: &str, given: &Option<String>) -> String {
    if let Some(g) = given {
        return g.clone();
    }
    if !std::io::stdin().is_terminal() {
        return String::new();
    }
    print!("Type {word} to go ahead, anything else cancels: ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line).is_err() {
        return String::new();
    }
    line.trim().to_string()
}

fn show_replies(res: &Value) {
    let replies = res["replies"].as_array().cloned().unwrap_or_default();
    for r in &replies {
        let status = if r["ok"] == true { "OK".to_string() } else { r["error"].as_str().unwrap_or("refused").to_string() };
        say(&format!("  {:<5} {:<24} {status}", r["module"].as_str().unwrap_or(""), r["hex"].as_str().unwrap_or("")));
    }
    if replies.is_empty() {
        say("  (no module answered)");
    }
}

fn cmd_clear_codes(c: &Common, svc: &SvcArgs, paths: &Paths) -> Result<()> {
    let s = service_session(c, svc, paths)?;
    say(&format!("\n{}\n", service::CLEAR_WARNING));
    let r = (|| -> Result<()> {
        let res = service::clear_codes(&s, Some(&ask("CLEAR", &svc.confirm)))?;
        show_replies(&res);
        let after: Vec<String> =
            res["codes_after"]["stored"].as_array().into_iter().flatten().filter_map(|c| c["code"].as_str().map(str::to_string)).collect();
        say(&format!("Stored codes now: {}", if after.is_empty() { "none".into() } else { after.join(", ") }));
        say(&format!("Backup of what was there before: {}", res["backup"].as_str().unwrap_or("")));
        Ok(())
    })();
    s.disconnect();
    r
}

fn cmd_reset_module(c: &Common, svc: &SvcArgs, paths: &Paths, module: &str, kind: &str) -> Result<()> {
    let s = service_session(c, svc, paths)?;
    let label = service::reset_type(kind).map(|(_, l)| l).unwrap_or(kind);
    say(&format!(
        "\n{label} of {}. The module restarts; anything it learned since the last drive (like idle trims) may relearn.\n",
        service::module_label(module)
    ));
    let r = (|| -> Result<()> {
        let res = service::reset_module(&s, module, kind, Some(&ask("RESET", &svc.confirm)))?;
        show_replies(&res);
        say(res["note"].as_str().unwrap_or(""));
        Ok(())
    })();
    s.disconnect();
    r
}

fn cmd_send(c: &Common, svc: &SvcArgs, paths: &Paths, header: &str, data: &str) -> Result<()> {
    let ex = service::explain(data)?;
    say(&format!(
        "{}  →  {} {}  ({})",
        ex["bytes"].as_str().unwrap_or(""),
        ex["service"].as_str().unwrap_or(""),
        ex["name"].as_str().unwrap_or(""),
        ex["kind"].as_str().unwrap_or("")
    ));
    if ex["allowed"] != true {
        return Err(Error::refused("this app never sends that service."));
    }
    let read = ex["kind"] == "read";
    let s = if read { connect(c, paths)? } else { service_session(c, svc, paths)? };
    let confirm = if read { None } else { Some(ask("WRITE", &svc.confirm)) };
    let r = service::raw_request(&s, header, data, confirm.as_deref()).map(|res| show_replies(&res));
    s.disconnect();
    r
}

fn cmd_service_log(paths: &Paths, limit: usize) -> Result<()> {
    let s = Session::new(paths.clone());
    let rows = service::history(&s, limit);
    if rows.is_empty() {
        say("No clears, resets or writes yet.");
    }
    for r in rows {
        let g = |k: &str| r[k].as_str().unwrap_or("").to_string();
        let why = r["why"].as_str().map(|w| format!("  ({w})")).unwrap_or_default();
        let demo = if r["mock"] == true { "  (demo car)" } else { "" };
        say(&format!("{}  {:<6} {:<8} {}{why}{demo}", g("time"), g("action"), g("result"), g("what")));
    }
    Ok(())
}

fn cmd_discover(c: &Common, paths: &Paths, start: &str, end: &str) -> Result<()> {
    let start = u16::from_str_radix(start, 16).map_err(|_| Error::value("--start must be hex, like 2600"))?;
    let end = u16::from_str_radix(end, 16).map_err(|_| Error::value("--end must be hex, like 26FF"))?;
    let s = connect(c, paths)?;
    say("Discovery run (read-only). Best with the engine warm and idling. This takes ~30-60s...");
    let res = s.discover(start, end);
    s.disconnect();
    let res = res?;
    say("\nForum readings:");
    for f in res["forum_readings"].as_array().into_iter().flatten() {
        let status = if f["answered"] == true { "answered" } else { "no answer" };
        let val = match f["value"].as_f64() {
            Some(v) => format!(" = {} {}", py_float(v), f["unit"].as_str().unwrap_or("")),
            None => String::new(),
        };
        let conf = if f["confirmed_on_11th_gen"] == true { "" } else { "  (unconfirmed)" };
        say(&format!(
            "  {:<15} {:<8} {status}{val}   raw {}{conf}",
            f["key"].as_str().unwrap_or(""),
            f["request"].as_str().unwrap_or(""),
            f["raw"].as_str().unwrap_or("None")
        ));
    }
    let hits = res["mode22_scan"]["answered"].as_array().cloned().unwrap_or_default();
    say(&format!("\nMode 22 scan {}: {} IDs answered", res["mode22_scan"]["range"].as_str().unwrap_or(""), hits.len()));
    for h in hits.iter().take(40) {
        say(&format!("  {}: {}", h["did"].as_str().unwrap_or(""), h["raw"].as_str().unwrap_or("")));
    }
    say(&format!("\nSaved full report: {}", res["saved_to"].as_str().unwrap_or("")));
    Ok(())
}

// ---------------------------------------------------------------- Claude Desktop

pub fn claude_config_path() -> PathBuf {
    let home = util::home_dir();
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Claude/claude_desktop_config.json")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or(home).join("Claude").join("claude_desktop_config.json")
    } else {
        home.join(".config/Claude/claude_desktop_config.json")
    }
}

/// How Claude should start the connector, from *outside* any sandbox.
pub fn server_launch(port: Option<&str>, mock: bool, flatpak_id: Option<&str>, launcher: Option<&str>, exe: &str) -> Value {
    let mut extra: Vec<String> = Vec::new();
    if let Some(p) = port {
        extra.extend(["--port".into(), p.to_string()]);
    }
    if mock {
        extra.push("--mock".into());
    }
    if let Some(id) = flatpak_id {
        let mut args = vec!["run".to_string(), "--command=0bidii".into(), id.to_string(), "mcp".into()];
        args.extend(extra);
        return json!({"command": "flatpak", "args": args});
    }
    let mut args = vec!["mcp".to_string()];
    args.extend(extra);
    json!({"command": launcher.unwrap_or(exe), "args": args})
}

fn cmd_claude_setup(port: Option<&str>, mock: bool, write: bool) -> Result<()> {
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "0bidii".into());
    let flatpak = std::env::var("FLATPAK_ID").ok();
    let launcher = crate::env("LAUNCHER");
    let entry = server_launch(port, mock, flatpak.as_deref(), launcher.as_deref(), &exe);
    let path = claude_config_path();
    let snippet = serde_json::to_string_pretty(&json!({"mcpServers": {"0bidii": entry}}))?;
    let mut code_cmd = format!("claude mcp add 0bidii -- {}", entry["command"].as_str().unwrap_or(""));
    for a in entry["args"].as_array().into_iter().flatten() {
        code_cmd.push(' ');
        code_cmd.push_str(a.as_str().unwrap_or(""));
    }
    if !write {
        say(&format!("Claude Desktop config file: {}\nAdd this (or run again with --write):\n", path.display()));
        println!("{snippet}");
        say("\nUsing Claude Code in a terminal instead? Run this on the host:\n");
        println!("{code_cmd}");
        return Ok(());
    }
    let mut config = Map::new();
    if path.exists() {
        let _ = fs::copy(&path, path.with_extension("json.bak"));
        let text = fs::read_to_string(&path)?;
        let text = if text.trim().is_empty() { "{}".to_string() } else { text };
        match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(m)) => config = m,
            _ => {
                say(&format!("[red]Couldn't parse {}. Fix it by hand or move it aside.[/red]", path.display()));
                return Ok(());
            }
        }
    }
    let servers = config.entry("mcpServers").or_insert(json!({}));
    if let Some(m) = servers.as_object_mut() {
        let old_names = ["civic-obd", "0bidi"]; // old names
        for old in old_names {
            m.remove(old);
        }
        m.insert("0bidii".into(), entry);
    }
    let write_res = path
        .parent()
        .map(fs::create_dir_all)
        .transpose()
        .and_then(|_| fs::write(&path, serde_json::to_string_pretty(&Value::Object(config)).unwrap_or_default()));
    match write_res {
        Ok(()) => say(&format!("Wrote 0bidii into {} (backup saved next to it). Fully quit and reopen Claude Desktop.", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            say(&format!("[red]No permission to write {}.[/red] Paste this in yourself:\n", path.display()));
            println!("{snippet}");
        }
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

// ------------------------------------------------------------------ link

fn show_status(st: &Value) {
    let o = &st["oil"];
    let n = |v: &Value, unit: &str, digits: usize| match v.as_f64() {
        None => "—".to_string(),
        Some(x) => format!("{}{unit}", util::thousands_f(x, digits)),
    };
    let fuel = if st["fuel_pct"].is_null() {
        "—".to_string()
    } else {
        format!(
            "{}  ·  {}  ·  ~{} range  ({}{})",
            n(&st["fuel_pct"], " %", 0),
            n(&st["fuel_gal"], " gal", 1),
            n(&st["range_mi"], " mi", 0),
            n(&st["mpg"], " mpg", 1),
            if st["mpg_learned"] == true { "" } else { ", EPA until it learns yours" }
        )
    };
    let miles = if st["odometer_mi"].is_null() {
        "—  (set it once: 0bidii link set-odometer <miles>)".to_string()
    } else {
        format!(
            "{}{}",
            n(&st["odometer_mi"], " mi", 0),
            if st["odometer_source"] == "car" { "  (from the car)" } else { "  (counted by Link)" }
        )
    };
    let oil = if o["pct"].is_null() {
        "—  (log your last change: 0bidii link oil-change --odometer <miles>)".to_string()
    } else {
        format!("{} %  ({})  ·  {}", o["pct"], if o["source"] == "honda" { "Honda" } else { "estimate" }, o["text"].as_str().unwrap_or(""))
    };
    let lights = match st["mil_on"].as_bool() {
        None => "—".to_string(),
        Some(true) => format!("ON, {} code(s). See them with: 0bidii codes", st["dtc_count"]),
        Some(false) => "off".to_string(),
    };
    let batt = if st["battery_v"].is_null() {
        "—".to_string()
    } else {
        format!("{}  ·  {}", n(&st["battery_v"], " V", 1), st["battery_verdict"].as_str().unwrap_or(""))
    };
    for (k, v) in [("Fuel", fuel), ("Mileage", miles), ("Oil life", oil), ("Check engine", lights), ("Battery", batt)] {
        say(&format!("  {k:<13} {v}"));
    }
}

fn run_link(cmd: LinkCmd, paths: &Paths) -> Result<()> {
    match cmd {
        LinkCmd::Status { common, json: as_json } => {
            let s = connect(&common, paths)?;
            let mon = LinkMonitor::new(s.clone(), Arc::new(LinkStore::new(paths.link())), "terminal");
            let st = mon.refresh();
            s.disconnect();
            let st = st?;
            show_status(&st);
            if as_json {
                println!("{}", serde_json::to_string_pretty(&st)?);
            }
            Ok(())
        }
        LinkCmd::OilChange { odometer } => note(paths, json!({"type": "oil_change", "odometer_mi": odometer})),
        LinkCmd::DashOil { pct } => note(paths, json!({"type": "dash_oil", "pct": pct})),
        LinkCmd::SetOdometer { miles } => note(paths, json!({"type": "set_odometer", "mi": miles})),
        LinkCmd::Key { new } => {
            if new {
                paths.save_config(obj([("link_key", Value::Null)]));
                say("Made a new Link key. Phones with the old one need the new link.");
            }
            say(&link_server::link_key(paths));
            Ok(())
        }
        LinkCmd::Serve { common, server, push, push_key, interval } => link_serve(paths, &common, &server, push, push_key, interval),
        LinkCmd::Relay { server } => {
            let key = link_server::link_key(paths);
            let relay = Arc::new(link_server::Relay::new(Some(paths.link().join("relay.json"))));
            let mut srv = link_server::start(link_server::make_handler(key.clone(), None, Some(relay)), &server.bind, server.http_port)?;
            serve_banner(srv.port(), &key, server.public_url.as_deref());
            say(&format!(
                "Car box command:  0bidii link serve --push {} --push-key {key}",
                server.public_url.as_deref().unwrap_or("https://<this-box>")
            ));
            INTERRUPTED.wait_forever();
            srv.shutdown();
            Ok(())
        }
        LinkCmd::Hunt(h) => run_hunt(h, paths),
    }
}

/// oil-change / dash-oil / set-odometer: change Link's own notes. Never touches the car.
fn note(paths: &Paths, ev: Value) -> Result<()> {
    let store = LinkStore::new(paths.link());
    apply_calibration(&store, &ev)?;
    say("Saved.");
    show_status(&compose(&store, None, None));
    Ok(())
}

fn serve_banner(port: u16, key: &str, public_url: Option<&str>) {
    let urls = match public_url {
        Some(u) => vec![format!("{}/?k={key}", u.trim_end_matches('/'))],
        None => link_server::phone_urls(port, key),
    };
    say(&format!("0BIDII Link on port {port}. Open this on your iPhone, then Share → Add to Home Screen:"));
    for u in &urls {
        say(&format!("  {u}"));
    }
    if let Some(u) = urls.first() {
        qr::print(u);
    }
    say("Ctrl+C to stop.");
}

/// Headless: read the car and serve Link to phones. The car box runs this.
fn link_serve(
    paths: &Paths,
    common: &Common,
    server: &ServerArgs,
    push: Option<String>,
    push_key: Option<String>,
    interval: f64,
) -> Result<()> {
    let key = link_server::link_key(paths);
    let s = Arc::new(Session::new(paths.clone()));
    let source = if push.is_some() { "car box" } else { "laptop" };
    let mon = LinkMonitor::with_options(s.clone(), Arc::new(LinkStore::new(paths.link())), source, interval, true, 2.0);
    let mut srv = link_server::start(link_server::make_handler(key.clone(), Some(mon.clone()), None), &server.bind, server.http_port)?;
    serve_banner(srv.port(), &key, server.public_url.as_deref());
    mon.start();
    let pusher = push.as_ref().map(|url| {
        let p = link_server::Pusher::new(mon.clone(), url, push_key.as_deref().unwrap_or(&key), interval);
        p.start();
        say(&format!("Pushing to {url} every {} s.", util::fmt_g(interval)));
        p
    });
    while !interrupted() {
        if !s.connected() {
            match s.connect(common.port.as_deref(), common.mock) {
                Ok(_) => {
                    say(&format!("Connected to the car on {}.", s.port().unwrap_or_default()));
                    mon.kick.set();
                }
                Err(e) => {
                    // car off / adapter asleep: keep trying
                    say(&format!("[dim]Car not answering ({e}). Trying again in 30 s.[/dim]"));
                    INTERRUPTED.wait(Duration::from_secs(30));
                    continue;
                }
            }
        }
        INTERRUPTED.wait(Duration::from_secs(5));
        if mon.fails.load(std::sync::atomic::Ordering::SeqCst) >= 3 {
            // car switched off or adapter dropped: start over
            say(&format!("[dim]Lost the car ({}). Reconnecting.[/dim]", mon.error().unwrap_or_default()));
            mon.fails.store(0, std::sync::atomic::Ordering::SeqCst);
            s.disconnect();
        }
    }
    mon.halt.set();
    if let Some(p) = pusher {
        p.halt.set();
    }
    srv.shutdown();
    s.disconnect();
    Ok(())
}

// ------------------------------------------------------------------ hunt

fn snap_file(store: &LinkStore, header: &str) -> PathBuf {
    store.hunt_dir().join(format!("snapshots-{header}.jsonl"))
}

fn load_snaps(store: &LinkStore, header: &str) -> Vec<Snapshot> {
    fs::read_to_string(snap_file(store, header))
        .map(|t| t.lines().filter(|l| !l.trim().is_empty()).filter_map(|l| serde_json::from_str(l).ok()).collect())
        .unwrap_or_default()
}

fn run_hunt(cmd: HuntCmd, paths: &Paths) -> Result<()> {
    let store = LinkStore::new(paths.link());
    match cmd {
        HuntCmd::Rank { module } => {
            let header = did_hunt::module_header(&module)?;
            let snaps = load_snaps(&store, &header);
            let ranked = match did_hunt::rank(&snaps, 15) {
                Ok(r) => r,
                Err(e) => {
                    say(&format!("{e}. You have {} snapshot(s); take another once the dash % has dropped.", snaps.len()));
                    return Ok(());
                }
            };
            for (i, c) in ranked.iter().enumerate() {
                let vals: Vec<String> = c.values.iter().map(|v| py_float(*v)).collect();
                let dash: Vec<String> = c.dash.iter().map(|v| py_float(*v)).collect();
                say(&format!(
                    "  #{:<2} DID {} byte {} ({}): [{}] vs dash [{}]  error {}",
                    i + 1,
                    c.did,
                    c.offset,
                    c.scale,
                    vals.join(", "),
                    dash.join(", "),
                    py_float(c.mean_error)
                ));
            }
            if !ranked.is_empty() {
                say("If #1 has error 0, it's almost certainly Honda's number: 0bidii link hunt use 1");
            }
            fs::create_dir_all(store.hunt_dir())?;
            fs::write(store.hunt_dir().join(format!("rank-{header}.json")), serde_json::to_string_pretty(&ranked)?)?;
            Ok(())
        }
        HuntCmd::Use { rank, module } => {
            let header = did_hunt::module_header(&module)?;
            let text = fs::read_to_string(store.hunt_dir().join(format!("rank-{header}.json")))
                .map_err(|_| Error::value("Run 0bidii link hunt rank first."))?;
            let ranked: Vec<did_hunt::Candidate> = serde_json::from_str(&text)?;
            let c = ranked.get(rank.wrapping_sub(1)).ok_or_else(|| Error::value(format!("There's no candidate #{rank}.")))?;
            {
                let mut st = store.lock();
                st.recipe = Some(c.recipe());
                store.save(&st);
            }
            say(&format!("Link now reads Honda's oil life from {} DID {} byte {}.", c.header, c.did, c.offset));
            Ok(())
        }
        HuntCmd::Sweep { common, module, start, end } => {
            let header = did_hunt::module_header(&module)?;
            let start = u16::from_str_radix(&start, 16).map_err(|_| Error::value("--start must be hex"))?;
            let end = u16::from_str_radix(&end, 16).map_err(|_| Error::value("--end must be hex"))?;
            let s = connect(&common, paths)?;
            say(&format!(
                "Reading every data ID from {header}. Read-only. Ignition ON, engine OFF is fine; it stops below {} V and you can resume. Ctrl+C pauses.",
                did_hunt::BATTERY_FLOOR_V
            ));
            let t0 = Instant::now();
            let r = SessionReader::new(&s);
            let res = did_hunt::sweep(
                &r,
                &header,
                &store.hunt_dir(),
                start,
                end,
                |did, end, n| {
                    if did % 256 == 0 {
                        say(&format!("  {did:04X}/{end:04X}  ·  {n} answered  ·  {:.0} min", t0.elapsed().as_secs_f64() / 60.0));
                    }
                },
                interrupted,
            );
            s.disconnect();
            let res = res?;
            if res.stopped_reason.as_deref() == Some("stopped by you") {
                say("Paused. Run the same command to pick up where it stopped.");
                return Ok(());
            }
            say(&format!(
                "{}. {} IDs answered. Next: 0bidii link hunt snapshot --module {module} --dash <dash %>",
                if res.finished { "Done".to_string() } else { format!("Stopped: {}", res.stopped_reason.unwrap_or_default()) },
                res.found.len()
            ));
            Ok(())
        }
        HuntCmd::Snapshot { common, module, dash } => {
            let header = did_hunt::module_header(&module)?;
            let found = did_hunt::load_sweep(&store.hunt_dir(), &header).map(|s| s.found).unwrap_or_default();
            if found.is_empty() {
                say(&format!("Run 0bidii link hunt sweep --module {module} first."));
                return Ok(());
            }
            let s = connect(&common, paths)?;
            let dids: Vec<u16> = found.keys().filter_map(|k| u16::from_str_radix(k, 16).ok()).collect();
            let snap = did_hunt::snapshot(&SessionReader::new(&s), &header, &dids, dash);
            s.disconnect();
            let snap = snap?;
            fs::create_dir_all(store.hunt_dir())?;
            let mut f = fs::OpenOptions::new().create(true).append(true).open(snap_file(&store, &header))?;
            writeln!(f, "{}", serde_json::to_string(&snap)?)?;
            let n = load_snaps(&store, &header).len();
            say(&format!(
                "Snapshot {n} saved at dash {} %. {}",
                util::fmt_g(dash),
                if n > 1 { "Now: 0bidii link hunt rank" } else { "Take another after the dash % drops." }
            ));
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::APP_ID;

    #[test]
    fn plain_command_opens_the_app_window() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(default_to_app(&[]), v(&["app"]));
        assert_eq!(default_to_app(&v(&["--mock"])), v(&["app", "--mock"]));
        assert_eq!(default_to_app(&v(&["--port", "bt:00:1D:A5:68:98:8B"])), v(&["app", "--port", "bt:00:1D:A5:68:98:8B"]));
        assert_eq!(default_to_app(&v(&["gauge"])), v(&["gauge"])); // browser mode still there
        assert_eq!(default_to_app(&v(&["--help"])), v(&["--help"]));
    }

    #[test]
    fn claude_launch_command_outside_and_inside_flatpak() {
        let plain = server_launch(Some("/dev/rfcomm0"), false, None, None, "/home/me/.cargo/bin/0bidii");
        assert_eq!(plain["command"], "/home/me/.cargo/bin/0bidii");
        assert_eq!(plain["args"], json!(["mcp", "--port", "/dev/rfcomm0"]));
        assert_eq!(server_launch(None, false, None, Some("/usr/bin/0bidii"), "x"), json!({"command": "/usr/bin/0bidii", "args": ["mcp"]}));
        assert_eq!(
            server_launch(None, true, Some(APP_ID), None, "x"),
            json!({"command": "flatpak", "args": ["run", "--command=0bidii", "io.github.zerobidii.ZeroBIDII", "mcp", "--mock"]})
        );
    }

    #[test]
    fn every_command_parses() {
        Cli::command_for_test();
    }

    impl Cli {
        fn command_for_test() {
            use clap::CommandFactory;
            Cli::command().debug_assert();
        }
    }
}
