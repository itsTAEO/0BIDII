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
BAR_LEN = 180                            # center bar (coolant), centered on the gear line
BAR_X0, BAR_X1 = 512 - BAR_LEN / 2, 512 + BAR_LEN / 2
BAR_Y = (205,)
# Link fuel gauge (link.html #fuel-gauge, viewBox 10 10 155.5 17.6), placed where the car icon was
FG_K, FG_CX, FG_CY = 2.0, 512, 320      # px per Link unit; FG_CX = where the half mark lands
FG_MID = 100.05 + 3.4 / 2                # Link's half-tank mark (= middle of the 10 bars), lined up under the gear
def fg(x, y): return (FG_CX + (x - FG_MID) * FG_K, FG_CY + (y - 18.8) * FG_K)
FG_SEGS = [(50 + 10.5 * i, 20, 9, 5.6) for i in range(10)]          # x, y, w, h in Link units
FG_SEG_X0, FG_SEG_X1 = 50, 153.5
BAR_W = 5.0                              # bar stroke (0BIDII: 8px)
STRIP_Y = 466                            # bottom strip: coolant °C | odometer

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
L("cbar", (BAR_X0 + BAR_X1) / 2, BAR_Y[0], BAR_LEN, BAR_LEN / 8, "dh_hbar", 2, 16)
L("gear", 512, 258, 44, 44, "dh_gears", 4, 4)
# fuel: lit segments over the baked unlit ones, % readout to the left (Link: right-aligned at x=46)
_sx0, _sy = fg(FG_SEG_X0, 22.8); _sx1, _ = fg(FG_SEG_X1, 22.8)
L("fsegs", (_sx0 + _sx1) / 2, _sy, _sx1 - _sx0, (_sx1 - _sx0) / 8, "dh_fuelsegs", 2, 16)
_bx, _by = fg(46, 25.6)                 # % text: right edge, baseline
for i, dx in enumerate((-51, -37, -23, -8)): L(f"f{i+1}", _bx + dx, _by - DIG_CAP_PX / 2, 22, 44, "dh_digits", 8, 2)
L("mode", 512, 395, 96, 24, "dh_labels", 4, 8)
L("region", 512, 488, 22, 22, "")
# tach interior: nav arrow, distance, unit, clock
L("narrow", LG[0], 154, 52, 52, "dh_arrows", 4, 4)
for i, x in enumerate((173, 191, 209, 227)): L(f"n{i+1}", x, 205, 28, 56, "dh_digits", 8, 2)
L("nunit", LG[0], 236, 88, 22, "dh_labels", 4, 8)
for i, x in enumerate((172, 186, 200, 214, 228)): L(f"c{i+1}", x, 311, 22, 44, "dh_digits", 8, 2)
# speedo interior: ONE info module. Warnings → real warning-light icon + message, cycling through
# everything that's on; nothing on → heading (cardinal + degrees). Then sim dilation.
L("wicon", RG[0], 178, 68, 68, "dh_icons", 4, 4)
L("msg", RG[0], 236, 232, 29, "dh_msgs", 2, 16)
L("hcard", RG[0], 190, 46, 46, "dh_card", 4, 4)
for i, x in enumerate((803, 817, 831, 845)): L(f"h{i+1}", x, 236, 22, 44, "dh_digits", 8, 2)
for i, x in enumerate((818, 832, 846, 860)): L(f"d{i+1}", x, 312, 22, 44, "dh_digits", 8, 2)
# bottom strip: coolant °C left, odometer right (0BIDII: outside temp | RUN timer)
for i, x in enumerate((34, 48, 62)): L(f"e{i+1}", x, STRIP_Y, 22, 44, "dh_digits", 8, 2)
for i, x in enumerate((862, 876, 890, 904, 918, 932)): L(f"t{i+1}", x, STRIP_Y, 22, 44, "dh_digits", 8, 2)
L("tunit", 972, STRIP_Y, 88, 22, "dh_labels", 4, 8)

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
    d.text((24 * S, 418 * S), "x1000", font=f_small, fill=P["dim"], anchor="lm")
    d.text((24 * S, 435 * S), "r/min", font=f_small, fill=P["dim"], anchor="lm")
    d.text((1000 * S, 435 * S), "km/h" if metric else "mph", font=f_small, fill=P["dim"], anchor="rm")
    d.text(((RG[0] - 18) * S, 312 * S), "SIM", font=f_small, fill=P["dim"], anchor="rm")
    d.text((74 * S, STRIP_Y * S), "°C", font=f_strip, fill=P["ink"], anchor="lm")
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
# 8. MESSAGES 1024x1024, 2x16 (512x64): white, tinted by the script. Sentence case like 0BIDII;
#    the warning icon above it carries the symbol, so no triangle here.
# =====================================================================
MSGS = ["", "Region border ahead", "Region border now", "Sim lag", "Waypoint reached", "Not in a vehicle",
        "Waypoint set", "Low fuel", "Out of fuel", "Engine overheating", "Oil pressure low", "Check tire pressure",
        "Collision detected", "Pothole hit", "Limp mode", "Oil change due",
        "Brakes worn", "Check engine", "Body damage", "Engine off", "Engine cold", "Flat tire",
        "Oil change overdue", "Fuel very low", "Engine failure"]
msgs = Image.new("RGBA", (1024, 1024), CLEAR); md = ImageDraw.Draw(msgs); f_msg = font(F_SEMI, 44)
for i, txt in enumerate(MSGS):
    if txt: md.text(((i % 2) * 512 + 256, (i // 2) * 64 + 32), txt, font=f_msg, fill=WHITE, anchor="mm")
msgs.save(f"{OUT}/dh_msgs.png")

# =====================================================================
# 9. HORIZONTAL BAR FILL 1024x1024, 2x16 (512x64): 32 levels, round caps (0BIDII .barfill)
#    The track itself is baked into the panel under it.
# =====================================================================
hbar = Image.new("RGBA", (1024, 1024), CLEAR); hd = ImageDraw.Draw(hbar)
k = 512 / BAR_LEN                               # texture px per panel px (prim is BAR_LEN wide)
x_l, x_r = 3 * k, (BAR_LEN - 3) * k             # same end points as the baked track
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
# 10. WARNING ICONS 1024x1024, 4x4 (256x256): real dash warning-light symbols, white,
#     tinted amber/red/etc. by the script. Index = the Engine's telltale number, so
#     1 fuel  2 oil life (maintenance wrench)  3 oil pressure  4 coolant temp  5 TPMS
#     6 brake  7 check engine  8 collision/damage  9 reduced power (turtle)  10 engine off (key)
#     plus sim warnings: 11 region border  12 sim lag  13 pothole (suspension)
# =====================================================================
icons = Image.new("RGBA", (1024, 1024), CLEAR)
def icon(i, draw_fn):
    SS = 8; cell = Image.new("RGBA", (100 * SS, 100 * SS), CLEAR); g = ImageDraw.Draw(cell)
    u = lambda *pts: [(x * SS, y * SS) for x, y in pts]
    box = lambda x0, y0, x1, y1: (x0 * SS, y0 * SS, x1 * SS, y1 * SS)
    draw_fn(g, u, box, SS)
    x0, y0, _, _ = cell_box(i, 4, 256, 256)
    icons.alpha_composite(cell.resize((232, 232), Image.LANCZOS), (int(x0) + 12, int(y0) + 12))
def bang(g, u, box, SS, cx, top, bot, w=6, col=WHITE):          # "!" mark
    g.rounded_rectangle(box(cx - w / 2, top, cx + w / 2, bot), radius=w / 2 * SS, fill=col)
    g.ellipse(box(cx - w / 2 - .5, bot + 4, cx + w / 2 + .5, bot + 5 + w), fill=col)
def poly_line(g, u, SS, pts, w):
    g.line(u(*pts), fill=WHITE, width=int(w * SS), joint="curve")
    for x, y in (pts[0], pts[-1]): g.ellipse(((x - w / 2) * SS, (y - w / 2) * SS, (x + w / 2) * SS, (y + w / 2) * SS), fill=WHITE)

def fuel_pump(g, u, box, SS):
    g.rounded_rectangle(box(22, 16, 60, 84), radius=5 * SS, fill=WHITE)
    g.rounded_rectangle(box(29, 24, 53, 42), radius=2 * SS, fill=CLEAR)            # window
    g.rounded_rectangle(box(14, 80, 68, 88), radius=2 * SS, fill=WHITE)            # base
    poly_line(g, u, SS, [(60, 40), (72, 40), (72, 66), (80, 66), (80, 32), (72, 22)], 5)
def wrench(g, u, box, SS):                                                       # Honda maintenance minder
    poly_line(g, u, SS, [(26, 76), (58, 44)], 13)
    c = (66, 34); g.ellipse(box(c[0] - 19, c[1] - 19, c[0] + 19, c[1] + 19), fill=WHITE)
    ux, uy = .7071, -.7071; px, py = .7071, .7071
    jaw = [(c[0] + ux * a + px * b, c[1] + uy * a + py * b) for a, b in ((0, -7), (0, 7), (30, 7), (30, -7))]
    g.polygon(u(*jaw), fill=CLEAR); g.ellipse(box(c[0] - 7, c[1] - 7, c[0] + 7, c[1] + 7), fill=CLEAR)
def oil_can(g, u, box, SS):
    g.rounded_rectangle(box(26, 46, 62, 70), radius=3 * SS, fill=WHITE)            # body
    g.rounded_rectangle(box(37, 38, 49, 47), radius=2 * SS, fill=WHITE)            # cap
    poly_line(g, u, SS, [(27, 50), (14, 50), (14, 63), (27, 63)], 5)               # handle
    g.polygon(u((60, 48), (88, 36), (90, 40), (60, 66)), fill=WHITE)               # spout
    g.polygon(u((88, 50), (84.5, 60), (91.5, 60)), fill=WHITE); g.ellipse(box(84.5, 56, 91.5, 63), fill=WHITE)   # drip
def coolant(g, u, box, SS):
    g.rounded_rectangle(box(45, 10, 55, 58), radius=5 * SS, fill=WHITE)            # stem
    g.ellipse(box(40, 50, 60, 70), fill=WHITE)                                      # bulb
    for y in (20, 30, 40): g.rounded_rectangle(box(58, y - 2, 70, y + 2), radius=2 * SS, fill=WHITE)
    for y in (78, 90):
        pts = [(16 + t * 4, y + 3.5 * math.sin(t * math.pi / 2.5)) for t in range(18)]
        g.line(u(*pts), fill=WHITE, width=int(5 * SS), joint="curve")
def tpms(g, u, box, SS):
    g.arc(box(16, 18, 84, 86), 140, 400, fill=WHITE, width=int(8 * SS))            # tire section, open top
    for x in (26, 38, 50, 62, 74): g.rounded_rectangle(box(x - 3, 84, x + 3, 92), radius=1.5 * SS, fill=WHITE)   # tread
    bang(g, u, box, SS, 50, 32, 58)
def brake(g, u, box, SS):
    g.ellipse(box(26, 26, 74, 74), outline=WHITE, width=int(6 * SS))
    g.arc(box(12, 12, 88, 88), 125, 235, fill=WHITE, width=int(6 * SS))
    g.arc(box(12, 12, 88, 88), -55, 55, fill=WHITE, width=int(6 * SS))
    bang(g, u, box, SS, 50, 36, 55)
def engine(g, u, box, SS):
    g.polygon(u((26, 36), (64, 36), (70, 42), (78, 42), (78, 36), (88, 36), (88, 74), (78, 74), (78, 66), (70, 66),
                (62, 76), (34, 76), (26, 68), (20, 68), (20, 76), (12, 76), (12, 44), (20, 44), (20, 52), (26, 52)), fill=WHITE)
    g.rounded_rectangle(box(34, 24, 56, 36), radius=2 * SS, fill=WHITE)            # valve cover
    g.rounded_rectangle(box(40, 18, 50, 25), radius=1 * SS, fill=WHITE)
    g.polygon(u((32, 44), (60, 44), (64, 48), (64, 62), (58, 68), (36, 68), (32, 64)), fill=CLEAR)   # make it an outline
def collision(g, u, box, SS):
    sc = .54; ox, oy = 42, 60
    P = lambda pts: [((ox + x * sc) * SS, (oy + y * sc) * SS) for x, y in pts]
    def qb(p0, p1, p2, n=10): return [((1-t)**2*p0[0]+2*(1-t)*t*p1[0]+t*t*p2[0], (1-t)**2*p0[1]+2*(1-t)*t*p1[1]+t*t*p2[1]) for t in (j/n for j in range(n+1))]
    body = [(-62, 22), (-56, -8)] + qb((-56, -8), (-50, -30), (-30, -32)) + [(30, -32)] + qb((30, -32), (50, -30), (56, -8)) \
           + [(62, 22)] + qb((62, 22), (62, 34), (50, 34)) + [(-50, 34)] + qb((-50, 34), (-62, 34), (-62, 22))
    g.polygon(P(body), fill=WHITE); g.polygon(P([(-40, -10), (-34, -24), (34, -24), (40, -10)]), fill=CLEAR)
    for x in (-58, 38): g.rectangle(P([(x, 34), (x + 20, 46)])[0] + P([(x, 34), (x + 20, 46)])[1], fill=WHITE)
    cx, cy = 80, 26; star = []                                                      # impact burst
    for k in range(16):
        r = 18 if k % 2 == 0 else 8; a = math.radians(k * 22.5)
        star.append((cx + r * math.cos(a), cy + r * math.sin(a)))
    g.polygon(u(*star), fill=WHITE)
def turtle(g, u, box, SS):                                                       # reduced power / limp
    g.pieslice(box(18, 30, 74, 86), 180, 360, fill=WHITE)                          # shell
    g.rounded_rectangle(box(14, 56, 78, 63), radius=3 * SS, fill=WHITE)            # rim
    g.ellipse(box(74, 46, 90, 62), fill=WHITE)                                      # head
    for x in (24, 60): g.rounded_rectangle(box(x, 60, x + 10, 74), radius=3 * SS, fill=WHITE)   # legs
    g.polygon(u((14, 58), (6, 64), (16, 62)), fill=WHITE)                          # tail
def key_(g, u, box, SS):                                                         # engine off
    g.ellipse(box(10, 32, 46, 68), fill=WHITE); g.ellipse(box(20, 42, 36, 58), fill=CLEAR)
    g.rectangle(box(42, 45, 90, 55), fill=WHITE)
    g.rectangle(box(70, 55, 76, 66), fill=WHITE); g.rectangle(box(82, 55, 88, 70), fill=WHITE)
def border(g, u, box, SS):
    for y in range(10, 90, 16): g.rounded_rectangle(box(61, y, 69, y + 10), radius=2 * SS, fill=WHITE)   # dashed line
    poly_line(g, u, SS, [(12, 50), (42, 50)], 8)
    g.polygon(u((40, 36), (56, 50), (40, 64)), fill=WHITE)
def hourglass(g, u, box, SS):
    g.rounded_rectangle(box(24, 10, 76, 18), radius=3 * SS, fill=WHITE); g.rounded_rectangle(box(24, 82, 76, 90), radius=3 * SS, fill=WHITE)
    g.polygon(u((30, 18), (70, 18), (54, 50), (70, 82), (30, 82), (46, 50)), fill=WHITE)
    g.polygon(u((37, 23), (63, 23), (50, 46)), fill=CLEAR); g.polygon(u((50, 56), (38, 77), (62, 77)), fill=CLEAR)
    g.polygon(u((50, 64), (42, 77), (58, 77)), fill=WHITE)                          # sand
def spring(g, u, box, SS):                                                       # pothole / suspension hit
    g.rounded_rectangle(box(26, 10, 74, 17), radius=2 * SS, fill=WHITE); g.rounded_rectangle(box(26, 66, 74, 73), radius=2 * SS, fill=WHITE)
    pts = [(50, 17)] + [(30 if k % 2 else 70, 21 + k * 7) for k in range(7)] + [(50, 66)]
    g.line(u(*pts), fill=WHITE, width=int(6 * SS), joint="curve")
    g.line(u((10, 88), (30, 88)), fill=WHITE, width=int(5 * SS)); g.line(u((70, 88), (90, 88)), fill=WHITE, width=int(5 * SS))
    g.arc(box(30, 76, 70, 100), 0, 180, fill=WHITE, width=int(5 * SS))             # the hole
for i, fn in enumerate([fuel_pump, wrench, oil_can, coolant, tpms, brake, engine, collision, turtle, key_, border, hourglass, spring], start=1):
    icon(i, fn)
icons.save(f"{OUT}/dh_icons.png")

# =====================================================================
# Warning module logic (mirrors DriveHUD_Display.lsl, used by the previews)
#   telltale (sprite, color) → (icon, message); a transient sim message shows on its own
# =====================================================================
TRANSIENT_ICON = {1: 11, 2: 11, 3: 12, 4: 0, 5: 0, 6: 0, 12: 8, 13: 13}
def warn_msg(sprite, col, fuel):
    red = col == "red"
    return {1: 8 if fuel <= 0.0002 else (23 if red else 7), 2: 22 if red else 15, 3: 10, 4: 9 if red else 20,
            5: 21 if red else 11, 6: 16, 7: 17, 8: 18, 9: 24 if red else 14, 10: 19}[sprite]
def warn_items(tells, fuel):
    order = {"red": 0, "amber": 1}
    items = [(sp, warn_msg(sp, col, fuel), col) for sp, col in tells]
    return sorted(items, key=lambda it: order.get(it[2], 2))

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
          "dh_icons": icons, "dh_fuelsegs": fsg, "dh_needle": needle}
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
            temp_code="dim", show=0):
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
    # the speedo info module: a transient sim message, else cycle the warnings, else the heading
    MSG_COL = {1: "amber", 2: "red", 3: "amber", 4: "green", 5: "dim", 6: "ink", 12: "red", 13: "amber"}
    items = warn_items(tells, fuel)
    if msg in TRANSIENT_ICON:
        put(im, "wicon", TRANSIENT_ICON[msg], P[MSG_COL[msg]]); put(im, "msg", msg, P[MSG_COL[msg]])
    elif items:
        ic, m, col = items[show % len(items)]
        put(im, "wicon", ic, P[col]); put(im, "msg", m, P[col])
    else:
        put(im, "hcard", int((hdg + 22.5) // 45) % 8, P["ink"]); digits(im, "h", 4, f"{hdg:03d}°", P["dim"])
    digits(im, "d", 4, dil, P["dim"]); digits(im, "e", 3, str(temp), P["ink"]); digits(im, "t", 6, odo, P["ink"])
    put(im, "tunit", 2 if metric else 3, P["dim"])
    d = ImageDraw.Draw(im); f = font(F_SEMI, 15); y = 452
    for ln in ("Bay City - Moloch", "Route 66 Rest Stop"): d.text((512, y), ln, font=f, fill=P["dim"], anchor="mm"); y += 17
    world = (110, 140, 175, 255) if theme == "dark" else (150, 175, 140, 255)
    bg = Image.new("RGBA", (PW + 80, PH + 80), world); bg.alpha_composite(im, (40, 40))
    bg.convert("RGB").save(f"{OUT}/{name}.png")

preview("preview_parked_dark", "dark", tells=(), temp_code="dim")
preview("preview_driving_dark", "dark", kmh=72, rpm=0.46, gear=7, hdg=272, arrow=4, dist="1.2", dunit=3, msg=0, clock="12:29",
        fuel=0.62, temp=88, odo="9712.6", dil="0.98", temp_code="green")
preview("preview_warning_dark", "dark", sport=True, kmh=150, rpm=0.84, gear=8, hdg=180, arrow=0, dist="2.1", dunit=3, msg=0,
        clock="12:31", fuel=0.05, temp=118, dil="0.71", spd_code="red", fuel_code="red", temp_code="red",
        tells=((1, "red"), (4, "red"), (5, "amber"), (8, "amber"), (9, "red")), show=1)
preview("preview_driving_light", "light", metric=True, kmh=88, rpm=0.52, gear=8, hdg=45, arrow=2, dist="350", dunit=4, msg=0,
        clock="3:05", fuel=0.4, temp=91, odo="5628.0", temp_code="green", tells=((2, "amber"),))
sheet = Image.new("RGBA", (1024, 1024), (8, 10, 30, 255)); sheet.alpha_composite(icons); sheet.convert("RGB").save(f"{OUT}/preview_icons.png")
print("done ->", OUT)
