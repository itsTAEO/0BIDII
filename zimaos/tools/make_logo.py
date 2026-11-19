"""0BIDII logo, same recipe as the desktop app's: the outer frame of a J1962 (OBD-II)
shell flipped upside down (narrow top, wide bottom), rounded corners, "0BIDII" in
DejaVu Sans Condensed Bold filling the inside, all flat white. Letters are paths.

To use the original file instead, drop it in as app/web/icons/logo-mark.svg (wordmark)
and logo-icon.svg (square) and rerun with --from-existing to rebuild the PNGs.

    python3 tools/make_logo.py app/web/icons [--from-existing]
"""
import subprocess
import sys
from pathlib import Path

from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont

FONT = "/usr/share/fonts/truetype/dejavu/DejaVuSansCondensed-Bold.ttf"
TEXT = "0BIDII"
out = Path(sys.argv[1])
from_existing = "--from-existing" in sys.argv

# Shell ~2:1 like a real J1962, flipped
TOP_Y, BOT_Y = 20, 196
TOP_L, TOP_R = 70, 362
BOT_L, BOT_R = 20, 412
STROKE, R, GAP = 16, 28, 12
W, H = BOT_R + BOT_L, BOT_Y + TOP_Y


def frame_path():
    def lerp(a, b, t):
        return (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t)
    pts = [(TOP_L, TOP_Y), (TOP_R, TOP_Y), (BOT_R, BOT_Y), (BOT_L, BOT_Y)]
    d = []
    for i, p in enumerate(pts):
        prev, nxt = pts[i - 1], pts[(i + 1) % 4]

        def back(a, b):
            ln = ((b[0] - a[0]) ** 2 + (b[1] - a[1]) ** 2) ** 0.5
            return lerp(a, b, min(0.45, R / ln))
        a, b = back(p, prev), back(p, nxt)
        d.append(("M" if i == 0 else "L") + f" {a[0]:.1f} {a[1]:.1f} Q {p[0]} {p[1]} {b[0]:.1f} {b[1]:.1f}")
    return " ".join(d) + " Z"


def inner(y):
    t = (y - TOP_Y) / (BOT_Y - TOP_Y)
    pad = (STROKE / 2 + GAP) * 1.1
    return TOP_L + (BOT_L - TOP_L) * t + pad, TOP_R + (BOT_R - TOP_R) * t - pad


def word(size, x0, baseline, track=0.01):
    f = TTFont(FONT)
    gs, cmap = f.getGlyphSet(), f.getBestCmap()
    k = size / f["head"].unitsPerEm
    pen, bp, x = SVGPathPen(gs), BoundsPen(gs), 0.0
    for ch in TEXT:
        g = gs[cmap[ord(ch)]]
        for p in (pen, bp):
            g.draw(TransformPen(p, (k, 0, 0, -k, x0 + x, baseline)))
        x += g.width * k + track * size
    return pen.getCommands(), bp.bounds


def best_word():
    # largest size whose ink box fits inside the frame, centred
    cy = (TOP_Y + BOT_Y) / 2 + 4
    lo, hi = 20.0, 200.0
    for _ in range(40):
        size = (lo + hi) / 2
        _, (x1, y1, x2, y2) = word(size, 0, 0)
        top, bot = cy - (y2 - y1) / 2, cy + (y2 - y1) / 2
        l, r = inner(top)  # narrowest point of the text block is its top edge
        fits = (x2 - x1) <= (r - l) and top >= TOP_Y + STROKE / 2 + GAP and bot <= BOT_Y - STROKE / 2 - GAP
        lo, hi = (size, hi) if fits else (lo, size)
    _, (x1, y1, x2, y2) = word(lo, 0, 0)
    d, _ = word(lo, W / 2 - (x1 + x2) / 2, cy - (y1 + y2) / 2)
    return d


def mark_svg():
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}">'
            f'<path d="{frame_path()}" fill="none" stroke="#fff" stroke-width="{STROKE}" stroke-linejoin="round"/>'
            f'<path d="{best_word()}" fill="#fff"/></svg>')


def tile_svg(inner_svg_path, scale=0.82, bg="#0b0b0d"):
    """Square icon: the wordmark centred on a dark tile."""
    src = inner_svg_path.read_text()
    vb = src.split('viewBox="')[1].split('"')[0].split()
    vx, vy, vw, vh = map(float, vb)
    body = src.split(">", 1)[1].rsplit("</svg>", 1)[0]
    S = 512
    k = S * scale / vw
    tx, ty = (S - vw * k) / 2 - vx * k, (S - vh * k) / 2 - vy * k
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {S} {S}"><rect width="{S}" height="{S}" fill="{bg}"/>'
            f'<g transform="translate({tx:.2f} {ty:.2f}) scale({k:.4f})">{body}</g></svg>')


if not from_existing:
    (out / "logo-mark.svg").write_text(mark_svg())
mark = out / "logo-mark.svg"
(out / "logo-bg.svg").write_text(tile_svg(mark, 0.80))
(out / "logo-maskable.svg").write_text(tile_svg(mark, 0.62))
for px in (180, 192, 512):
    subprocess.run(["rsvg-convert", "-w", str(px), "-h", str(px), "-o", str(out / f"icon-{px}.png"),
                    str(out / "logo-bg.svg")], check=True)
subprocess.run(["rsvg-convert", "-w", "512", "-h", "512", "-o", str(out / "icon-maskable-512.png"),
                str(out / "logo-maskable.svg")], check=True)
(out / "logo.svg").unlink(missing_ok=True)
print("ok")
