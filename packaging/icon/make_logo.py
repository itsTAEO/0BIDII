#!/usr/bin/env python3
"""Draw the 0bidii logo: the outer frame of an OBD-II plug, flipped upside down
(narrow at the top, wide at the bottom), with the name 0BIDII filling it.
Everything flat white on transparent.

    python3 packaging/icon/make_logo.py  ->  packaging/icon/0bidii.svg (square app icon)
                                             packaging/icon/0bidii-wordmark.svg (cropped, for the UI)

Letters are converted to vector paths (DejaVu Sans Bold, a free font), so the
icon looks the same everywhere with no fonts installed.
"""
from pathlib import Path

from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont

import os
FONT = os.environ.get("LOGO_FONT", "/usr/share/fonts/truetype/dejavu/DejaVuSansCondensed-Bold.ttf")
OUT = Path(os.environ.get("LOGO_OUT", Path(__file__).with_name("0bidii.svg")))
WHITE = "#ffffff"
TEXT = "0BIDII"

# Frame: the J1962 shell outline, flipped (narrow top, wide bottom)
# Real J1962 shells are roughly twice as wide as tall, which also suits the word.
TOP_Y, BOT_Y = 62, 194
TOP_L, TOP_R = 40, 216      # narrow edge
BOT_L, BOT_R = 8, 248       # wide edge
STROKE, R = 13, 22          # line weight, corner rounding
GAP = 9                     # breathing room between frame and letters

font = TTFont(FONT)
cmap, glyphs = font.getBestCmap(), font.getGlyphSet()
hmtx = font["hmtx"]


def frame_path() -> str:
    """Rounded inverted trapezoid."""
    def lerp(a, b, t):
        return (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t)
    tl, tr, br, bl = (TOP_L, TOP_Y), (TOP_R, TOP_Y), (BOT_R, BOT_Y), (BOT_L, BOT_Y)
    pts = [tl, tr, br, bl]
    d = []
    for i, p in enumerate(pts):
        prev, nxt = pts[i - 1], pts[(i + 1) % 4]
        # pull back from the corner along both edges, then curve through it
        def back(a, b):
            length = ((b[0] - a[0]) ** 2 + (b[1] - a[1]) ** 2) ** 0.5
            return lerp(a, b, min(0.45, R / length))
        a, b = back(p, prev), back(p, nxt)
        d.append(("M" if i == 0 else "L") + f" {a[0]:.1f} {a[1]:.1f} Q {p[0]} {p[1]} {b[0]:.1f} {b[1]:.1f}")
    return " ".join(d) + " Z"


def inner_x_limits(y: float) -> tuple[float, float]:
    """Usable x range inside the frame at height y (accounts for stroke + gap)."""
    t = (y - TOP_Y) / (BOT_Y - TOP_Y)
    left = TOP_L + (BOT_L - TOP_L) * t
    right = TOP_R + (BOT_R - TOP_R) * t
    pad = STROKE / 2 + GAP
    return left + pad * 1.08, right - pad * 1.08  # slanted walls need a touch more


def word_layout(scale: float, baseline: float, tracking: float):
    """Per-glyph (name, x offset, ink bounds in px) for the word at this scale."""
    out, x = [], 0.0
    for ch in TEXT:
        name = cmap[ord(ch)]
        bp = BoundsPen(glyphs)
        glyphs[name].draw(bp)
        xmin, ymin, xmax, ymax = bp.bounds
        adv = hmtx[name][0]
        out.append((name, x, (x + xmin * scale, baseline - ymax * scale, x + xmax * scale, baseline - ymin * scale)))
        x += adv * scale + tracking
    # centre the ink horizontally
    ink_l, ink_r = out[0][2][0], out[-1][2][2]
    shift = 128 - (ink_l + ink_r) / 2
    return [(n, ox + shift, (b[0] + shift, b[1], b[2] + shift, b[3])) for n, ox, b in out]


def fits(layout) -> bool:
    for _, _, (x0, y0, x1, y1) in layout:
        if y0 < TOP_Y + STROKE / 2 + GAP or y1 > BOT_Y - STROKE / 2 - GAP:
            return False
        for y in (y0, (y0 + y1) / 2, y1):
            lo, hi = inner_x_limits(y)
            if x0 < lo or x1 > hi:
                return False
    return True


def solve():
    """Largest letters that fit, for the given frame."""
    best = None
    for baseline in range(int(TOP_Y + 20), int(BOT_Y), 1):
        lo, hi = 0.005, 0.2
        for _ in range(36):
            mid = (lo + hi) / 2
            if fits(word_layout(mid, baseline, tracking=mid * 40)):
                lo = mid
            else:
                hi = mid
        if best is None or lo > best[0] + 1e-6:
            best = (lo, baseline)
    return best


# Pick the frame height where the letters fill it top to bottom (same wall slant,
# frame centred in the icon), then lay the word out.
SLANT = 0.30  # horizontal inset of each wall per unit of height
choice = None
for h in range(70, 150, 2):
    TOP_Y, BOT_Y = 128 - h / 2, 128 + h / 2
    BOT_L, BOT_R = 8, 248
    TOP_L, TOP_R = BOT_L + SLANT * h, BOT_R - SLANT * h
    sc, bl = solve()
    lay = word_layout(sc, bl, tracking=sc * 40)
    top_ink = min(b[1] for _, _, b in lay)
    slack = top_ink - (TOP_Y + STROKE / 2 + GAP)
    score = sc - 0.0004 * max(0.0, slack)  # big letters, little empty space above them
    if choice is None or score > choice[0]:
        choice = (score, h, sc, bl)
_, h, scale, baseline = choice
TOP_Y, BOT_Y = 128 - h / 2, 128 + h / 2
BOT_L, BOT_R = 8, 248
TOP_L, TOP_R = BOT_L + SLANT * h, BOT_R - SLANT * h
layout = word_layout(scale, baseline, tracking=scale * 40)

paths = []
for name, ox, _ in layout:
    pen = SVGPathPen(glyphs)
    glyphs[name].draw(TransformPen(pen, (scale, 0, 0, -scale, ox, baseline)))
    paths.append(pen.getCommands())

svg = f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="256" height="256">
  <title>0BIDII</title>
  <path d="{frame_path()}" fill="none" stroke="{WHITE}" stroke-width="{STROKE}" stroke-linejoin="round"/>
  <path d="{' '.join(paths)}" fill="{WHITE}"/>
</svg>
'''
OUT.write_text(svg)
# Tightly cropped copy for use inside the app (same drawing, no empty margins)
pad = STROKE / 2 + 2
wide = svg.replace('viewBox="0 0 256 256" width="256" height="256"',
                   f'viewBox="0 {TOP_Y - pad:.1f} 256 {BOT_Y - TOP_Y + 2 * pad:.1f}" '
                   f'width="256" height="{BOT_Y - TOP_Y + 2 * pad:.0f}"')
OUT.with_name(OUT.stem + "-wordmark.svg").write_text(wide)
print(f"wrote {OUT} (frame height {h}, scale {scale:.4f}, baseline {baseline})")
