"""Civic-style digital instrument cluster for the terminal.

Two dial gauges drawn with braille dots (tach left with the red 6.5-8k band,
speedometer right), a big digital mph readout in the middle, info panels in
the dials, and a bottom status strip - on a navy background with a purple glow
behind each dial, like the 11th-gen Civic's 10.2" display.

Everything shown is real data from the car (or the simulator). Nothing is faked:
values the car doesn't report show as "--".
"""

from __future__ import annotations

import math
import time
from datetime import datetime

from rich.console import Group
from rich.style import Style
from rich.table import Table
from rich.text import Text

from .pids import name_of, unit_of  # noqa: F401

# ---------------------------------------------------------------- palette

BG_EDGE = (6, 8, 26)
BG_GLOW = (58, 44, 122)
WHITE = (238, 240, 255)
DIM = (110, 118, 172)
FAINT = (64, 70, 120)
RED = (235, 52, 52)
AMBER = (255, 176, 46)
GREEN = (90, 220, 140)

GAUGE_W, CENTER_W, ROWS = 32, 20, 15  # cells
MIN_WIDTH = GAUGE_W * 2 + CENTER_W + 4

_style_cache: dict[tuple, Style] = {}


def _style(fg, bg, bold=False) -> Style:
    key = (fg, bg, bold)
    s = _style_cache.get(key)
    if s is None:
        s = Style(
            color=f"rgb({fg[0]},{fg[1]},{fg[2]})" if fg else None,
            bgcolor=f"rgb({bg[0]},{bg[1]},{bg[2]})",
            bold=bold,
        )
        _style_cache[key] = s
    return s


def _lerp(a, b, t):
    t = max(0.0, min(1.0, t))
    return tuple(round(a[i] + (b[i] - a[i]) * t) for i in range(3))


# ---------------------------------------------------------------- canvas


_BRAILLE = ((0x01, 0x08), (0x02, 0x10), (0x04, 0x20), (0x40, 0x80))  # [row][col]


class Canvas:
    """Character grid with braille sub-pixels, per-cell colors and a glow background."""

    def __init__(self, cols: int, rows: int, glow_at: tuple[float, float] | None, glow_r: float):
        self.cols, self.rows = cols, rows
        self.bits = [[0] * cols for _ in range(rows)]
        self.color = [[None] * cols for _ in range(rows)]
        self.prio = [[0] * cols for _ in range(rows)]
        self.text = [[None] * cols for _ in range(rows)]  # (char, color, bold)
        self.bg = [[BG_EDGE] * cols for _ in range(rows)]
        if glow_at:
            gx, gy = glow_at  # in cells
            for r in range(rows):
                for c in range(cols):
                    d = math.hypot((c - gx) / glow_r, (r - gy) * 2 / glow_r)
                    self.bg[r][c] = _lerp(BG_GLOW, BG_EDGE, d ** 1.4)

    def dot(self, x: float, y: float, color, prio: int = 1) -> None:
        xi, yi = int(round(x)), int(round(y))
        c, r = xi // 2, yi // 4
        if not (0 <= c < self.cols and 0 <= r < self.rows) or xi < 0 or yi < 0:
            return
        self.bits[r][c] |= _BRAILLE[yi % 4][xi % 2]
        if prio >= self.prio[r][c]:
            self.color[r][c], self.prio[r][c] = color, prio

    def line(self, x0, y0, x1, y1, color, prio=2) -> None:
        n = int(max(abs(x1 - x0), abs(y1 - y0))) + 1
        for i in range(n + 1):
            t = i / n
            self.dot(x0 + (x1 - x0) * t, y0 + (y1 - y0) * t, color, prio)

    def put(self, col: int, row: int, s: str, color=WHITE, bold=False, center=False) -> None:
        if center:
            col -= len(s) // 2
        for i, ch in enumerate(s):
            c = col + i
            if 0 <= c < self.cols and 0 <= row < self.rows:
                self.text[row][c] = (ch, color, bold)

    def lines(self) -> list[Text]:
        out = []
        for r in range(self.rows):
            t = Text()
            for c in range(self.cols):
                bg = self.bg[r][c]
                if self.text[r][c]:
                    ch, fg, bold = self.text[r][c]
                    t.append(ch, _style(fg, bg, bold))
                elif self.bits[r][c]:
                    t.append(chr(0x2800 + self.bits[r][c]), _style(self.color[r][c], bg))
                else:
                    t.append(" ", _style(None, bg))
            out.append(t)
        return out


# ---------------------------------------------------------------- dials

START, SWEEP = math.radians(225), math.radians(270)  # 7:30 clockwise to 4:30


def _angle(frac: float) -> float:
    return START - SWEEP * max(0.0, min(1.0, frac))


def _dial(
    value: float | None,
    vmax: float,
    major: float,
    minor: float,
    label_fmt,
    red_from: float | None,
    glow_side: str,
) -> Canvas:
    cv = Canvas(GAUGE_W, ROWS, glow_at=(GAUGE_W / 2, ROWS / 2 - 0.5), glow_r=GAUGE_W * 0.62)
    cx, cy = GAUGE_W, ROWS * 2 - 1  # center in dots (cols*2 wide, rows*4 tall)
    R = min(GAUGE_W - 3, ROWS * 2 - 3)

    # track arc + redline band
    steps = 360
    for i in range(steps + 1):
        f = i / steps
        a = _angle(f)
        v = f * vmax
        in_red = red_from is not None and v >= red_from
        for dr in ((-1, 0, 1) if in_red else (0,)):
            cv.dot(cx + (R + dr) * math.cos(a), cy - (R + dr) * math.sin(a), RED if in_red else FAINT, 3 if in_red else 1)

    # ticks and numbers
    v = 0.0
    while v <= vmax + 1e-9:
        a = _angle(v / vmax)
        is_major = abs(v / major - round(v / major)) < 1e-6
        inner = R - (4 if is_major else 2)
        col = RED if red_from is not None and v >= red_from else (WHITE if is_major else DIM)
        cv.line(cx + inner * math.cos(a), cy - inner * math.sin(a), cx + R * math.cos(a), cy - R * math.sin(a), col, 4)
        if is_major:
            lr = R - 8
            lc = (cx + lr * math.cos(a)) / 2
            lrow = (cy - lr * math.sin(a)) / 4
            lab = label_fmt(v)
            cv.put(int(round(lc)), int(round(lrow - 0.4)), lab, col if col != DIM else WHITE, bold=True, center=True)
        v += minor

    # needle
    if value is not None:
        a = _angle(value / vmax)
        hot = red_from is not None and value >= red_from
        ncol = RED if hot else WHITE
        r0, r1 = R * 0.30, R - 2
        cv.line(cx + r0 * math.cos(a), cy - r0 * math.sin(a), cx + r1 * math.cos(a), cy - r1 * math.sin(a), ncol, 9)
        # second strand for a thicker needle
        cv.line(cx + r0 * math.cos(a) + 1, cy - r0 * math.sin(a), cx + r1 * math.cos(a) + 1, cy - r1 * math.sin(a), ncol, 9)
    return cv


# ---------------------------------------------------------------- big digits

_FONT = {  # 3x5
    "0": ["###", "#.#", "#.#", "#.#", "###"],
    "1": [".#.", "##.", ".#.", ".#.", "###"],
    "2": ["###", "..#", "###", "#..", "###"],
    "3": ["###", "..#", ".##", "..#", "###"],
    "4": ["#.#", "#.#", "###", "..#", "..#"],
    "5": ["###", "#..", "###", "..#", "###"],
    "6": ["###", "#..", "###", "#.#", "###"],
    "7": ["###", "..#", ".#.", ".#.", ".#."],
    "8": ["###", "#.#", "###", "#.#", "###"],
    "9": ["###", "#.#", "###", "..#", "###"],
    "-": ["...", "...", "###", "...", "..."],
}


def _big(s: str) -> list[str]:
    """3 terminal rows of half-block characters."""
    rows5 = ["", "", "", "", ""]
    for i, ch in enumerate(s):
        g = _FONT.get(ch, _FONT["-"])
        for r in range(5):
            rows5[r] += g[r] + ("." if i < len(s) - 1 else "")
    rows5.append("." * len(rows5[0]))
    out = []
    for r in range(0, 6, 2):
        top, bot = rows5[r], rows5[r + 1]
        out.append("".join(
            "█" if a == "#" and b == "#" else "▀" if a == "#" else "▄" if b == "#" else " "
            for a, b in zip(top, bot)
        ))
    return out


# ---------------------------------------------------------------- composition


def _fmt(v, digits=0, signed=False):
    if v is None:
        return "--"
    return f"{v:+.{digits}f}" if signed else f"{v:.{digits}f}"


def _center_panel(values: dict, meta: dict) -> Canvas:
    cv = Canvas(CENTER_W, ROWS, glow_at=None, glow_r=1)
    mph = values.get("speed_mph")
    digits = "--" if mph is None else str(int(round(mph)))
    big = _big(digits)
    w = len(big[0])
    start = (CENTER_W - w - 4) // 2
    for i, row in enumerate(big):
        cv.put(start, 1 + i, row, WHITE, bold=True)
    cv.put(start + w + 1, 3, "mph", WHITE, bold=True)

    boost = values.get("boost_psi")
    if boost is None:
        cv.put(CENTER_W // 2, 6, "BOOST --", DIM, center=True)
    else:
        label = "BOOST" if boost > 0 else "VAC"
        cv.put(CENTER_W // 2, 6, f"{label} {boost:+.1f} psi", GREEN if boost > 0 else DIM, bold=True, center=True)
        # bar: -14.7 .. +22 psi
        bar_w = CENTER_W - 4
        frac = (boost + 14.7) / (22 + 14.7)
        filled = int(round(bar_w * max(0, min(1, frac))))
        zero = int(round(bar_w * 14.7 / 36.7))
        for i in range(bar_w):
            ch = "━"
            col = (GREEN if i >= zero else DIM) if i < filled else FAINT
            if i == zero:
                ch, col = "┃", WHITE
            cv.put(2 + i, 7, ch, col)

    # little car, like the cluster's center graphic
    car = (205, 210, 235)
    cv.put(CENTER_W // 2, 9, "▗▛▀▀▜▖", car, center=True)
    cv.put(CENTER_W // 2, 10, "▐▙▄▄▟▌", car, center=True)
    cv.put(CENTER_W // 2, 11, "▝▘  ▝▘", car, center=True)

    mode = "DEMO" if meta.get("mock") else "LIVE"
    cv.put(CENTER_W // 2, ROWS - 2, mode, WHITE, bold=True, center=True)
    return cv


def render_cluster(values: dict, meta: dict) -> Group:
    rpm = values.get("rpm")
    tach = _dial(None if rpm is None else rpm / 1000, 8, 1, 0.5, lambda v: f"{int(v)}", 6.5, "left")
    speedo = _dial(values.get("speed_mph"), 160, 20, 10, lambda v: f"{int(v)}", None, "right")

    # tach info panel (where the cluster shows media/clock)
    mid = GAUGE_W // 2
    tach.put(mid, 6, f"STFT {_fmt(values.get('stft_pct'), 1, True)}%", WHITE, center=True)
    tach.put(mid, 7, f"LTFT {_fmt(values.get('ltft_pct'), 1, True)}%", WHITE, center=True)
    tach.put(mid, 9, f"Timing {_fmt(values.get('timing_deg'))}°", DIM, center=True)
    tach.put(mid, 11, datetime.now().strftime("%-I:%M") if hasattr(time, "tzset") else datetime.now().strftime("%I:%M"),
             WHITE, bold=True, center=True)
    tach.put(2, ROWS - 2, "x1000", DIM)
    tach.put(2, ROWS - 1, "r/min", DIM)

    # speedo info panel (where the cluster shows trip info)
    ect = values.get("ect_f", values.get("coolant_f"))
    ect_col = RED if ect is not None and ect > 225 else WHITE
    speedo.put(mid, 6, f"Coolant {_fmt(ect)}°F", ect_col, center=True)
    speedo.put(mid, 7, f"Intake {_fmt(values.get('iat1_f'))}°F", WHITE, center=True)
    speedo.put(mid, 9, f"Battery {_fmt(values.get('module_v'), 1)}V", WHITE, center=True)
    elapsed = int(time.time() - meta.get("started", time.time()))
    speedo.put(mid, 11, f"{elapsed // 3600}h{elapsed % 3600 // 60:02d}m", DIM, center=True)
    speedo.put(GAUGE_W - 5, ROWS - 1, "mph", DIM)

    left, center, right = tach.lines(), _center_panel(values, meta).lines(), speedo.lines()
    bg = _style(None, BG_EDGE)
    rows = [Text(" ", bg).append_text(left[i]).append_text(center[i]).append_text(right[i]).append(" ", bg)
            for i in range(ROWS)]

    # bottom strip: outside-ish temp | rec | engine runtime (odometer spot)
    width = GAUGE_W * 2 + CENTER_W + 2
    iat = values.get("iat1_f", values.get("iat_std_f"))
    left_s = f"  {_fmt(iat)}°F"
    rec = "● REC" if meta.get("logging") else ""
    runtime = values.get("runtime_s")
    rt = "--:--:--" if runtime is None else f"{int(runtime)//3600:02d}:{int(runtime)%3600//60:02d}:{int(runtime)%60:02d}"
    right_s = f"RUN {rt}  "
    gap = width - len(left_s) - len(right_s)
    strip = Text(left_s, _style(WHITE, BG_EDGE, True))
    strip.append(rec.center(gap), _style(RED, BG_EDGE, True))
    strip.append(right_s, _style(WHITE, BG_EDGE))
    rows.append(strip)
    rows.append(Text(" " * width, bg))
    return Group(*rows)


SHORT_NAMES = {
    "load_pct": "Engine load", "abs_load_pct": "Absolute load", "throttle_pct": "Throttle",
    "pedal_pct": "Pedal", "map_kpa": "Manifold pressure", "baro_kpa": "Barometric",
    "maf_gs": "Mass air flow", "rail_psi": "Fuel rail (DI)", "lambda_cmd": "Lambda commanded",
    "o2_lambda": "Lambda actual (O2)", "fuel_level_pct": "Fuel level", "cat_temp_f": "Catalyst temp",
    "iat_std_f": "Intake air (std)", "iat2_f": "Intake air #2 ?", "iat3_f": "Intake air #3 ?",
    "knock_control": "Knock control ?",
}


def render_readings(values: dict, skip: set[str]) -> Table:
    """The remaining readings, styled to match the cluster. '?' = unconfirmed on 11th gen."""
    width = GAUGE_W * 2 + CENTER_W + 2
    t = Table(
        show_header=False,
        box=None,
        width=width,
        padding=(0, 1),
        style=_style(WHITE, BG_EDGE),
    )
    for _ in range(2):
        t.add_column(style=_style(DIM, BG_EDGE), no_wrap=True, overflow="ellipsis", ratio=3)
        t.add_column(justify="right", style=_style(WHITE, BG_EDGE, True), no_wrap=True, ratio=1)
        t.add_column(style=_style(DIM, BG_EDGE), no_wrap=True, ratio=1)
    items = [(k, v) for k, v in values.items() if k not in skip]
    half = (len(items) + 1) // 2

    def cell(k, v):
        if v is None:
            shown = "--"
        elif abs(v) >= 100:
            shown = f"{v:,.0f}"
        else:
            shown = f"{v:.2f}".rstrip("0").rstrip(".")
        return "  " + SHORT_NAMES.get(k, name_of(k)), shown, unit_of(k)

    for i in range(half):
        a = cell(*items[i])
        b = cell(*items[i + half]) if i + half < len(items) else ("", "", "")
        t.add_row(*a, *b)
    return t


#: readings already shown in the cluster itself
IN_CLUSTER = {
    "rpm", "speed_mph", "boost_psi", "stft_pct", "ltft_pct", "timing_deg",
    "ect_f", "coolant_f", "iat1_f", "module_v", "runtime_s",
}


def render_dashboard(values: dict, meta: dict, rate: float):
    width = GAUGE_W * 2 + CENTER_W + 2
    info = f"  {rate:.1f} updates/s  ·  ? = unconfirmed on 11th gen  ·  Ctrl+C to quit"
    footer = Text(info.ljust(width), _style(DIM, BG_EDGE))
    spacer = Text(" " * width, _style(None, BG_EDGE))
    return Group(render_cluster(values, meta), render_readings(values, IN_CLUSTER), spacer, footer)
