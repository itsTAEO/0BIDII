"""`0bidii link ...`: the everyday-driver commands."""

from __future__ import annotations

import json
import time

from . import did_hunt
from .monitor import LinkMonitor, apply_calibration, compose
from .reader import SessionReader
from .store import LinkStore


def qr_svg(text: str) -> bytes | None:
    try:
        import qrcode
        import qrcode.image.svg
    except ImportError:
        return None
    q = qrcode.QRCode(border=2, error_correction=qrcode.constants.ERROR_CORRECT_M)
    q.add_data(text)
    q.make(fit=True)
    return q.make_image(image_factory=qrcode.image.svg.SvgPathImage).to_string()


def print_qr(text: str) -> None:
    try:
        import qrcode
    except ImportError:
        return
    q = qrcode.QRCode(border=1)
    q.add_data(text)
    q.make(fit=True)
    q.print_ascii(invert=True)


def _say(msg: str = "") -> None:
    from ..cli import say

    say(msg)


def show_status(st: dict) -> None:
    o = st.get("oil") or {}

    def n(v, unit="", digits=0):
        return "—" if v is None else f"{v:,.{digits}f}{unit}"

    fuel = "—" if st.get("fuel_pct") is None else (
        f"{n(st['fuel_pct'], ' %')}  ·  {n(st.get('fuel_gal'), ' gal', 1)}  ·  ~{n(st.get('range_mi'), ' mi')} range"
        f"  ({n(st.get('mpg'), ' mpg', 1)}{'' if st.get('mpg_learned') else ', EPA until it learns yours'})")
    miles = (n(st.get("odometer_mi"), " mi") + ("  (from the car)" if st.get("odometer_source") == "car" else "  (counted by Link)")
             if st.get("odometer_mi") is not None else "—  (set it once: 0bidii link set-odometer <miles>)")
    oil = (f"{o['pct']} %  ({'Honda' if o.get('source') == 'honda' else 'estimate'})  ·  {o.get('text')}"
           if o.get("pct") is not None else "—  (log your last change: 0bidii link oil-change --odometer <miles>)")
    lights = "—" if st.get("mil_on") is None else (
        f"ON, {st.get('dtc_count')} code(s). See them with: 0bidii codes" if st.get("mil_on") else "off")
    batt = "—" if st.get("battery_v") is None else f"{n(st['battery_v'], ' V', 1)}  ·  {st.get('battery_verdict')}"
    for k, v in (("Fuel", fuel), ("Mileage", miles), ("Oil life", oil), ("Check engine", lights), ("Battery", batt)):
        _say(f"  {k:<13} {v}")


# ------------------------------------------------------------------ commands


def cmd_status(args) -> None:
    from ..cli import _connect

    s = _connect(args)
    mon = LinkMonitor(s, source="terminal")
    try:
        st = mon.refresh()
    finally:
        s.disconnect()
    show_status(st)
    if args.json:
        print(json.dumps(st, indent=2))


def cmd_note(args) -> None:
    """oil-change / dash-oil / set-odometer: change Link's own notes. Never touches the car."""
    store = LinkStore()
    if args.link_cmd == "oil-change":
        ev = {"type": "oil_change", "odometer_mi": args.odometer}
    elif args.link_cmd == "dash-oil":
        ev = {"type": "dash_oil", "pct": args.pct}
    else:
        ev = {"type": "set_odometer", "mi": args.miles}
    apply_calibration(store, ev)
    _say("Saved.")
    show_status(compose(store))


def cmd_key(args) -> None:
    from ..session import save_config
    from .server import link_key

    if args.new:
        save_config(link_key=None)
        _say("Made a new Link key. Phones with the old one need the new link.")
    _say(link_key())


def _serve_banner(srv, key: str, public_url: str | None) -> None:
    from .server import phone_urls

    urls = [f"{public_url.rstrip('/')}/?k={key}"] if public_url else phone_urls(srv, key)
    _say(f"0BIDII Link on port {srv.server_address[1]}. Open this on your iPhone, then Share → Add to Home Screen:")
    for u in urls:
        _say(f"  {u}")
    print_qr(urls[0])
    _say("Ctrl+C to stop.")


def cmd_serve(args) -> None:
    """Headless: read the car and serve Link to phones. The car box runs this."""
    from ..session import Session
    from . import server

    key = server.link_key()
    s = Session()
    mon = LinkMonitor(s, interval=args.interval, sample=True, source="car box" if args.push else "laptop")
    srv = server.start(server.make_handler(key, monitor=mon), args.bind, args.http_port)
    _serve_banner(srv, key, args.public_url)
    mon.start()
    pusher = None
    if args.push:
        pusher = server.Pusher(mon, args.push, args.push_key or key, every=args.interval)
        pusher.start()
        _say(f"Pushing to {args.push} every {args.interval:g} s.")
    try:
        while True:
            if not s.connected:
                try:
                    s.connect(port=args.port, mock=args.mock)
                    _say(f"Connected to the car on {s.port}.")
                    mon.kick.set()
                except Exception as exc:  # noqa: BLE001 - car off / adapter asleep: keep trying
                    _say(f"[dim]Car not answering ({exc}). Trying again in 30 s.[/dim]")
                    time.sleep(30)
                    continue
            time.sleep(5)
            if mon.fails >= 3:  # car switched off or adapter dropped: start over
                _say(f"[dim]Lost the car ({mon.error}). Reconnecting.[/dim]")
                mon.fails = 0
                s.disconnect()
    except KeyboardInterrupt:
        pass
    finally:
        mon.halt.set()
        if pusher:
            pusher.halt.set()
        srv.shutdown()
        s.disconnect()


def cmd_relay(args) -> None:
    """Always-on box (XNAS2): holds the car box's latest status for your phone."""
    from . import server

    key = server.link_key()
    srv = server.start(server.make_handler(key, relay=server.Relay()), args.bind, args.http_port)
    _serve_banner(srv, key, args.public_url)
    _say(f"Car box command:  0bidii link serve --push {args.public_url or 'https://<this-box>'} --push-key {key}")
    try:
        while True:
            time.sleep(3600)
    except KeyboardInterrupt:
        srv.shutdown()


# ------------------------------------------------------------------ hunt


def _snap_file(store: LinkStore, header: str):
    return store.hunt_dir / f"snapshots-{header}.jsonl"


def cmd_hunt(args) -> None:
    from ..cli import _connect

    store = LinkStore()
    header = did_hunt.module_header(args.module)
    if args.hunt_cmd == "rank":
        snaps = _load_snaps(store, header)
        try:
            ranked = did_hunt.rank(snaps)
        except ValueError as exc:
            _say(f"{exc}. You have {len(snaps)} snapshot(s); take another once the dash % has dropped.")
            return
        for i, c in enumerate(ranked, 1):
            _say(f"  #{i:<2} DID {c['did']} byte {c['offset']} ({c['scale']}): {c['values']} vs dash {c['dash']}"
                 f"  error {c['mean_error']}")
        if ranked:
            _say("If #1 has error 0, it's almost certainly Honda's number: 0bidii link hunt use 1")
        (store.hunt_dir / f"rank-{header}.json").write_text(json.dumps(ranked, indent=1))
        return
    if args.hunt_cmd == "use":
        ranked = json.loads((store.hunt_dir / f"rank-{header}.json").read_text())
        c = ranked[args.rank - 1]
        with store.lock:
            store.recipe = {k: c[k] for k in ("header", "did", "offset", "width", "scale")}
            store.save()
        _say(f"Link now reads Honda's oil life from {c['header']} DID {c['did']} byte {c['offset']}.")
        return

    s = _connect(args)
    r = SessionReader(s)
    try:
        if args.hunt_cmd == "sweep":
            _say(f"Reading every data ID from {header}. Read-only. Ignition ON, engine OFF is fine;"
                 f" it stops below {did_hunt.BATTERY_FLOOR_V} V and you can resume. Ctrl+C pauses.")
            t0 = time.monotonic()

            def progress(did, end, n):
                if did % 256 == 0:
                    mins = (time.monotonic() - t0) / 60
                    _say(f"  {did:04X}/{end:04X}  ·  {n} answered  ·  {mins:.0f} min")

            try:
                res = did_hunt.sweep(r, header, store.hunt_dir, int(args.start, 16), int(args.end, 16), progress)
            except KeyboardInterrupt:
                _say("Paused. Run the same command to pick up where it stopped.")
                return
            _say(f"{'Done' if res.finished else 'Stopped: ' + str(res.stopped_reason)}. "
                 f"{len(res.found)} IDs answered. Next: 0bidii link hunt snapshot --module {args.module} --dash <dash %>")
        elif args.hunt_cmd == "snapshot":
            found = did_hunt.load_sweep(store.hunt_dir, header).get("found", {})
            if not found:
                _say(f"Run 0bidii link hunt sweep --module {args.module} first.")
                return
            snap = did_hunt.snapshot(r, header, [int(k, 16) for k in found], args.dash)
            store.hunt_dir.mkdir(parents=True, exist_ok=True)
            with _snap_file(store, header).open("a") as f:
                f.write(json.dumps(snap) + "\n")
            n = len(_load_snaps(store, header))
            _say(f"Snapshot {n} saved at dash {args.dash:g} %. "
                 + ("Now: 0bidii link hunt rank" if n > 1 else "Take another after the dash % drops."))
    finally:
        s.disconnect()


def _load_snaps(store: LinkStore, header: str) -> list[dict]:
    try:
        return [json.loads(l) for l in _snap_file(store, header).read_text().splitlines() if l.strip()]
    except OSError:
        return []


# ------------------------------------------------------------------ parser


def add_parser(sub, common) -> None:
    lk = sub.add_parser("link", help="0BIDII Link: fuel, range, mileage, oil life and lights, on your phone")
    ls = lk.add_subparsers(dest="link_cmd", required=True)

    st = ls.add_parser("status", parents=[common], help="Read fuel, mileage, oil life, lights and battery once")
    st.add_argument("--json", action="store_true")
    st.set_defaults(fn=cmd_status)

    oc = ls.add_parser("oil-change", help="Log an oil change (oil life back to 100 %%)")
    oc.add_argument("--odometer", type=float, help="Miles at the change (default: current)")
    oc.set_defaults(fn=cmd_note)
    do = ls.add_parser("dash-oil", help="Tell Link what oil life %% the dash shows (it learns from this)")
    do.add_argument("pct", type=float)
    do.set_defaults(fn=cmd_note)
    so = ls.add_parser("set-odometer", help="Set the mileage once from the dash, if the car doesn't report it")
    so.add_argument("miles", type=float)
    so.set_defaults(fn=cmd_note)

    ky = ls.add_parser("key", help="Show the Link key phones use (--new makes a fresh one)")
    ky.add_argument("--new", action="store_true")
    ky.set_defaults(fn=cmd_key)

    def server_args(p):
        p.add_argument("--http-port", type=int, default=8099, help="Port phones connect to (default 8099)")
        p.add_argument("--bind", default="0.0.0.0", help="Address to listen on (default: every network)")
        p.add_argument("--public-url", help="Address phones use, e.g. https://xnas2.your-tailnet.ts.net")

    sv = ls.add_parser("serve", parents=[common], help="No window: read the car and serve Link to phones (car box)")
    server_args(sv)
    sv.add_argument("--push", metavar="URL", help="Also send status to a relay, e.g. https://xnas2.your-tailnet.ts.net")
    sv.add_argument("--push-key", help="The relay's Link key (default: this machine's)")
    sv.add_argument("--interval", type=float, default=60, help="Seconds between full reads and pushes (default 60)")
    sv.set_defaults(fn=cmd_serve)

    rl = ls.add_parser("relay", help="Run the always-on relay (XNAS2) the car box reports to")
    server_args(rl)
    rl.set_defaults(fn=cmd_relay)

    hu = ls.add_parser("hunt", help="Find Honda's real oil-life number in the car's modules (read-only)")
    hs = hu.add_subparsers(dest="hunt_cmd", required=True)
    mod = {"default": "meter", "help": "meter (gauge cluster), engine, engine-11bit, or a header like 18DA60F1"}
    a = hs.add_parser("sweep", parents=[common], help="Read every data ID from a module (about an hour)")
    a.add_argument("--module", **mod)
    a.add_argument("--start", default="0000")
    a.add_argument("--end", default="FFFF")
    b = hs.add_parser("snapshot", parents=[common], help="Re-read the IDs that answered, with the dash %% noted")
    b.add_argument("--module", **mod)
    b.add_argument("--dash", type=float, required=True, help="Oil life %% the dash shows right now")
    c = hs.add_parser("rank", help="Find the byte that tracks the dash %% (needs 2+ snapshots)")
    c.add_argument("--module", **mod)
    d = hs.add_parser("use", help="Have Link show Honda's number from a ranked candidate")
    d.add_argument("rank", type=int)
    d.add_argument("--module", **mod)
    for p in (a, b, c, d):
        p.set_defaults(fn=cmd_hunt)
