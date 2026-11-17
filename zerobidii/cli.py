"""0bidii command line: live gauges, logging, codes, discovery, Claude setup."""

from __future__ import annotations

import argparse
import json
import os
import platform
import shutil
import sys
import time
from pathlib import Path

from .elm327 import AdapterError, SafetyBlock, list_serial_ports
from .pids import DEFAULT_KEYS, DERIVED, name_of, unit_of
from . import session as session_mod
from .session import Session, summarize_log

try:
    from rich.console import Console
    from rich.live import Live
    from rich.table import Table

    console = Console()
except ImportError:  # pragma: no cover
    console = None


def say(msg: str = "") -> None:
    if console:
        console.print(msg)
    else:
        import re

        print(re.sub(r"\[/?(?:green|red|yellow|bold|dim)?\]", "", msg))


def _connect(args) -> Session:
    s = Session()
    say("[dim]Connecting...[/dim]" if console else "Connecting...")
    info = s.connect(port=args.port, mock=args.mock)
    say(f"Connected: {info['adapter']} on {info['port']}  ·  protocol {info['protocol']}  ·  VIN {info['vin']}")
    return s


# ------------------------------------------------------------------ commands


def cmd_ports(args) -> None:
    ports = list_serial_ports()
    if not ports:
        say("No serial ports found. Pair the Veepeak in your Bluetooth settings first.")
        return
    for p in ports:
        flag = "  <- probably the adapter" if p["likely_obd_adapter"] else ""
        say(f"{p['device']:<32} {p['description'] or ''}{flag}")


def cmd_info(args) -> None:
    s = _connect(args)
    info = s.info()
    say(json.dumps(info, indent=2))
    s.disconnect()


def _gauge_table(values: dict, rate: float) -> "Table":
    t = Table(title=f"Civic Si live  ·  {rate:.1f} updates/s  ·  Ctrl+C to quit", expand=False)
    t.add_column("Reading")
    t.add_column("Value", justify="right")
    t.add_column("Unit")
    for k, v in values.items():
        shown = "—" if v is None else (f"{v:,.0f}" if abs(v) >= 100 else f"{v:.2f}".rstrip("0").rstrip("."))
        style = ""
        if k == "boost_psi" and v is not None and v > 0:
            style = "bold green"
        if k in ("ect_f", "coolant_f") and v is not None and v > 225:
            style = "bold red"
        t.add_row(name_of(k), f"[{style}]{shown}[/{style}]" if style else shown, unit_of(k))
    return t


def cmd_dash(args) -> None:
    from .cluster import MIN_WIDTH, render_dashboard

    s = _connect(args)
    keys = args.keys.split(",") if args.keys else None
    if keys is None:
        keys = [k for k in DEFAULT_KEYS + ["runtime_s"] + list(DERIVED)]
    meta = {"mock": s.mock, "started": time.time(), "logging": False}
    if args.log:
        st = s.start_logging(args.interval, keys, args.label)
        meta["logging"] = True
        say(f"Also logging to {st['file']}")
    try:
        if console:
            with Live(console=console, refresh_per_second=8, screen=not args.classic) as live:
                last = time.monotonic()
                while True:
                    values = s.read(keys)
                    now = time.monotonic()
                    rate = 1 / max(1e-3, now - last)
                    last = now
                    if args.classic or console.width < MIN_WIDTH:
                        live.update(_gauge_table(values, rate))
                    else:
                        live.update(render_dashboard(values, meta, rate))
                    time.sleep(max(0.0, args.interval - 0.05))
        else:  # plain fallback
            while True:
                print(s.read(keys))
                time.sleep(args.interval)
    except KeyboardInterrupt:
        pass
    finally:
        st = s.stop_logging()
        if st:
            say(f"Saved {st['rows']} rows to {st['file']}")
        s.disconnect()


def cmd_gauge(args) -> None:
    import webbrowser

    from .webdash import find_running, serve

    running = find_running(args.http_port)
    if running:  # already open (e.g. launched twice from the app menu): just show it
        say(f"0BIDII is already running at {running}")
        if not args.no_browser:
            webbrowser.open(running)
        return

    s = Session()
    server, poller, url, link = serve(
        s,
        http_port=args.http_port,
        open_browser=not args.no_browser,
        connect_port=args.port,
        connect_mock=args.mock,
        auto_connect=not args.no_auto_connect,
        exit_when_idle=args.exit_when_idle,
    )
    say(f"0BIDII dashboard: {url}  (Ctrl+C to stop)")
    try:
        server.serve_forever(poll_interval=0.5)
    except KeyboardInterrupt:
        pass
    finally:
        poller.halt.set()
        server.server_close()
        st = s.stop_logging()
        if st:
            say(f"Saved {st['rows']} rows to {st['file']}")
        s.disconnect()


def cmd_app(args) -> None:
    """The 0BIDII app window (the default when you just run `0bidii`)."""
    import threading
    import webbrowser

    from . import webdash
    from .appwindow import install_hint, last_errors, open_window
    from .webdash import find_running, serve

    running = find_running(args.http_port)
    if running:  # already open: show it (GTK hands this to the existing window)
        if not open_window(running):
            webbrowser.open(running)
        return

    s = Session()
    server, poller, url, link = serve(
        s,
        http_port=args.http_port,
        open_browser=False,
        connect_port=args.port,
        connect_mock=args.mock,
        auto_connect=not args.no_auto_connect,
        exit_when_idle=True,
    )
    threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.5}, daemon=True).start()
    (session_mod.DATA_DIR / "window.log").unlink(missing_ok=True)  # only keep the reason from the latest launch
    try:
        backend = open_window(url)
        if backend is None:
            reasons = "; ".join(last_errors) or "no window backend available"
            webdash.WINDOW_NOTE = (f"Opened in the browser because the 0BIDII window couldn't start ({reasons}). "
                                   f"Fix: {install_hint()}. Details: run 0bidii doctor")
            say(f"[yellow]The 0BIDII window couldn't start, so it opened in your browser: {url}[/]")
            for r in last_errors:
                say(f"  - {r}")
            say(f"Fix: {install_hint()}   (details: 0bidii doctor)")
            try:
                (session_mod.DATA_DIR / "window.log").write_text(webdash.WINDOW_NOTE + "\n")
            except OSError:
                pass
            webbrowser.open(url)
            poller.halt.wait()  # until the tab has been closed for a while, or Ctrl+C
    except KeyboardInterrupt:
        pass
    finally:
        poller.halt.set()
        server.shutdown()
        server.server_close()
        st = s.stop_logging()
        if st:
            say(f"Saved {st['rows']} rows to {st['file']}")
        s.disconnect()


def cmd_doctor(args) -> None:
    """Explain whether the app window can open here, and what to install if not."""
    from . import __version__
    from .appwindow import available_backends, diagnose, install_hint
    from .webdash import find_running

    say(f"0BIDII {__version__}" + (f"  (Flatpak {os.environ['FLATPAK_ID']})" if os.environ.get("FLATPAK_ID") else ""))
    for check, ok, detail in diagnose():
        say(f"  {'[green]OK[/]  ' if ok else '[red]NO[/]  '} {check:<22} {detail}")
    backends = available_backends()
    say("")
    if backends:
        say(f"App window: will use {backends[0]}.")
    else:
        say(f"[yellow]App window: not available, so 0BIDII will open in the browser.[/] Fix: {install_hint()}")
    running = find_running(8088)
    if running:
        say(f"A 0BIDII dash is already running at {running}; launching again reuses it.")
    log = session_mod.DATA_DIR / "window.log"
    if log.exists():
        say(f"Last fallback reason ({log}):\n  {log.read_text().strip()}")


def cmd_vin(args) -> None:
    from .vin import decode

    v = decode(args.vin)
    if not v or not v["valid"]:
        say(f"{args.vin!r} isn't a standard 17-character VIN (letters I, O and Q are never used).")
        return
    say(f"{v['vin']}")
    say(f"  Make        {v['make'] or 'not in the database'}" + (f"  ({v['maker']})" if v["maker"] else ""))
    say(f"  Model year  {v['year'] or 'unknown'}")
    say(f"  Built in    {v['country'] or 'unknown'}   (WMI {v['wmi']}, plant code {v['plant_code']})")
    say(f"  Check digit {'OK' if v['check_digit_ok'] else 'does not match (normal outside North America)'}")


def cmd_logos(args) -> None:
    from .vin import MAKES
    from .webdash import LOGO_TYPES, brand_logo_path, logos_dir

    folder = logos_dir()
    if args.create:
        folder.mkdir(parents=True, exist_ok=True)
    say(f"Logo folder: {folder}{'' if folder.exists() else '  (not created yet; run with --create)'}")
    say("Save a logo with a transparent background as <name>" + "/".join(LOGO_TYPES) +
        ". When 0BIDII detects that make from the VIN, it shows the logo in the middle of the dash, "
        "recolored to match the theme.\n")
    for slug, name in MAKES.items():
        found = brand_logo_path(slug)
        mark = f"found: {found[0].name}" if found else "-"
        say(f"  {name:<15} {slug + '.svg':<20} {mark}")


def cmd_log(args) -> None:
    s = _connect(args)
    keys = args.keys.split(",") if args.keys else None
    st = s.start_logging(args.interval, keys, args.label)
    say(f"Logging to {st['file']}  ({'until Ctrl+C' if not args.seconds else f'{args.seconds}s'})")
    try:
        end = time.monotonic() + args.seconds if args.seconds else None
        while end is None or time.monotonic() < end:
            time.sleep(1)
            cur = s.logging_status()
            print(f"\r  {cur['rows']} rows · {cur['seconds']:.0f}s · errors {cur['errors']}   ", end="", flush=True)
            if not cur["logging"]:
                break
    except KeyboardInterrupt:
        pass
    print()
    st = s.stop_logging()
    s.disconnect()
    say(f"Saved {st['rows']} rows to {st['file']}")
    _print_summary(st["file"])


def _print_summary(path) -> None:
    try:
        summ = summarize_log(path)
    except FileNotFoundError as exc:
        say(str(exc))
        return
    say(f"\n{summ['rows']} rows · {summ['duration_s']:.0f}s · peak boost {summ['peak_boost_psi']} psi")
    for f in summ["flags"]:
        say(f"  • {f}")


def cmd_summary(args) -> None:
    _print_summary(args.file)


def cmd_codes(args) -> None:
    s = _connect(args)
    codes = s.trouble_codes()
    s.disconnect()
    for label in ("stored", "pending", "permanent"):
        items = codes[label]
        say(f"{label.title():<10} {', '.join(c['code'] + ' (' + c['module'] + ')' for c in items) or 'none'}")
    say(codes["mil_note"])


# ---------------------------------------------------------------- service (writes)


def _service_session(args):
    from . import service

    s = _connect(args)
    if args.mock and getattr(args, "demo_engine_off", False):
        s.set_demo_engine(True)
    say("Safety checks (read from the car just now):")
    for c in service.preflight(s):
        say(f"  {'[green]OK[/]' if c.ok else '[red]NO[/]'}  {c.name:<26} {c.detail}")
    return s, service


def _ask(word: str, given: str | None) -> str:
    if given is not None:
        return given
    if not sys.stdin.isatty():
        return ""
    try:
        return input(f"Type {word} to go ahead, anything else cancels: ")
    except EOFError:
        return ""


def _show_replies(res: dict) -> None:
    for r in res["replies"]:
        say(f"  {r['module']:<5} {r['hex']:<24} {'OK' if r['ok'] else r.get('error', 'refused')}")
    if not res["replies"]:
        say("  (no module answered)")


def _run_service(fn) -> None:
    from .service import ServiceRefused

    try:
        fn()
    except ServiceRefused as exc:
        say(f"[red]Not done:[/] {exc}")
        raise SystemExit(2) from None


def cmd_clear_codes(args) -> None:
    s, service = _service_session(args)
    say(f"\n{service.CLEAR_WARNING}\n")

    def go():
        res = service.clear_codes(s, _ask("CLEAR", args.confirm))
        _show_replies(res)
        after = res.get("codes_after") or {}
        say(f"Stored codes now: {', '.join(c['code'] for c in after.get('stored', [])) or 'none'}")
        say(f"Backup of what was there before: {res['backup']}")

    try:
        _run_service(go)
    finally:
        s.disconnect()


def cmd_reset_module(args) -> None:
    s, service = _service_session(args)
    say(f"\n{service.RESET_TYPES[args.kind][1]} of {service.MODULES.get(args.module, 'module ' + args.module)}. "
        "The module restarts; anything it learned since the last drive (like idle trims) may relearn.\n")

    def go():
        res = service.reset_module(s, args.module, args.kind, _ask("RESET", args.confirm))
        _show_replies(res)
        say(res["note"])

    try:
        _run_service(go)
    finally:
        s.disconnect()


def cmd_send(args) -> None:
    from . import service

    ex = service.explain(args.data)
    say(f"{ex['bytes']}  →  {ex['service']} {ex['name']}  ({ex['kind']})")
    if not ex["allowed"]:
        say("[red]Not sent:[/] this app never sends that service.")
        raise SystemExit(2)
    if ex["kind"] == "read":
        s = _connect(args)
        try:
            _run_service(lambda: _show_replies(service.raw_request(s, args.header, args.data, None)))
        finally:
            s.disconnect()
        return
    s, service = _service_session(args)

    def go():
        _show_replies(service.raw_request(s, args.header, args.data, _ask("WRITE", args.confirm)))

    try:
        _run_service(go)
    finally:
        s.disconnect()


def cmd_service_log(args) -> None:
    from .service import history

    rows = history(args.limit)
    if not rows:
        say("No clears, resets or writes yet.")
    for r in rows:
        say(f"{r['time']}  {r['action']:<6} {r.get('result', ''):<8} {r.get('what', '')}"
            + (f"  ({r['why']})" if r.get("why") else "") + ("  (demo car)" if r.get("mock") else ""))


def cmd_discover(args) -> None:
    s = _connect(args)
    say("Discovery run (read-only). Best with the engine warm and idling. This takes ~30-60s...")
    res = s.discover(int(args.start, 16), int(args.end, 16))
    s.disconnect()
    say("\nForum readings:")
    for f in res["forum_readings"]:
        status = "answered" if f["answered"] else "no answer"
        val = "" if f["value"] is None else f" = {f['value']} {f['unit']}"
        conf = "" if f["confirmed_on_11th_gen"] else "  (unconfirmed)"
        say(f"  {f['key']:<15} {f['request']:<8} {status}{val}   raw {f['raw']}{conf}")
    hits = res["mode22_scan"]["answered"]
    say(f"\nMode 22 scan {res['mode22_scan']['range']}: {len(hits)} IDs answered")
    for h in hits[:40]:
        say(f"  {h['did']}: {h['raw']}")
    say(f"\nSaved full report: {res['saved_to']}")


def cmd_mcp(args) -> None:
    if args.mock:
        os.environ["OBIDI_MOCK"] = "1"
    if args.port:
        os.environ["OBIDI_PORT"] = args.port
    from .mcp_server import main

    main()


def _claude_config_path() -> Path:
    system = platform.system()
    if system == "Darwin":
        return Path.home() / "Library/Application Support/Claude/claude_desktop_config.json"
    if system == "Windows":
        return Path(os.environ.get("APPDATA", Path.home())) / "Claude" / "claude_desktop_config.json"
    return Path.home() / ".config/Claude/claude_desktop_config.json"


FLATPAK_ID = os.environ.get("FLATPAK_ID")


def _server_launch(port: str | None, mock: bool) -> dict:
    """How Claude should start the connector, from *outside* any sandbox."""
    extra = []
    if port:
        extra += ["--port", port]
    if mock:
        extra += ["--mock"]
    if FLATPAK_ID:
        return {"command": "flatpak", "args": ["run", "--command=0bidii", FLATPAK_ID, "mcp", *extra]}
    launcher = os.environ.get("OBIDI_LAUNCHER")  # set by packaged wrappers (e.g. the RPM)
    if launcher:
        return {"command": launcher, "args": ["mcp", *extra]}
    return {"command": sys.executable, "args": ["-m", "zerobidii.cli", "mcp", *extra]}


def cmd_claude_setup(args) -> None:
    """Add (or show) the 0bidii entry in Claude Desktop's config."""
    entry = _server_launch(args.port, args.mock)
    path = _claude_config_path()
    snippet = json.dumps({"mcpServers": {"0bidii": entry}}, indent=2)
    code_cmd = "claude mcp add 0bidii -- " + " ".join([entry["command"], *entry["args"]])
    if not args.write:
        say(f"Claude Desktop config file: {path}\nAdd this (or run again with --write):\n")
        print(snippet)
        say("\nUsing Claude Code in a terminal instead? Run this on the host:\n")
        print(code_cmd)
        return
    config = {}
    try:
        if path.exists():
            shutil.copy(path, path.with_suffix(".json.bak"))
            config = json.loads(path.read_text() or "{}")
        servers = config.setdefault("mcpServers", {})
        for old in ("civic-obd", "0bidi"):  # old names
            servers.pop(old, None)
        servers["0bidii"] = entry
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(config, indent=2))
    except json.JSONDecodeError:
        say(f"[red]Couldn't parse {path}. Fix it by hand or move it aside.[/red]")
        return
    except PermissionError:
        say(f"[red]No permission to write {path}.[/red] Paste this in yourself:\n")
        print(snippet)
        return
    say(f"Wrote 0bidii into {path} (backup saved next to it). Fully quit and reopen Claude Desktop.")


# ------------------------------------------------------------------ entry


def default_to_app(raw: list[str]) -> list[str]:
    """Plain `0bidii` (or `0bidii --mock`, `0bidii --port X`) opens the app window."""
    if not raw or (raw[0].startswith("-") and raw[0] not in ("-h", "--help")):
        return ["app", *raw]
    return list(raw)


def main(argv: list[str] | None = None) -> None:
    common = argparse.ArgumentParser(add_help=False)
    common.add_argument("--port", help="Adapter port, e.g. COM5 or /dev/cu.VEEPEAK (auto-detect if omitted)")
    common.add_argument("--mock", action="store_true", help="Use the simulated Civic instead of the car")

    p = argparse.ArgumentParser(prog="0bidii", description="0BIDII: read-only OBD-II tools for the Civic Si.")
    sub = p.add_subparsers(dest="cmd", required=True)

    sub.add_parser("ports", help="List serial ports / find the adapter").set_defaults(fn=cmd_ports)
    sub.add_parser("info", parents=[common], help="VIN, protocol, supported readings").set_defaults(fn=cmd_info)

    d = sub.add_parser("dash", parents=[common], help="Live gauge table")
    d.add_argument("--interval", type=float, default=0.3)
    d.add_argument("--keys", help=f"Comma list. Default: {','.join(DEFAULT_KEYS + list(DERIVED))}")
    d.add_argument("--log", action="store_true", help="Also record to CSV")
    d.add_argument("--label", default="dash")
    d.add_argument("--classic", action="store_true", help="Plain table instead of the Civic cluster look")
    d.set_defaults(fn=cmd_dash)

    ap = sub.add_parser("app", parents=[common], help="Open the 0BIDII app window (default)")
    ap.add_argument("--http-port", type=int, default=8088, help="Local port the window talks to (default 8088)")
    ap.add_argument("--no-auto-connect", action="store_true", help="Don't reconnect to the remembered adapter")
    ap.set_defaults(fn=cmd_app)

    gg = sub.add_parser("gauge", parents=[common], help="Open 0BIDII in a browser tab instead of its own window")
    gg.add_argument("--http-port", type=int, default=8088, help="Local web port (default 8088)")
    gg.add_argument("--no-browser", action="store_true", help="Don't open the browser automatically")
    gg.add_argument("--no-auto-connect", action="store_true", help="Don't reconnect to the remembered adapter")
    gg.add_argument("--exit-when-idle", action="store_true", help="Quit about a minute after the last tab closes")
    gg.set_defaults(fn=cmd_gauge)

    lg = sub.add_parser("log", parents=[common], help="Record a drive to CSV (hands-free)")
    lg.add_argument("--seconds", type=float, default=0, help="Stop after N seconds (default: until Ctrl+C)")
    lg.add_argument("--interval", type=float, default=0.5)
    lg.add_argument("--keys")
    lg.add_argument("--label", default="drive")
    lg.set_defaults(fn=cmd_log)

    svc_common = argparse.ArgumentParser(add_help=False)
    svc_common.add_argument("--confirm", help="The confirmation word, for scripts (CLEAR, RESET or WRITE)")
    svc_common.add_argument("--demo-engine-off", action="store_true", help="With --mock: switch the demo engine off first")
    cc = sub.add_parser("clear-codes", parents=[common, svc_common],
                        help="Clear trouble codes and the check-engine light (engine off, ignition on)")
    cc.set_defaults(fn=cmd_clear_codes)
    rm = sub.add_parser("reset-module", parents=[common, svc_common], help="Restart a module (engine off, ignition on)")
    rm.add_argument("--module", default="ecm", help="ecm, all, or a request header like 18DA10F1")
    rm.add_argument("--kind", default="soft", choices=["soft", "hard", "key"])
    rm.set_defaults(fn=cmd_reset_module)
    sd = sub.add_parser("send", parents=[common, svc_common],
                        help="Expert: send one raw request, e.g. 0bidii send 18DA10F1 '22 F1 90'")
    sd.add_argument("header", help="Module request header, or ecm / functional")
    sd.add_argument("data", help="Hex bytes, service first")
    sd.set_defaults(fn=cmd_send)
    sl = sub.add_parser("service-log", help="Every clear, reset and write, including refused ones")
    sl.add_argument("--limit", type=int, default=30)
    sl.set_defaults(fn=cmd_service_log)

    sub.add_parser("doctor", help="Check why the app window would or wouldn't open").set_defaults(fn=cmd_doctor)

    vn = sub.add_parser("vin", help="Decode a VIN: make, model year, country, check digit")
    vn.add_argument("vin")
    vn.set_defaults(fn=cmd_vin)

    lo = sub.add_parser("logos", help="Where to put make logos, and which makes 0BIDII recognizes")
    lo.add_argument("--create", action="store_true", help="Create the logo folder")
    lo.set_defaults(fn=cmd_logos)

    sm = sub.add_parser("summary", help="Summarize a log (default: latest)")
    sm.add_argument("file", nargs="?")
    sm.set_defaults(fn=cmd_summary)

    sub.add_parser("codes", parents=[common], help="Read trouble codes (never clears)").set_defaults(fn=cmd_codes)

    dc = sub.add_parser("discover", parents=[common], help="Test forum PIDs + scan mode 22 IDs (read-only)")
    dc.add_argument("--start", default="2600", help="First mode 22 ID (hex)")
    dc.add_argument("--end", default="26FF", help="Last mode 22 ID (hex, max 512 per run)")
    dc.set_defaults(fn=cmd_discover)

    m = sub.add_parser("mcp", help="Run the Claude Desktop connector (stdio)")
    m.add_argument("--mock", action="store_true")
    m.add_argument("--port", help="Adapter port the connector should use by default")
    m.set_defaults(fn=cmd_mcp)

    cs = sub.add_parser("claude-setup", help="Hook this app into Claude Desktop")
    cs.add_argument("--port", help="Pin the adapter port in the config")
    cs.add_argument("--mock", action="store_true", help="Configure Claude to use the simulated car")
    cs.add_argument("--write", action="store_true", help="Edit the config file for you (makes a backup)")
    cs.set_defaults(fn=cmd_claude_setup)

    from .link.cli import add_parser as add_link_parser

    add_link_parser(sub, common)

    args = p.parse_args(default_to_app(sys.argv[1:] if argv is None else argv))
    try:
        args.fn(args)
    except (AdapterError, SafetyBlock, OSError, ValueError) as exc:
        say(f"[red]{exc}[/red]" if console else str(exc))
        sys.exit(1)


if __name__ == "__main__":
    main()
