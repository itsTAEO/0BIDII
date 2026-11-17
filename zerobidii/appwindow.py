"""Show the dashboard in its own app window instead of a browser tab.

Tried in order, first that works wins:
  1. GTK 4 + WebKitGTK 6   (Fedora/GNOME: python3-gobject, gtk4, webkitgtk6.0)
  2. GTK 3 + WebKitGTK 4.1 (older Linux desktops)
  3. Edge / Chrome / Chromium / Brave in "app" mode (Windows, macOS, anything with one)
Returns False if none is available, and the caller falls back to a browser tab.

Each of these blocks until the window is closed.
"""

from __future__ import annotations

import logging
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

from . import APP_ID, APP_NAME

log = logging.getLogger(__name__)

WINDOW_SIZE = (1440, 900)


def _external(uri: str, base: str) -> bool:
    return not (uri.startswith(base) or uri.startswith(("about:", "data:", "blob:")))


def _saved_theme() -> str:
    try:
        from .session import load_config

        return load_config().get("theme", "system")
    except Exception:  # noqa: BLE001
        return "system"


# ---------------------------------------------------------------------- GTK 4


def _gtk4(url: str) -> bool:
    import gi

    gi.require_version("WebKit", "6.0")  # check WebKit first so a miss doesn't lock in GTK 4
    gi.require_version("Gtk", "4.0")
    gi.require_version("Gdk", "4.0")
    from gi.repository import Gdk, Gio, Gtk, WebKit

    if not Gtk.init_check():
        raise RuntimeError("GTK couldn't connect to the display (no Wayland/X11 session?)")
    app = Gtk.Application(application_id=APP_ID, flags=Gio.ApplicationFlags.DEFAULT_FLAGS)
    state: dict = {"win": None, "error": None}

    def on_activate(application):
        try:
            build(application)
        except Exception as exc:  # noqa: BLE001  GTK would print and swallow this; hand it back instead
            state["error"] = exc
            application.quit()

    def build(application):
        if state["win"] is not None:  # launched again: bring the existing window forward
            state["win"].present()
            return
        win = Gtk.ApplicationWindow(application=application, title=APP_NAME)
        win.set_default_size(*WINDOW_SIZE)
        win.set_icon_name(APP_ID)

        view = WebKit.WebView()
        settings = view.get_settings()
        settings.set_enable_developer_extras(bool(os.environ.get("OBIDI_DEVTOOLS")))
        light = _saved_theme() == "light"
        view.set_background_color(Gdk.RGBA(red=232 / 255, green=234 / 255, blue=242 / 255, alpha=1) if light
                                  else Gdk.RGBA(red=1 / 255, green=2 / 255, blue=8 / 255, alpha=1))

        def decide(_view, decision, kind):
            if kind in (WebKit.PolicyDecisionType.NAVIGATION_ACTION, WebKit.PolicyDecisionType.NEW_WINDOW_ACTION):
                uri = decision.get_navigation_action().get_request().get_uri()
                if _external(uri, url):  # links leave the app window and open in the real browser
                    Gio.AppInfo.launch_default_for_uri(uri, None)
                    decision.ignore()
                    return True
            return False

        view.connect("decide-policy", decide)

        keys = Gtk.EventControllerKey()

        def on_key(_ctrl, keyval, _code, _mods):
            if keyval == Gdk.KEY_F11:
                win.unfullscreen() if win.is_fullscreen() else win.fullscreen()
                return True
            return False

        keys.connect("key-pressed", on_key)
        win.add_controller(keys)

        view.load_uri(url)
        win.set_child(view)
        win.maximize()
        win.present()
        state["win"] = win

    app.connect("activate", on_activate)
    app.run([sys.argv[0]])
    if state["error"] is not None:
        raise state["error"]
    return True


# ---------------------------------------------------------------------- GTK 3


def _gtk3(url: str) -> bool:
    import gi

    gi.require_version("WebKit2", "4.1")
    gi.require_version("Gtk", "3.0")
    gi.require_version("Gdk", "3.0")
    from gi.repository import Gdk, Gio, Gtk, WebKit2

    ok, _ = Gtk.init_check(None)
    if not ok:
        raise RuntimeError("GTK couldn't connect to the display (no Wayland/X11 session?)")
    app = Gtk.Application(application_id=APP_ID, flags=Gio.ApplicationFlags.FLAGS_NONE)
    state: dict = {"win": None, "error": None}

    def on_activate(application):
        try:
            build(application)
        except Exception as exc:  # noqa: BLE001
            state["error"] = exc
            application.quit()

    def build(application):
        if state["win"] is not None:
            state["win"].present()
            return
        win = Gtk.ApplicationWindow(application=application, title=APP_NAME)
        win.set_default_size(*WINDOW_SIZE)
        win.set_icon_name(APP_ID)
        view = WebKit2.WebView()

        def decide(_view, decision, kind):
            if kind in (WebKit2.PolicyDecisionType.NAVIGATION_ACTION, WebKit2.PolicyDecisionType.NEW_WINDOW_ACTION):
                uri = decision.get_navigation_action().get_request().get_uri()
                if _external(uri, url):
                    Gio.AppInfo.launch_default_for_uri(uri, None)
                    decision.ignore()
                    return True
            return False

        view.connect("decide-policy", decide)

        fullscreen = {"on": False}

        def on_key(_w, event):
            if event.keyval == Gdk.KEY_F11:
                win.unfullscreen() if fullscreen["on"] else win.fullscreen()
                fullscreen["on"] = not fullscreen["on"]
                return True
            return False

        win.connect("key-press-event", on_key)
        view.load_uri(url)
        win.add(view)
        win.maximize()
        win.show_all()
        state["win"] = win

    app.connect("activate", on_activate)
    app.run([sys.argv[0]])
    if state["error"] is not None:
        raise state["error"]
    return True


# ---------------------------------------------------------------------- Chromium family


def _chromium_candidates() -> list[str]:
    names = ["microsoft-edge", "msedge", "google-chrome", "google-chrome-stable", "chromium", "chromium-browser",
             "brave-browser", "brave"]
    found = [p for p in (shutil.which(n) for n in names) if p]
    if sys.platform.startswith("win"):
        for base in filter(None, [os.environ.get("PROGRAMFILES(X86)"), os.environ.get("PROGRAMFILES"),
                                  os.environ.get("LOCALAPPDATA")]):
            for rel in (r"Microsoft\Edge\Application\msedge.exe", r"Google\Chrome\Application\chrome.exe",
                        r"BraveSoftware\Brave-Browser\Application\brave.exe"):
                p = Path(base) / rel
                if p.exists():
                    found.append(str(p))
    elif sys.platform == "darwin":
        for app in ("Google Chrome", "Microsoft Edge", "Brave Browser", "Chromium"):
            p = Path("/Applications") / f"{app}.app" / "Contents" / "MacOS" / app
            if p.exists():
                found.append(str(p))
    return found


def _chromium_app(url: str) -> bool:
    from .session import DATA_DIR

    for exe in _chromium_candidates():
        profile = DATA_DIR / "window-profile"  # its own profile, so it runs as a separate window we can wait on
        profile.mkdir(parents=True, exist_ok=True)
        cmd = [exe, f"--app={url}", f"--user-data-dir={profile}", "--no-first-run",
               "--no-default-browser-check", f"--window-size={WINDOW_SIZE[0]},{WINDOW_SIZE[1]}",
               f"--class={APP_ID}"]
        try:
            proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        except OSError as exc:
            log.debug("couldn't start %s: %s", exe, exc)
            continue
        started = time.monotonic()
        code = proc.wait()
        if code != 0 and time.monotonic() - started < 5:  # died on startup (no display, bad profile, ...)
            raise RuntimeError(f"{Path(exe).name} exited right away (code {code})")
        return True
    return False


# ---------------------------------------------------------------------- entry


def available_backends() -> list[str]:
    out = []
    try:
        import gi

        repo = gi.Repository.get_default()
        if "6.0" in repo.enumerate_versions("WebKit"):
            out.append("gtk4-webkit6")
        elif "4.1" in repo.enumerate_versions("WebKit2"):
            out.append("gtk3-webkit2")
    except Exception:  # noqa: BLE001
        pass
    if _chromium_candidates():
        out.append("chromium-app")
    return out


BACKENDS = (("gtk4-webkit6", "GTK 4 + WebKitGTK 6"), ("gtk3-webkit2", "GTK 3 + WebKitGTK 4.1"),
            ("chromium-app", "Chrome/Chromium/Edge/Brave app mode"))

# Why each window backend didn't work on the last open_window() call, e.g.
# ["GTK 4 + WebKitGTK 6: Namespace WebKit not available for version 6.0", ...]
last_errors: list[str] = []


def _describe(exc: BaseException) -> str:
    return str(exc).strip().splitlines()[0] if str(exc).strip() else type(exc).__name__


def open_window(url: str) -> str | None:
    """Show `url` in an app window and block until it's closed.

    Returns the backend used, or None when no app-window option worked; the
    reasons are left in `last_errors`.
    """
    last_errors.clear()
    if os.environ.get("OBIDI_WINDOW") == "browser":
        last_errors.append("OBIDI_WINDOW=browser is set, so browser mode was asked for")
        return None
    fns = {"gtk4-webkit6": _gtk4, "gtk3-webkit2": _gtk3, "chromium-app": _chromium_app}
    for name, label in BACKENDS:
        try:
            if fns[name](url):
                return name
            last_errors.append(f"{label}: none installed")
        except Exception as exc:  # noqa: BLE001  missing library/typelib, no display, ...: try the next one
            log.debug("window backend %s failed: %s", name, exc)
            why = _describe(exc)
            seen = [e.split(": ", 1)[1] for e in last_errors if ": " in e]
            last_errors.append(f"{label}: " + ("same error" if why in seen else why))
    return None


def install_hint() -> str:
    if os.environ.get("FLATPAK_ID"):
        return "Update the GNOME runtime: flatpak update"
    if sys.platform.startswith("linux"):
        if Path("/etc/fedora-release").exists():
            return "sudo dnf install python3-gobject gtk4 webkitgtk6.0"
        if shutil.which("apt"):
            return "sudo apt install python3-gi gir1.2-gtk-4.0 gir1.2-webkit-6.0"
        return "install PyGObject, GTK 4 and WebKitGTK 6.0 from your distro"
    return "install Microsoft Edge or Google Chrome"


def diagnose() -> list[tuple[str, bool, str]]:
    """(check, ok, detail) rows explaining which window backends can work here."""
    rows: list[tuple[str, bool, str]] = [("Python", True, sys.executable + " " + sys.version.split()[0])]
    if sys.platform.startswith("linux"):
        disp = os.environ.get("WAYLAND_DISPLAY") or os.environ.get("DISPLAY")
        rows.append(("Display", bool(disp), disp or "no WAYLAND_DISPLAY or DISPLAY: start it from your desktop session"))
    try:
        import gi

        rows.append(("PyGObject", True, getattr(gi, "__version__", "?")))
        repo = gi.Repository.get_default()
        for ns, ver in (("Gtk", "4.0"), ("WebKit", "6.0"), ("Gtk", "3.0"), ("WebKit2", "4.1")):
            ok = ver in repo.enumerate_versions(ns)
            rows.append((f"{ns} {ver}", ok, "found" if ok else "not installed"))
    except ImportError as exc:
        rows.append(("PyGObject", False, _describe(exc)))
    cands = _chromium_candidates()
    rows.append(("Chromium-type browser", bool(cands), ", ".join(cands) or "none (Firefox has no app mode)"))
    if os.environ.get("OBIDI_WINDOW") == "browser":
        rows.append(("OBIDI_WINDOW", False, "set to 'browser', which forces browser mode"))
    return rows
