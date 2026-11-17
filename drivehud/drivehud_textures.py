#!/usr/bin/env python3
"""
DriveHUD v0.6 texture generator, in the 0BIDII design language.

    python3 drivehud_textures.py textures/

Look and feel are copied from the 0BIDII dashboard (zerobidii/web/dash.html):
night-navy panel with a violet glow behind each dial, an open 270° track, a violet
sweep that fills to the value, a short white pointer riding the rim, a thick red
redline band with red numerals, Barlow type, and the same dark/light palettes.

Writes the 15 textures DriveHUD needs, preview PNGs (dark + light), and
layout_lsl.txt: the LAYOUT list for DriveHUD_Display.lsl. Both come from LAYOUT
below, so the art and the script can't drift apart.
"""
import sys, os, math
from PIL import Image, ImageDraw, ImageFont

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = sys.argv[1] if len(sys.argv) > 1 else "textures"
os.makedirs(OUT, exist_ok=True)

# ---------- type: Barlow (OFL, bundled in fonts/), same family 0BIDII asks for ----------
F_SEMI = os.path.join(HERE, "fonts", "Barlow-SemiBold.ttf")
F_BOLD = os.path.join(HERE, "fonts", "Barlow-Bold.ttf")
def font(path, size): return ImageFont.truetype(path, int(round(size)))
CAP = 0.70          # Barlow cap height ≈ 0.70 × font size

# ---------- palettes: copied from dash.html :root (dark) and light theme ----------
def hx(s, a=255): s = s.lstrip("#"); return (int(s[0:2], 16), int(s[2:4], 16), int(s[4:6], 16), a)
THEMES = {
    "dark": dict(edge1=hx("#070a20"), edge2=hx("#020310"), glow1=hx("#2a1f6b"), glow2=hx("#170f42"), glow3=hx("#05071a"),
                 ink=hx("#eef0ff"), dim=hx("#868ec4"), faint=hx("#2a3163"), line=hx("#11173a"),
                 red=hx("#eb3434"), green=hx("#5adc8c"), amber=hx("#ffb02e"), car=hx("#c9cde6"),
                 sweep=hx("#6c5fd6", int(255 * .6)), alpha=232,
                 g_on=hx("#e3e7fa"), g_off=hx("#1d2350"), g_scale=hx("#c4c8e6"), g_red=hx("#f25c22")),
    "light": dict(edge1=hx("#ffffff"), edge2=hx("#f2f3f9"), glow1=hx("#d8d2ff"), glow2=hx("#ebe8ff"), glow3=hx("#ffffff"),
                  ink=hx("#11142b"), dim=hx("#575e8c"), faint=hx("#b9bed9"), line=hx("#e3e6f1"),
                  red=hx("#d42323"), green=hx("#0f9d4c"), amber=hx("#b86e00"), car=hx("#3a4070"),
                  sweep=hx("#6d5df0", int(255 * .55)), alpha=240,
                  g_on=hx("#1d2140"), g_off=hx("#d5d9ea"), g_scale=hx("#50567f"), g_red=hx("#e4501a")),
}
WHITE = (255, 255, 255, 255)
CLEAR = (0, 0, 0, 0)

# ---------- geometry (pixels of the 1024x512 panel; 0BIDII's 1600x620 cluster scaled ~0.7) ----------
PW, PH = 1024, 512
R = 165                                  # dial radius (0BIDII: 236)
LG = (200, 212); RG = (824, 212)         # tach / speedo centers
A0, A1 = -135, 135                       # 270° sweep, 7:30 → 4:30, clockwise from 12
REDLINE = 6.5                            # x1000 rpm, same as 0BIDII
SWEEP_R, SWEEP_W = R - 3, 8.4            # sweep / redline band ring (0BIDII: R-4, 12px)
NEEDLE_HALF = R + 12                     # needle prim half-size
BAR_X0, BAR_X1 = 420, 620                # center bar (coolant)
BAR_Y = (205,)
# Link fuel gauge (link.html #fuel-gauge, viewBox 10 10 155.5 17.6), placed where the car icon was
FG_K, FG_CX, FG_CY = 2.0, 512, 320      # px per Link unit, center of the viewBox on the panel
def fg(x, y): return (FG_CX + (x - 87.75) * FG_K, FG_CY + (y - 18.8) * FG_K)
FG_SEGS = [(50 + 10.5 * i, 20, 9, 5.6) for i in range(10)]          # x, y, w, h in Link units
FG_SEG_X0, FG_SEG_X1 = 50, 153.5
BAR_W = 5.0                              # bar stroke (0BIDII: 8px)
DIVIDER_Y = 458

DIG_CAP_PX = 17                          # cap height of a 22x44 digit prim

# ---------- LAYOUT: name, cx, cy, w, h, texture, cols, rows (also written out for the LSL) ----------
LAYOUT = []
def L(name, cx, cy, w, h, tex, cols=1, rows=1): LAYOUT.append((name, cx, cy, w, h, tex, cols, rows))
L("lsweep", *LG, 2 * (SWEEP_R + SWEEP_W / 2), 2 * (SWEEP_R + SWEEP_W / 2), "SWEEP")
L("rsweep", *RG, 2 * (SWEEP_R + SWEEP_W / 2), 2 * (SWEEP_R + SWEEP_W / 2), "SWEEP")
L("lneedle", *LG, 2 * NEEDLE_HALF, 2 * NEEDLE_HALF, "dh_needle")
L("rneedle", *RG, 2 * NEEDLE_HALF, 2 * NEEDLE_HALF, "dh_needle")
# center: big speed, right-aligned on x≈547 like 0BIDII's text-anchor:end, unit after it
for i, x in enumerate((401, 459, 517)): L(f"s{i+1}", x, 110, 60, 121, "dh_bigdigits", 8, 2)
L("sunit", 590, 141, 88, 22, "dh_labels", 4, 8)
L("cbar", (BAR_X0 + BAR_X1) / 2, BAR_Y[0], 200, 25, "dh_hbar", 2, 16)
L("gear", 512, 258, 44, 44, "dh_gears", 4, 4)
# fuel: lit segments over the baked unlit ones, % readout to the left (Link: right-aligned at x=46)
_sx0, _sy = fg(FG_SEG_X0, 22.8); _sx1, _ = fg(FG_SEG_X1, 22.8)
L("fsegs", (_sx0 + _sx1) / 2, _sy, _sx1 - _sx0, (_sx1 - _sx0) / 8, "dh_fuelsegs", 2, 16)
_bx, _by = fg(46, 25.6)                 # % text: right edge, baseline
for i, dx in enumerate((-51, -37, -23, -8)): L(f"f{i+1}", _bx + dx, _by - DIG_CAP_PX / 2, 22, 44, "dh_digits", 8, 2)
L("mode", 512, 383, 96, 24, "dh_labels", 4, 8)
L("region", 512, 452, 22, 22, "")
# tach interior: nav arrow, distance, unit, clock
L("narrow", LG[0], 154, 52, 52, "dh_arrows", 4, 4)
for i, x in enumerate((173, 191, 209, 227)): L(f"n{i+1}", x, 205, 28, 56, "dh_digits", 8, 2)
L("nunit", LG[0], 236, 88, 22, "dh_labels", 4, 8)
for i, x in enumerate((172, 186, 200, 214, 228)): L(f"c{i+1}", x, 311, 22, 44, "dh_digits", 8, 2)
# speedo interior: message, heading, sim dilation
L("msg", RG[0], 160, 232, 29, "dh_msgs", 2, 8)
L("hcard", RG[0], 203, 46, 46, "dh_card", 4, 4)
for i, x in enumerate((803, 817, 831, 845)): L(f"h{i+1}", x, 244, 22, 44, "dh_digits", 8, 2)
for i, x in enumerate((818, 832, 846, 860)): L(f"d{i+1}", x, 312, 22, 44, "dh_digits", 8, 2)
# bottom strip: coolant °C left, odometer right (0BIDII: outside temp | RUN timer)
for i, x in enumerate((34, 48, 62)): L(f"e{i+1}", x, 428, 22, 44, "dh_digits", 8, 2)
for i, x in enumerate((862, 876, 890, 904, 918, 932)): L(f"t{i+1}", x, 428, 22, 44, "dh_digits", 8, 2)
L("tunit", 972, 428, 88, 22, "dh_labels", 4, 8)
# telltale tags under the divider
for k in range(9): L(f"tl{k+1}", 60 + 112 * k, 487, 104, 26, "dh_tell", 4, 8)

def polar(cx, cy, r, deg):
    a = math.radians(deg - 90); return (cx + r * math.cos(a), cy + r * math.sin(a))
def text_c(d, xy, s, f, fill, anchor="mm", spacing=0):
    if not spacing:
        d.text(xy, s, font=f, fill=fill, anchor=anchor); return
    # letter-spaced (0BIDII .mode uses letter-spacing: 2px)
    widths = [d.textlength(ch, font=f) for ch in s]
    total = sum(widths) + spacing * (len(s) - 1)
    x = xy[0] - total / 2 if anchor[0] == "m" else xy[0]
    for ch, w in zip(s, widths):
        d.text((x, xy[1]), ch, font=f, fill=fill, anchor="l" + anchor[1]); x += w + spacing
def cell_box(i, cols, cw, ch):
    c, r = i % cols, i // cols
    return c * cw, r * ch, (c + 1) * cw, (r + 1) * ch

# =====================================================================
# 1. PANEL (dark/light × mph/kmh)
# =====================================================================
def radial(w, h, stops):
    """elliptical radial gradient, stops = [(t, rgba)], fades to transparent at t=1"""
    im = Image.new("RGBA", (w, h), CLEAR); px = im.load()
    for y in range(h):
        dy = (y + .5 - h / 2) / (h / 2)
        for x in range(w):
            dx = (x + .5 - w / 2) / (w / 2); t = math.sqrt(dx * dx + dy * dy)
            if t >= 1: continue
            for (t0, c0), (t1, c1) in zip(stops, stops[1:]):
                if t0 <= t <= t1:
                    k = (t - t0) / (t1 - t0)
                    px[x, y] = tuple(int(c0[i] + (c1[i] - c0[i]) * k) for i in range(4)); break
    return im

def dial(d, S, c, P, maxv, major, minor, red_from, labels_font, label_fmt=str):
    cx, cy = c[0] * S, c[1] * S; r = R * S
    ang = lambda v: A0 + (A1 - A0) * min(max(v / maxv, 0), 1)
    box = lambda rr: (cx - rr, cy - rr, cx + rr, cy + rr)
    d.arc(box(r), A0 - 90, A1 - 90, fill=P["faint"], width=int(2.1 * S))                         # track
    if red_from is not None:
        rr = SWEEP_R * S; w = SWEEP_W * S
        d.arc(box(rr + w / 2), ang(red_from) - 90, A1 - 90, fill=P["red"], width=int(w))          # redline band
    v = 0.0
    while v <= maxv + 1e-9:
        is_major = abs(v / major - round(v / major)) < 1e-6
        red = red_from is not None and v >= red_from
        a = ang(v)
        r0 = (R - 21 if is_major else R - 11) * S
        col = P["red"] if red else (P["ink"] if is_major else P["dim"])
        d.line([polar(cx, cy, r0, a), polar(cx, cy, r, a)], fill=col, width=int((2.8 if is_major else 1.75) * S))
        if is_major:
            d.text(polar(cx, cy, (R - 46) * S, a), label_fmt(v), font=labels_font, fill=P["red"] if red else P["ink"], anchor="mm")
        v += minor

def make_panel(metric, theme):
    P = THEMES[theme]; S = 3
    big = Image.new("RGBA", (PW * S, PH * S), CLEAR)
    # rounded panel, vertical edge gradient (0BIDII #edge), a bit see-through for the sim behind it
    bg = Image.new("RGBA", (PW * S, PH * S)); bd = ImageDraw.Draw(bg)
    for y in range(PH * S):
        t = y / (PH * S - 1)
        bd.line([(0, y), (PW * S, y)], fill=tuple(int(P["edge1"][i] + (P["edge2"][i] - P["edge1"][i]) * t) for i in range(3)) + (255,))
    mask = Image.new("L", (PW * S, PH * S), 0); ImageDraw.Draw(mask).rounded_rectangle((0, 0, PW * S - 1, PH * S - 1), radius=26 * S, fill=255)
    big.paste(bg, (0, 0), mask)
    # violet glow behind each dial (0BIDII: ellipse rx 330 ry 300 around R 236)
    gw, gh = int(R * 1.4 * 2), int(R * 1.27 * 2)
    glow = radial(gw, gh, [(0, P["glow1"]), (.55, P["glow2"][:3] + (int(255 * .85),)), (1, P["glow3"][:3] + (0,))]).resize((gw * S, gh * S), Image.BILINEAR)
    for c in (LG, RG):
        layer = Image.new("RGBA", big.size, CLEAR); layer.paste(glow, (int(c[0] * S - gw * S / 2), int(c[1] * S - gh * S / 2)))
        layer.putalpha(Image.composite(layer.getchannel("A"), Image.new("L", big.size, 0), mask))
        big = Image.alpha_composite(big, layer)
    d = ImageDraw.Draw(big)
    f_num = font(F_SEMI, 26.6 * S); f_num_s = font(F_SEMI, 20 * S)
    dial(d, S, LG, P, 8, 1, 0.5, REDLINE, f_num, lambda v: str(int(round(v))))
    if metric: dial(d, S, RG, P, 260, 20, 10, None, f_num_s, lambda v: str(int(round(v))))
    else:      dial(d, S, RG, P, 160, 20, 10, None, f_num, lambda v: str(int(round(v))))
    # center bar tracks + their labels
    f_small = font(F_SEMI, 15 * S); f_lab = font(F_SEMI, 14 * S); f_strip = font(F_SEMI, 21 * S)
    for y, lab in zip(BAR_Y, ("TEMP",)):
        d.line([((BAR_X0 + 3) * S, y * S), ((BAR_X1 - 3) * S, y * S)], fill=P["faint"], width=int(BAR_W * S))
        for x in (BAR_X0 + 3, BAR_X1 - 3):
            r_ = BAR_W * S / 2; d.ellipse((x * S - r_, y * S - r_, x * S + r_, y * S + r_), fill=P["faint"])
        d.text(((BAR_X0 - 10) * S, y * S), lab, font=f_lab, fill=P["dim"], anchor="rm")
    # Link fuel gauge, static parts: unlit segments, scale with red reserve block + half mark, the F
    def fr(x, y, w, h, fill, rad=0):
        (x0, y0), (x1, y1) = fg(x, y), fg(x + w, y + h)
        d.rounded_rectangle((x0 * S, y0 * S, x1 * S, y1 * S), radius=rad * FG_K * S, fill=fill)
    for x, y, w, h in FG_SEGS: fr(x, y, w, h, P["g_off"], .6)
    fr(50, 13, 9, 3.4, P["g_red"])
    fr(60.5, 13.8, 38.05, 1.8, P["g_scale"]); fr(100.05, 13, 3.4, 3.4, P["g_scale"], .5)
    fr(104.95, 13.8, 38.05, 1.8, P["g_scale"]); fr(144.5, 13, 9, 3.4, P["g_scale"])
    fr(157.5, 15.1, 1.9, 10.5, P["g_on"]); fr(157.5, 15.1, 6, 1.9, P["g_on"]); fr(157.5, 19.5, 5.3, 1.7, P["g_on"])
    # small dim labels (0BIDII .small)
    d.text((24 * S, 372 * S), "x1000", font=f_small, fill=P["dim"], anchor="lm")
    d.text((24 * S, 389 * S), "r/min", font=f_small, fill=P["dim"], anchor="lm")
    d.text((1000 * S, 389 * S), "km/h" if metric else "mph", font=f_small, fill=P["dim"], anchor="rm")
    d.text(((RG[0] - 18) * S, 312 * S), "SIM", font=f_small, fill=P["dim"], anchor="rm")
    d.text((74 * S, 428 * S), "°C", font=f_strip, fill=P["ink"], anchor="lm")
    d.line([(24 * S, DIVIDER_Y * S), (1000 * S, DIVIDER_Y * S)], fill=P["line"], width=int(1.5 * S))
    big = big.resize((PW, PH), Image.LANCZOS)
    a = big.getchannel("A").point(lambda v: v * P["alpha"] // 255); big.putalpha(a)
    return big

for theme in ("dark", "light"):
    for metric in (False, True):
        make_panel(metric, theme).save(f"{OUT}/dh_panel_{'kmh' if metric else 'mph'}{'_light' if theme == 'light' else ''}.png")

# =====================================================================
# 2. POINTER: short wedge on the rim (0BIDII: R-36 … R+6), white, tinted by script
# =====================================================================
S = 4; T = 512
needle = Image.new("RGBA", (T * S, T * S), CLEAR); nd = ImageDraw.Draw(needle)
k = (T / 2) / NEEDLE_HALF * S; c = T * S / 2
r_in, r_out = (R - 28) * k, (R + 5) * k
nd.polygon([(c - 4.2 * k, c - r_in), (c + 4.2 * k, c - r_in), (c + 1.4 * k, c - r_out), (c - 1.4 * k, c - r_out)], fill=WHITE)
needle = needle.resize((T, T), Image.LANCZOS); needle.save(f"{OUT}/dh_needle.png")

# =====================================================================
# 3. DIGITS: 1024x512, 8x2 cells of 128x256 (cell aspect = prim aspect 1:2)
#    0-9, blank, . - ° : %   | tabular, centered, baseline below middle
# =====================================================================
GLYPHS = list("0123456789") + ["", ".", "-", "°", ":", "%"]
def digit_sheet(path, cap_px, fpath, track=0):
    im = Image.new("RGBA", (1024, 512), CLEAR); d = ImageDraw.Draw(im)
    f = font(fpath, cap_px / CAP)
    for i, s in enumerate(GLYPHS):
        if not s: continue
        x0, y0, x1, y1 = cell_box(i, 8, 128, 256)
        d.text(((x0 + x1) / 2, (y0 + y1) / 2 + cap_px / 2), s, font=f, fill=WHITE, anchor="ms")
    im.save(path)
DIG_CAP = 100          # → prim 22x44 shows a ~17px cap, same as 0BIDII's 24px info text
digit_sheet(f"{OUT}/dh_digits.png", DIG_CAP, F_SEMI)
BIG_CAP = 168          # → prim 60x121 shows an ~80px cap: 0BIDII's 168px bold speed, scaled
digit_sheet(f"{OUT}/dh_bigdigits.png", BIG_CAP, F_BOLD)

# =====================================================================
# 4. LABELS 1024x512, 4x8 (256x64): units, ARRIVED, drive modes
# =====================================================================
LABELS = ["km/h", "mph", "km", "mi", "m", "ft", "", "ARRIVED", "NORMAL", "SPORT"]
lab = Image.new("RGBA", (1024, 512), CLEAR); ld = ImageDraw.Draw(lab)
for i, s in enumerate(LABELS):
    if not s: continue
    cx, cy = (i % 4) * 256 + 128, (i // 4) * 64 + 32
    if s.isupper():   # 0BIDII .mode: bold, letter-spaced caps
        text_c(ld, (cx, cy), s, font(F_BOLD, 48), WHITE, spacing=8)
    else:
        ld.text((cx, cy), s, font=font(F_SEMI, 64), fill=WHITE, anchor="mm")
lab.save(f"{OUT}/dh_labels.png")

# =====================================================================
# 5. GEARS 512x512 4x4: P R N D 1-6, bold
# =====================================================================
gears = Image.new("RGBA", (512, 512), CLEAR); gd = ImageDraw.Draw(gears)
for i, s in enumerate("PRND123456"):
    x0, y0, x1, y1 = cell_box(i, 4, 128, 128)
    gd.text(((x0 + x1) / 2, (y0 + y1) / 2), s, font=font(F_BOLD, 104), fill=WHITE, anchor="mm")
gears.save(f"{OUT}/dh_gears.png")

# =====================================================================
# 6. CARDINALS 512x512 4x4
# =====================================================================
cards = Image.new("RGBA", (512, 512), CLEAR); cd = ImageDraw.Draw(cards)
for i, s in enumerate(["N", "NE", "E", "SE", "S", "SW", "W", "NW"]):
    x0, y0, x1, y1 = cell_box(i, 4, 128, 128)
    cd.text(((x0 + x1) / 2, (y0 + y1) / 2), s, font=font(F_SEMI, 92 if len(s) == 1 else 72), fill=WHITE, anchor="mm")
cards.save(f"{OUT}/dh_card.png")

# =====================================================================
# 7. ARROWS 512x512 4x4: turn hints (0-6), U-turn 7, pin 8, dot 9 — round-capped strokes
# =====================================================================
arrows = Image.new("RGBA", (512, 512), CLEAR)
def arrow(i, bend):
    x0, y0, x1, y1 = cell_box(i, 4, 128, 128); S = 4
    layer = Image.new("RGBA", (128 * S, 128 * S), CLEAR); g = ImageDraw.Draw(layer)
    c = 64 * S; W = 16 * S
    a = math.radians(bend); dx, dy = math.sin(a), -math.cos(a); sharp = abs(bend) > 100
    start = (c, 128 * S - 20 * S); elbow = (c, c - 22 * S) if sharp else (c, c + 14 * S)
    leg = 40 * S if abs(bend) < 1 else 38 * S if sharp else 26 * S
    end = (elbow[0] + dx * leg, elbow[1] + dy * leg)
    g.line([start, elbow, end], fill=WHITE, width=W, joint="curve")
    for p in (start, elbow): g.ellipse((p[0] - W / 2, p[1] - W / 2, p[0] + W / 2, p[1] + W / 2), fill=WHITE)
    hl, hw = 28 * S, 24 * S; tip = (end[0] + dx * hl, end[1] + dy * hl); px, py = -dy, dx
    g.polygon([tip, (end[0] + px * hw, end[1] + py * hw), (end[0] - px * hw, end[1] - py * hw)], fill=WHITE)
    arrows.paste(layer.resize((128, 128), Image.LANCZOS), (int(x0), int(y0)))
for i, b in enumerate([0, -30, 30, -90, 90, -135, 135]): arrow(i, b)
g = ImageDraw.Draw(arrows)
x0, y0, _, _ = cell_box(7, 4, 128, 128); c = 64
g.line([(x0 + c + 24, y0 + 106), (x0 + c + 24, y0 + c)], fill=WHITE, width=16)
g.arc((x0 + c - 32, y0 + c - 32, x0 + c + 32, y0 + c + 32), 180, 360, fill=WHITE, width=16)
g.line([(x0 + c - 24, y0 + c), (x0 + c - 24, y0 + c + 26)], fill=WHITE, width=16)
g.polygon([(x0 + c - 24, y0 + c + 56), (x0 + c - 50, y0 + c + 20), (x0 + c + 2, y0 + c + 20)], fill=WHITE)
x0, y0, _, _ = cell_box(8, 4, 128, 128); pc = (x0 + c, y0 + c - 14)
g.ellipse((pc[0] - 36, pc[1] - 36, pc[0] + 36, pc[1] + 36), fill=WHITE)
g.polygon([(pc[0] - 27, pc[1] + 24), (pc[0] + 27, pc[1] + 24), (pc[0], pc[1] + 68)], fill=WHITE)
g.ellipse((pc[0] - 14, pc[1] - 14, pc[0] + 14, pc[1] + 14), fill=CLEAR)
x0, y0, x1, y1 = cell_box(9, 4, 128, 128); g.ellipse((x0 + 44, y0 + 44, x1 - 44, y1 - 44), fill=WHITE)
arrows.save(f"{OUT}/dh_arrows.png")

# =====================================================================
# 8. MESSAGES 1024x512, 2x8 (512x64): white, tinted per message by the script
#    (0BIDII info text is sentence case; warnings get a knocked-out triangle)
# =====================================================================
MSGS = ["", "Region border ahead", "Region border now", "Sim lag", "Waypoint reached", "Not in a vehicle",
        "Waypoint set", "Low fuel", "Out of fuel", "Engine overheating", "Oil pressure low", "Check tire pressure",
        "Collision detected", "Pothole hit", "Limp mode", "Oil change due"]
WARN = {1, 2, 3, 7, 8, 9, 10, 11, 12, 13, 14, 15}
msgs = Image.new("RGBA", (1024, 512), CLEAR); md = ImageDraw.Draw(msgs); f_msg = font(F_SEMI, 42)
for i, txt in enumerate(MSGS):
    if not txt: continue
    cx, cy = (i % 2) * 512 + 256, (i // 2) * 64 + 32
    if i in WARN:
        w = md.textlength(txt, font=f_msg); ix = cx - (w + 44) / 2 + 16
        md.polygon([(ix, cy - 17), (ix - 18, cy + 14), (ix + 18, cy + 14)], fill=WHITE)
        md.line([(ix, cy - 6), (ix, cy + 4)], fill=CLEAR, width=4); md.ellipse((ix - 2.5, cy + 7, ix + 2.5, cy + 12), fill=CLEAR)
        md.text((ix + 28, cy), txt, font=f_msg, fill=WHITE, anchor="lm")
    else:
        md.text((cx, cy), txt, font=f_msg, fill=WHITE, anchor="mm")
msgs.save(f"{OUT}/dh_msgs.png")

# =====================================================================
# 9. HORIZONTAL BAR FILL 1024x1024, 2x16 (512x64): 32 levels, round caps (0BIDII .barfill)
#    The track itself is baked into the panel under it.
# =====================================================================
hbar = Image.new("RGBA", (1024, 1024), CLEAR); hd = ImageDraw.Draw(hbar)
k = 512 / 200                                   # texture px per panel px (prim is 200 wide)
x_l, x_r = (3 + 0) * k, (200 - 3) * k           # same end points as the baked track
rr = BAR_W * k / 2
for lvl in range(32):
    x0, y0, _, _ = cell_box(lvl, 2, 512, 64)
    if lvl == 0: continue
    xe = x_l + (x_r - x_l) * lvl / 31; cy = y0 + 32
    hd.line([(x0 + x_l, cy), (x0 + xe, cy)], fill=WHITE, width=int(BAR_W * k))
    for x in (x_l, xe): hd.ellipse((x0 + x - rr, cy - rr, x0 + x + rr, cy + rr), fill=WHITE)
hbar.save(f"{OUT}/dh_hbar.png")

# =====================================================================
# 9b. FUEL SEGMENTS 1024x1024, 2x16 (512x64): level n = first n of Link's 10 bars lit
# =====================================================================
fsg = Image.new("RGBA", (1024, 1024), CLEAR); fsd = ImageDraw.Draw(fsg)
kx = 512 / (FG_SEG_X1 - FG_SEG_X0)       # texture px per Link unit (cell spans the segment row)
for lvl in range(11):
    x0, y0, _, _ = cell_box(lvl, 2, 512, 64); cy = y0 + 32
    for i, (x, y, w, h) in enumerate(FG_SEGS[:lvl]):
        fsd.rounded_rectangle((x0 + (x - FG_SEG_X0) * kx, cy - h * kx / 2, x0 + (x - FG_SEG_X0 + w) * kx, cy + h * kx / 2), radius=.6 * kx, fill=WHITE)
fsg.save(f"{OUT}/dh_fuelsegs.png")

# =====================================================================
# 10. TELLTALE TAGS 1024x512, 4x8 (256x64): filled pill, text knocked out
# =====================================================================
TELLS = ["", "FUEL", "OIL LIFE", "OIL PRESS", "TEMP", "TPMS", "BRAKE", "CHECK ENG", "DAMAGE", "LIMP", "ENG OFF"]
tells = Image.new("RGBA", (1024, 512), CLEAR); td = ImageDraw.Draw(tells)
for i, s in enumerate(TELLS):
    if not s: continue
    x0, y0, _, _ = cell_box(i, 4, 256, 64)
    td.rounded_rectangle((x0 + 4, y0 + 6, x0 + 252, y0 + 58), radius=26, fill=WHITE)
    text_c(td, (x0 + 128, y0 + 33), s, font(F_BOLD, 38 if len(s) < 8 else 33), CLEAR, spacing=1)
tells.save(f"{OUT}/dh_tell.png")

# =====================================================================
# LSL LAYOUT out
# =====================================================================
with open(f"{OUT}/layout_lsl.txt", "w") as fh:
    fh.write("list LAYOUT = [\n")
    rows = [f'    "{n}", {cx:.1f}, {cy:.1f}, {w:.1f}, {h:.1f}, "{t}", {c}, {r}' for n, cx, cy, w, h, t, c, r in LAYOUT]
    fh.write(",\n".join(rows) + "\n];\n")

# =====================================================================
# PREVIEWS (use the LAYOUT above, same as the script will)
# =====================================================================
def sheet_cell(sh, i, cols, rows):
    w, h = sh.width / cols, sh.height / rows; c, r = i % cols, i // cols
    return sh.crop((int(c * w), int(r * h), int((c + 1) * w), int((r + 1) * h)))
SHEETS = {"dh_digits": Image.open(f"{OUT}/dh_digits.png"), "dh_bigdigits": Image.open(f"{OUT}/dh_bigdigits.png"),
          "dh_labels": lab, "dh_gears": gears, "dh_card": cards, "dh_arrows": arrows, "dh_msgs": msgs, "dh_hbar": hbar,
          "dh_tell": tells, "dh_fuelsegs": fsg, "dh_needle": needle}
ROW = {r[0]: r for r in LAYOUT}
def put(im, name, idx, tint, rot=0):
    _, cx, cy, w, h, tex, cols, rows = ROW[name]
    spr = sheet_cell(SHEETS[tex], idx, cols, rows)
    if rot: spr = spr.rotate(-rot, resample=Image.BICUBIC)
    spr = spr.resize((int(w), int(h)), Image.LANCZOS)
    a = spr.getchannel("A").point(lambda v: v * tint[3] // 255)
    col = Image.new("RGBA", spr.size, tint[:3] + (255,)); col.putalpha(a)
    im.alpha_composite(col, (int(cx - w / 2), int(cy - h / 2)))
DIG = {s: i for i, s in enumerate(GLYPHS)}
def digits(im, prefix, n, s, tint):
    s = s.rjust(n)[-n:]
    for i, ch in enumerate(s): put(im, f"{prefix}{i+1}", DIG.get(ch.strip(), 10), tint)
def sweep(im, c, frac, rgba):
    S = 3; layer = Image.new("RGBA", (PW * S, PH * S), CLEAR); d = ImageDraw.Draw(layer)
    rr = (SWEEP_R + SWEEP_W / 2) * S; a1 = A0 + 270 * frac
    if frac > 0.01: d.arc((c[0] * S - rr, c[1] * S - rr, c[0] * S + rr, c[1] * S + rr), A0 - 90, a1 - 90, fill=rgba, width=int(SWEEP_W * S))
    im.alpha_composite(layer.resize((PW, PH), Image.LANCZOS))

def preview(name, theme, metric=False, sport=False, kmh=0, rpm=0.11, gear=0, hdg=315, arrow=10, dist="", dunit=6,
            msg=5, clock="12:27", fuel=0.8, temp=22, odo="9704.2", dil="1.00", tells=(), spd_code="ink", fuel_code="green",
            temp_code="dim"):
    P = THEMES[theme]
    im = make_panel(metric, theme)
    hot = rpm * 8 >= REDLINE
    sw = P["red"][:3] + (int(255 * (.9 if hot else .6)),) if (hot or sport) else P["sweep"]
    sweep(im, LG, rpm, sw)
    spd_frac = kmh / 260 if metric else kmh * .621371 / 160
    sweep(im, RG, spd_frac, P["sweep"] if spd_code == "ink" else P[spd_code][:3] + (160,))
    put(im, "lneedle", 0, P["red"] if hot else P["ink"], rot=A0 + 270 * rpm)
    put(im, "rneedle", 0, P["ink"], rot=A0 + 270 * spd_frac)
    spd = str(round(kmh if metric else kmh * .621371))
    for i, ch in enumerate(spd.rjust(3)): put(im, f"s{i+1}", DIG.get(ch.strip(), 10), P[spd_code])
    put(im, "sunit", 0 if metric else 1, P["ink"])
    put(im, "cbar", round(min(max((temp - 40) / 90, 0), 1) * 31), P[temp_code])
    pct = fuel * 100; lit = max(1 if pct > 1 else 0, min(10, round(pct / 10)))      # Link's rule
    put(im, "fsegs", lit, P["g_on"] if fuel_code != "faint" else P["faint"])
    digits(im, "f", 4, f"{round(pct)}%", P["amber"] if pct < 12 else P["g_on"])
    put(im, "gear", gear, P["ink"]); put(im, "mode", 9 if sport else 8, P["red"] if sport else P["ink"])
    put(im, "narrow", arrow, P["ink"]); digits(im, "n", 4, dist, P["ink"]); put(im, "nunit", dunit, P["dim"])
    digits(im, "c", 5, clock, P["ink"])
    MSG_COL = ["ink", "amber", "red", "amber", "green", "dim", "ink", "amber", "red", "red", "red", "amber", "red", "amber", "red", "amber"]
    put(im, "msg", msg, P[MSG_COL[msg]])
    put(im, "hcard", int((hdg + 22.5) // 45) % 8, P["ink"]); digits(im, "h", 4, f"{hdg:03d}°", P["dim"])
    digits(im, "d", 4, dil, P["dim"]); digits(im, "e", 3, str(temp), P["ink"]); digits(im, "t", 6, odo, P["ink"])
    put(im, "tunit", 2 if metric else 3, P["dim"])
    for k, (ti, code) in enumerate(tells): put(im, f"tl{k+1}", ti, P[code])
    d = ImageDraw.Draw(im); f = font(F_SEMI, 15); y = 418
    for ln in ("Bay City - Moloch", "Route 66 Rest Stop"): d.text((512, y), ln, font=f, fill=P["dim"], anchor="mm"); y += 17
    world = (110, 140, 175, 255) if theme == "dark" else (150, 175, 140, 255)
    bg = Image.new("RGBA", (PW + 80, PH + 80), world); bg.alpha_composite(im, (40, 40))
    bg.convert("RGB").save(f"{OUT}/{name}.png")

preview("preview_parked_dark", "dark", tells=((10, "dim"),), temp_code="dim")
preview("preview_driving_dark", "dark", kmh=72, rpm=0.46, gear=7, hdg=272, arrow=4, dist="1.2", dunit=3, msg=0, clock="12:29",
        fuel=0.62, temp=88, odo="9712.6", dil="0.98", temp_code="green")
preview("preview_warning_dark", "dark", sport=True, kmh=150, rpm=0.84, gear=8, hdg=180, arrow=0, dist="2.1", dunit=3, msg=2,
        clock="12:31", fuel=0.05, temp=118, dil="0.71", spd_code="red", fuel_code="red", temp_code="red",
        tells=((1, "red"), (4, "red"), (5, "amber"), (8, "amber"), (9, "red")))
preview("preview_driving_light", "light", metric=True, kmh=88, rpm=0.52, gear=8, hdg=45, arrow=2, dist="350", dunit=4, msg=6,
        clock="3:05", fuel=0.4, temp=91, odo="5628.0", temp_code="green", tells=((2, "amber"),))
print("done ->", OUT)
