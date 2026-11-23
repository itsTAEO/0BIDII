//! Show the dashboard in its own window, using a Chromium-family browser's "app" mode
//! (Edge, Chrome, Chromium, Brave). No toolkit or webview to install: if none of those
//! browsers is around, the caller opens a normal browser tab instead.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::bluetooth::which;
use crate::config::Paths;
use crate::APP_ID;

pub const WINDOW_SIZE: (u32, u32) = (1440, 900);

pub fn in_flatpak() -> bool {
    std::env::var_os("FLATPAK_ID").is_some()
}

/// Chromium-family browsers on this computer.
pub fn chromium_candidates() -> Vec<String> {
    let names =
        ["microsoft-edge", "msedge", "google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "brave-browser", "brave"];
    let mut found: Vec<String> = names.iter().filter_map(|n| which(n)).collect();
    if cfg!(windows) {
        for var in ["PROGRAMFILES(X86)", "PROGRAMFILES", "LOCALAPPDATA"] {
            let Some(base) = std::env::var_os(var) else { continue };
            for rel in [
                r"Microsoft\Edge\Application\msedge.exe",
                r"Google\Chrome\Application\chrome.exe",
                r"BraveSoftware\Brave-Browser\Application\brave.exe",
            ] {
                let p = PathBuf::from(&base).join(rel);
                if p.exists() {
                    found.push(p.to_string_lossy().into_owned());
                }
            }
        }
    } else if cfg!(target_os = "macos") {
        for app in ["Google Chrome", "Microsoft Edge", "Brave Browser", "Chromium"] {
            let p = Path::new("/Applications").join(format!("{app}.app")).join("Contents/MacOS").join(app);
            if p.exists() {
                found.push(p.to_string_lossy().into_owned());
            }
        }
    }
    found.dedup();
    found
}

/// Why the app window didn't open, one entry per thing that was tried.
#[derive(Debug, Default)]
pub struct WindowAttempt {
    pub errors: Vec<String>,
}

/// Show `url` in an app window and block until it's closed.
///
/// Returns the backend used, or None when no app-window option worked; the reasons are
/// in `attempt.errors`.
pub fn open_window(url: &str, paths: &Paths, attempt: &mut WindowAttempt) -> Option<&'static str> {
    attempt.errors.clear();
    if crate::env("WINDOW").as_deref() == Some("browser") {
        attempt.errors.push("OBIDI_WINDOW=browser is set, so browser mode was asked for".into());
        return None;
    }
    if in_flatpak() {
        attempt.errors.push("Chrome/Chromium/Edge/Brave app mode: not reachable from inside the Flatpak sandbox".into());
        return None;
    }
    let cands = chromium_candidates();
    if cands.is_empty() {
        attempt.errors.push("Chrome/Chromium/Edge/Brave app mode: none installed".into());
        return None;
    }
    // its own profile, so it runs as a separate window we can wait on
    let profile = paths.root.join("window-profile");
    let _ = std::fs::create_dir_all(&profile);
    for exe in cands {
        let started = Instant::now();
        let child = Command::new(&exe)
            .arg(format!("--app={url}"))
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg(format!("--window-size={},{}", WINDOW_SIZE.0, WINDOW_SIZE.1))
            .arg(format!("--class={APP_ID}"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                attempt.errors.push(format!("{}: {e}", short(&exe)));
                continue;
            }
        };
        let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(0);
        if code != 0 && started.elapsed() < Duration::from_secs(5) {
            // died on startup (no display, bad profile, ...)
            attempt.errors.push(format!("{} exited right away (code {code})", short(&exe)));
            continue;
        }
        return Some("chromium-app");
    }
    None
}

fn short(exe: &str) -> String {
    Path::new(exe).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| exe.to_string())
}

/// Open a URL in the default browser (a tab, not an app window).
pub fn open_browser(url: &str) -> bool {
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", "start", "", url]);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        c.arg(url);
        c
    } else {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };
    cmd.stdout(Stdio::null()).stderr(Stdio::null()).spawn().is_ok()
}

pub fn install_hint() -> String {
    if in_flatpak() {
        return "the Flatpak always opens in your browser; for a separate window install the RPM or run the binary directly".into();
    }
    if cfg!(target_os = "linux") {
        if Path::new("/etc/fedora-release").exists() {
            return "sudo dnf install chromium   (or Google Chrome, Edge or Brave)".into();
        }
        if which("apt").is_some() {
            return "sudo apt install chromium   (or Google Chrome, Edge or Brave)".into();
        }
        return "install Chromium, Google Chrome, Edge or Brave".into();
    }
    "install Microsoft Edge or Google Chrome".into()
}

/// (check, ok, detail) rows explaining whether the app window can open here.
pub fn diagnose() -> Vec<(String, bool, String)> {
    let mut rows = vec![(
        "0BIDII".to_string(),
        true,
        format!("{} {}", std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default(), crate::VERSION),
    )];
    if cfg!(target_os = "linux") {
        let disp = std::env::var("WAYLAND_DISPLAY").ok().or_else(|| std::env::var("DISPLAY").ok()).filter(|d| !d.is_empty());
        rows.push((
            "Display".into(),
            disp.is_some(),
            disp.unwrap_or_else(|| "no WAYLAND_DISPLAY or DISPLAY: start it from your desktop session".into()),
        ));
    }
    let cands = chromium_candidates();
    rows.push((
        "Chromium-type browser".into(),
        !cands.is_empty(),
        if cands.is_empty() { "none (Firefox has no app mode)".into() } else { cands.join(", ") },
    ));
    if in_flatpak() {
        rows.push(("Flatpak".into(), false, "the sandbox can't start a host browser in app mode, so the dash opens as a tab".into()));
    }
    if crate::env("WINDOW").as_deref() == Some("browser") {
        rows.push(("OBIDI_WINDOW".into(), false, "set to 'browser', which forces browser mode".into()));
    }
    rows
}

pub fn available_backends() -> Vec<&'static str> {
    if in_flatpak() || chromium_candidates().is_empty() {
        vec![]
    } else {
        vec!["chromium-app"]
    }
}
