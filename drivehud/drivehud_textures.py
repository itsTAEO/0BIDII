#!/usr/bin/env python3
"""
DriveHUD v0.5 texture generator — 11th-gen Honda Civic Si cluster, matched to
"Steering Wheel and Digital Cluster in the Honda Civic SI" (Cars With Steve).
    python3 drivehud_textures.py out/
Cell math matches the LSL:  offset = (col+0.5)/cols - 0.5 ,  0.5 - (row+0.5)/rows
"""
import sys, os, math
from PIL import Image, ImageDraw, ImageFont, ImageFilter

OUT = sys.argv[1] if len(sys.argv) > 1 else "out"
os.makedirs(OUT, exist_ok=True)

# ---------- palette (sampled from the video) ----------
BG_TOP   = (0, 0, 0, 204)         # flat black, 80% opaque (20% transparent)
BG_BOT   = (0, 0, 0, 204)
FACE_TOP = (18, 19, 24, 204)      # flat gauge face, same transparency
FACE_BOT = (18, 19, 24, 204)
EDGE     = (120, 130, 150, 110)   # faint outer arc
TICK     = (235, 238, 245, 255)
TICK_MIN = (150, 156, 170, 255)
LABEL    = (165, 170, 182, 255)
WHITE    = (240, 242, 248, 255)
RED      = (232, 40, 36, 255)     # needle / redline
RED_GLOW = (232, 40, 36, 70)
AMBER    = (255, 178, 20, 255)
GREEN    = (40, 200, 90, 255)
GREY     = (110, 114, 126, 255)
DIM      = (52, 56, 68, 255)      # unlit LED / dash
SPORT    = (220, 30, 40, 255)
CLEAR    = (0, 0, 0, 0)

F_REG  = "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf"
F_BOOK = "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"
F_BOLD = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"
def font(p, s): return ImageFont.truetype(p, s)

def text_center(draw, xy, s, f, fill):
    l, t, r, b = draw.textbbox((0, 0), s, font=f)
    draw.text((xy[0] - (r - l) / 2 - l, xy[1] - (b - t) / 2 - t), s, font=f, fill=fill)
def sheet(size, cols, rows): return Image.new("RGBA", (size, size), CLEAR), size / cols, size / rows
def cell_box(i, cols, cw, ch):
    c, r = i % cols, i // cols
    return c * cw, r * ch, (c + 1) * cw, (r + 1) * ch
def polar(cx, cy, r, deg):
    a = math.radians(deg - 90); return (cx + r * math.cos(a), cy + r * math.sin(a))
def vgrad(w, h, top, bot):
    im = Image.new("RGBA", (w, h)); d = ImageDraw.Draw(im)
    for y in range(h):
        t = y / max(1, h - 1)
        d.line([(0, y), (w, y)], fill=tuple(int(top[i] + (bot[i] - top[i]) * t) for i in range(4)))
    return im

# ---------- geometry shared with LSL ----------
PW, PH = 1024, 512
LG = (250, 250); RG = (774, 250); GR = 180
SWEEP_START, SWEEP = -135, 270

# =====================================================================
# 1. PANEL  (normal/sport × mph/kmh)
# =====================================================================
def draw_gauge(big, S, c, r, labels, f, redband=None, accent=None):
    d = ImageDraw.Draw(big)
    cx, cy = c[0] * S, c[1] * S; r *= S
    face = vgrad(int(2 * r), int(2 * r), FACE_TOP, FACE_BOT)
    m = Image.new("L", face.size, 0); ImageDraw.Draw(m).ellipse((0, 0, face.width - 1, face.height - 1), fill=255)
    big.paste(face, (int(cx - r), int(cy - r)), m)
    if accent:
        d.arc((cx - r + 4 * S, cy - r + 4 * S, cx + r - 4 * S, cy + r - 4 * S), SWEEP_START - 90, SWEEP_START + SWEEP - 90, fill=accent, width=3 * S)
    if redband:
        a0 = SWEEP_START + SWEEP * redband[0] - 90; a1 = SWEEP_START + SWEEP * redband[1] - 90
        d.arc((cx - r + 6 * S, cy - r + 6 * S, cx + r - 6 * S, cy + r - 6 * S), a0, a1, fill=RED, width=2 * S)
        ri = r * 0.86
        d.arc((cx - ri, cy - ri, cx + ri, cy + ri), a0, a1, fill=RED, width=5 * S)
    n = len(labels)
    for i in range(n):
        frac = i / (n - 1); deg = SWEEP_START + SWEEP * frac
        d.line([polar(cx, cy, r - 10 * S, deg), polar(cx, cy, r - 22 * S, deg)], fill=TICK, width=int(2.2 * S))
        text_center(d, polar(cx, cy, r * 0.74, deg), labels[i], f, WHITE)
        if i < n - 1:
            for k in (1, 2, 3):
                sdeg = SWEEP_START + SWEEP * (frac + k / 4 / (n - 1))
                ln = 8 if k == 2 else 5
                d.line([polar(cx, cy, r - 10 * S, sdeg), polar(cx, cy, r - (10 + ln) * S, sdeg)], fill=TICK_MIN, width=int(1.2 * S))

def make_panel(metric, sport):
    im = Image.new("RGBA", (PW, PH), CLEAR)
    bg = vgrad(PW, PH, BG_TOP, BG_BOT)
    mask = Image.new("L", (PW, PH), 0); ImageDraw.Draw(mask).rounded_rectangle((0, 0, PW - 1, PH - 1), radius=40, fill=255)
    im.paste(bg, (0, 0), mask)

    S = 3
    big = Image.new("RGBA", (PW * S, PH * S), CLEAR)
    f_num = font(F_REG, 34 * S); f_num_s = font(F_REG, 22 * S)
    accent = SPORT if sport else None
    draw_gauge(big, S, LG, GR, [str(i) for i in range(9)], f_num, redband=(6.7 / 8, 1.0), accent=accent)
    labels = [str(i) for i in range(0, 261, 20)] if metric else [str(i) for i in range(0, 161, 20)]
    draw_gauge(big, S, RG, GR, labels, f_num_s if metric else f_num, accent=accent)
    bd = ImageDraw.Draw(big)
    # tach center divider above the clock
    bd.line([((LG[0] - 62) * S, 306 * S), ((LG[0] + 62) * S, 306 * S)], fill=(90, 96, 112, 200), width=1 * S)
    big = big.resize((PW, PH), Image.LANCZOS)
    im.paste(big, (0, 0), big)

    d = ImageDraw.Draw(im)
    f_tiny = font(F_REG, 13); f_small = font(F_REG, 17); f_mode = font(F_BOOK, 17)
    text_center(d, (LG[0] + 22, LG[1] + 138), "x1000\nr/min", f_tiny, LABEL)
    text_center(d, (RG[0] - 10, RG[1] + 142), "km/h" if metric else "mph", f_tiny, LABEL)

    def dashes(x, top, bottom, lab_top, lab_bot):
        for i in range(10):
            y = bottom - (bottom - top) * i / 9
            d.rounded_rectangle((x - 9, y - 3, x + 9, y + 3), radius=2, fill=DIM)
        text_center(d, (x + 14, top - 16), lab_top, f_small, WHITE)
        text_center(d, (x + 14, bottom + 16), lab_bot, f_small, WHITE)
    dashes(30, 140, 360, "H", "C")
    dashes(994, 140, 360, "F", "E")
    tx, ty = 54, 250   # thermometer
    d.rounded_rectangle((tx - 3, ty - 16, tx + 3, ty + 8), radius=3, outline=LABEL, width=2)
    d.ellipse((tx - 6, ty + 4, tx + 6, ty + 16), outline=LABEL, width=2)
    d.line([(tx - 12, ty - 6), (tx - 7, ty - 6)], fill=LABEL, width=2); d.line([(tx - 12, ty + 1), (tx - 7, ty + 1)], fill=LABEL, width=2)
    px_, py_ = 970, 250   # fuel pump
    d.rounded_rectangle((px_ - 9, py_ - 14, px_ + 5, py_ + 14), radius=2, outline=LABEL, width=2)
    d.line([(px_ + 5, py_ - 8), (px_ + 11, py_ - 8), (px_ + 11, py_ + 6)], fill=LABEL, width=2)
    d.line([(px_ - 12, py_ + 14), (px_ + 8, py_ + 14)], fill=LABEL, width=2)

    d.rounded_rectangle((370, 8, 654, 36), radius=14, fill=(18, 19, 24, 204))   # LED slot

    text_center(d, (300, 452), "°C", f_small, WHITE)
    mode = "SPORT" if sport else "NORMAL"
    text_center(d, (690, 452), mode, f_mode, SPORT if sport else WHITE)
    ix, iy = 752, 452
    d.rounded_rectangle((ix - 9, iy - 11, ix + 9, iy + 11), radius=4, outline=GREEN, width=2)
    text_center(d, (ix, iy), "B", font(F_BOLD, 12), GREEN)
    d.line([(462, 226), (562, 226)], fill=(70, 76, 92, 200), width=1)
    d.line([(462, 318), (562, 318)], fill=(70, 76, 92, 200), width=1)
    text_center(d, (512, 414), "SIM", f_tiny, LABEL)
    return im

for metric in (False, True):
    for sport in (False, True):
        make_panel(metric, sport).save(f"{OUT}/dh_panel_" + ("kmh" if metric else "mph") + ("_sport" if sport else "") + ".png")

# =====================================================================
# 2. NEEDLE — thin red with glow, r 0.60..0.955 of prim half-width (400px prim over 360px gauge)
# =====================================================================
S = 2
needle = Image.new("RGBA", (512 * S, 512 * S), CLEAR); nd = ImageDraw.Draw(needle)
cx = cy = 256 * S
r_in, r_out = int(0.50 * 256 * S), int(0.87 * 256 * S)
glow = Image.new("RGBA", needle.size, CLEAR); gd = ImageDraw.Draw(glow)
gd.polygon([(cx - 5 * S, cy - r_in), (cx + 5 * S, cy - r_in), (cx + 2 * S, cy - r_out), (cx - 2 * S, cy - r_out)], fill=RED_GLOW)
nd.polygon([(cx - 3 * S, cy - r_in), (cx + 3 * S, cy - r_in), (cx + 1 * S, cy - r_out), (cx - 1 * S, cy - r_out)], fill=RED)
needle = needle.resize((512, 512), Image.LANCZOS); needle.save(f"{OUT}/dh_needle.png")

# =====================================================================
# 3. DIGITS 512x512 4x4 — regular weight like the Honda cluster
# =====================================================================
DIGITS = list("0123456789") + ["", ".", "-", "°", ":", "%"]
digits, cw, ch = sheet(512, 4, 4); dd = ImageDraw.Draw(digits)
f_dig = font(F_REG, 400)
boxes = [dd.textbbox((0, 0), s, font=f_dig) for s in "0123456789"]
gw = max(b[2] - b[0] for b in boxes); gh = max(b[3] - b[1] for b in boxes); gtop = min(b[1] for b in boxes)
PADX, PADY = 16, 8
for i, s in enumerate(DIGITS):
    if s == "": continue
    x0, y0, x1, y1 = cell_box(i, 4, cw, ch)
    if s == ".":
        r = 9; dd.ellipse((x0 + cw / 2 - r, y1 - PADY - 2 * r, x0 + cw / 2 + r, y1 - PADY), fill=WHITE); continue
    tmp = Image.new("RGBA", (gw + 40, gh + 40), CLEAR); td = ImageDraw.Draw(tmp)
    b = td.textbbox((0, 0), s, font=f_dig)
    td.text((20 + (gw - (b[2] - b[0])) / 2 - b[0], 20 - gtop), s, font=f_dig, fill=WHITE)
    tmp = tmp.crop((20, 20, 20 + gw, 20 + gh))
    if s in "-°:%":
        tmp = tmp.crop(tmp.getbbox())
        sc = min((cw - 2 * PADX) / tmp.width, (ch - 2 * PADY) / tmp.height) * (0.5 if s in "-:" else 0.62)
        tmp = tmp.resize((max(1, int(tmp.width * sc)), max(1, int(tmp.height * sc))), Image.LANCZOS)
        y = y0 + PADY + 6 if s == "°" else y0 + ch / 2 - tmp.height / 2
        digits.paste(tmp, (int(x0 + cw / 2 - tmp.width / 2), int(y)), tmp); continue
    tmp = tmp.resize((int(cw - 2 * PADX), int(ch - 2 * PADY)), Image.LANCZOS)   # fill the cell (slight widen, like Honda's digits)
    digits.paste(tmp, (int(x0 + PADX), int(y0 + PADY)), tmp)
digits.save(f"{OUT}/dh_digits.png")
DIG_INDEX = {s: i for i, s in enumerate(DIGITS)}

# =====================================================================
# 4. LABELS 1024x512, 4x8 (256x64) — units + cardinals
# =====================================================================
LABELS = ["km/h", "mph", "km", "mi", "m", "ft", "", "ARRIVED", "N", "NE", "E", "SE", "S", "SW", "W", "NW"]
labels = Image.new("RGBA", (1024, 512), CLEAR); ld = ImageDraw.Draw(labels)
f_lab = font(F_REG, 40)
for i, s in enumerate(LABELS):
    if s: text_center(ld, ((i % 4) * 256 + 128, (i // 4) * 64 + 30), s, f_lab, WHITE)
labels.save(f"{OUT}/dh_labels.png")
LAB_INDEX = {s: i for i, s in enumerate(LABELS)}

# =====================================================================
# 5. GEARS 512x512 4x4 — P R N D 1-6 (script tints amber like Honda)
# =====================================================================
GEARS = list("PRND123456") + [""]
gears, cw, ch = sheet(512, 4, 4); gd = ImageDraw.Draw(gears)
f_gear = font(F_REG, 104)
for i, s in enumerate(GEARS):
    if s:
        x0, y0, x1, y1 = cell_box(i, 4, cw, ch); text_center(gd, ((x0 + x1) / 2, (y0 + y1) / 2 - 4), s, f_gear, WHITE)
gears.save(f"{OUT}/dh_gears.png")

# =====================================================================
# 6. ARROWS 512x512 4x4
# =====================================================================
arrows, cw, ch = sheet(512, 4, 4)
def arrow(i, bend):
    x0, y0, x1, y1 = cell_box(i, 4, cw, ch); S = 4
    layer = Image.new("RGBA", (int(cw) * S, int(ch) * S), CLEAR); g = ImageDraw.Draw(layer)
    c = cw * S / 2; W = 18 * S
    a = math.radians(bend); dx, dy = math.sin(a), -math.cos(a); sharp = abs(bend) > 100
    start = (c, ch * S - 20 * S); elbow = (c, c - 22 * S) if sharp else (c, c + 14 * S)
    leg = 40 * S if abs(bend) < 1 else 38 * S if sharp else 26 * S
    end = (elbow[0] + dx * leg, elbow[1] + dy * leg)
    g.line([start, elbow, end], fill=WHITE, width=W, joint="curve")
    for p in (start, elbow, end): g.ellipse((p[0] - W / 2, p[1] - W / 2, p[0] + W / 2, p[1] + W / 2), fill=WHITE)
    hl, hw = 28 * S, 26 * S; tip = (end[0] + dx * hl, end[1] + dy * hl); px, py = -dy, dx
    g.polygon([tip, (end[0] + px * hw, end[1] + py * hw), (end[0] - px * hw, end[1] - py * hw)], fill=WHITE)
    arrows.paste(layer.resize((int(cw), int(ch)), Image.LANCZOS), (int(x0), int(y0)))
for i, b in enumerate([0, -30, 30, -90, 90, -135, 135]): arrow(i, b)
g = ImageDraw.Draw(arrows)
x0, y0, x1, y1 = cell_box(7, 4, cw, ch); c = cw / 2
g.line([(x0 + c + 26, y0 + ch - 22), (x0 + c + 26, y0 + c)], fill=WHITE, width=20)
g.arc((x0 + c - 36, y0 + c - 36, x0 + c + 36, y0 + c + 36), 180, 360, fill=WHITE, width=20)
g.line([(x0 + c - 26, y0 + c), (x0 + c - 26, y0 + c + 30)], fill=WHITE, width=20)
g.polygon([(x0 + c - 26, y0 + c + 62), (x0 + c - 56, y0 + c + 22), (x0 + c + 4, y0 + c + 22)], fill=WHITE)
x0, y0, x1, y1 = cell_box(8, 4, cw, ch); pc = (x0 + c, y0 + c - 14)
g.ellipse((pc[0] - 40, pc[1] - 40, pc[0] + 40, pc[1] + 40), fill=WHITE)
g.polygon([(pc[0] - 30, pc[1] + 26), (pc[0] + 30, pc[1] + 26), (pc[0], pc[1] + 74)], fill=WHITE)
g.ellipse((pc[0] - 16, pc[1] - 16, pc[0] + 16, pc[1] + 16), fill=FACE_BOT)
x0, y0, x1, y1 = cell_box(9, 4, cw, ch); g.ellipse((x0 + 14, y0 + 14, x1 - 14, y1 - 14), fill=WHITE)
arrows.save(f"{OUT}/dh_arrows.png")

# =====================================================================
# 6b. CARDINALS 512x512 4x4 — big regular-weight N NE E SE S SW W NW
# =====================================================================
CARDS = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"]
cards, cw, ch = sheet(512, 4, 4); cd = ImageDraw.Draw(cards)
for i, s_ in enumerate(CARDS):
    x0, y0, x1, y1 = cell_box(i, 4, cw, ch)
    f_c = font(F_REG, 96 if len(s_) == 1 else 74)
    text_center(cd, ((x0 + x1) / 2, (y0 + y1) / 2 - 4), s_, f_c, WHITE)
cards.save(f"{OUT}/dh_card.png")

# =====================================================================
# 6c. COMPASS RING 512x512 — tick ring with red N notch; rotated by the script
# =====================================================================
S = 2
ring = Image.new("RGBA", (512 * S, 512 * S), CLEAR); rd = ImageDraw.Draw(ring)
rc = 256 * S; rr = 236 * S
rd.ellipse((rc - rr, rc - rr, rc + rr, rc + rr), outline=(140, 148, 168, 170), width=2 * S)
for deg in range(0, 360, 10):
    major = deg % 90 == 0
    r0 = rr - 3 * S; r1 = rr - (26 if major else 14) * S
    col = RED if deg == 0 else (TICK if major else TICK_MIN)
    rd.line([polar(rc, rc, r0, deg), polar(rc, rc, r1, deg)], fill=col, width=(6 if deg == 0 else 4 if major else 2) * S)
rd.polygon([polar(rc, rc, rr - 30 * S, 0), polar(rc, rc, rr - 6 * S, -5), polar(rc, rc, rr - 6 * S, 5)], fill=RED)
ring = ring.resize((512, 512), Image.LANCZOS); ring.save(f"{OUT}/dh_ring.png")

# =====================================================================
# 7. MESSAGES 1024x512, 2x8 (512x64)
# =====================================================================
MSGS = [
    ("", WHITE), ("Region border ahead", AMBER), ("REGION BORDER NOW", RED), ("Sim lag detected", AMBER),
    ("Waypoint reached", GREEN), ("Not in a vehicle", GREY), ("Waypoint set", WHITE), ("Low fuel — refuel soon", AMBER),
    ("OUT OF FUEL — engine stalled", RED), ("Engine overheating", RED), ("Oil pressure low", RED), ("Check tire pressure", AMBER),
    ("Collision detected", RED), ("Pothole — suspension hit", AMBER), ("LIMP MODE — engine damaged", RED), ("Service due: oil change", AMBER),
]
msgs = Image.new("RGBA", (1024, 512), CLEAR); md = ImageDraw.Draw(msgs); f_msg = font(F_REG, 34)
for i, (txt, col) in enumerate(MSGS):
    if not txt: continue
    c, r = i % 2, i // 2; cx0, cy0 = c * 512 + 256, r * 64 + 32
    if col in (AMBER, RED):
        l, t, rr, b = md.textbbox((0, 0), txt, font=f_msg); ix = cx0 - (rr - l) / 2 - 30
        md.polygon([(ix, cy0 - 16), (ix - 16, cy0 + 12), (ix + 16, cy0 + 12)], fill=col)
        md.line([(ix, cy0 - 6), (ix, cy0 + 3)], fill=BG_BOT, width=3); md.ellipse((ix - 2, cy0 + 6, ix + 2, cy0 + 10), fill=BG_BOT)
        text_center(md, (cx0 + 18, cy0), txt, f_msg, col)
    else: text_center(md, (cx0, cy0), txt, f_msg, col)
msgs.save(f"{OUT}/dh_msgs.png")

# =====================================================================
# 7b. TELLTALES 1024x512, 4x8
# =====================================================================
TELLS = ["", "FUEL", "OIL LIFE", "OIL PRESS", "TEMP", "TPMS", "BRAKE", "CHECK ENGINE", "DAMAGE", "LIMP", "ENGINE OFF", "SHIFT"]
tells = Image.new("RGBA", (1024, 512), CLEAR); tdw = ImageDraw.Draw(tells); f_tell = font(F_BOLD, 26)
for i, s in enumerate(TELLS):
    if not s: continue
    c, r = i % 4, i // 4; x0, y0 = c * 256, r * 64
    tdw.rounded_rectangle((x0 + 6, y0 + 6, x0 + 250, y0 + 58), radius=18, outline=WHITE, width=4)
    text_center(tdw, (x0 + 128, y0 + 31), s, f_tell, WHITE)
tells.save(f"{OUT}/dh_tell.png")
tells_img = tells

# =====================================================================
# 8. SIDE-GAUGE FILL 512x512 4x4 — up to 10 lit dashes, 16 levels
# =====================================================================
bars, cw, ch = sheet(512, 4, 4); bd = ImageDraw.Draw(bars)
for lvl in range(16):
    x0, y0, x1, y1 = cell_box(lvl, 4, cw, ch)
    for i in range(round(lvl / 15 * 10)):
        y = (y1 - 6) - (ch - 12) * i / 9
        bd.rounded_rectangle((x0 + 12, y - 3, x1 - 12, y + 3), radius=2, fill=WHITE)
bars.save(f"{OUT}/dh_bars.png")

# =====================================================================
# 9. SHIFT LEDS 1024x512, 2x8 (512x64) — 12 dimples, levels 0..12 lit (green → amber → red)
# =====================================================================
leds = Image.new("RGBA", (1024, 512), CLEAR); ldd = ImageDraw.Draw(leds)
for lvl in range(13):
    c, r = lvl % 2, lvl // 2; x0, y0 = c * 512, r * 64
    for i in range(12):
        x = x0 + 40 + i * 39.5; y = y0 + 32
        col = DIM
        if i < lvl: col = GREEN if i < 6 else AMBER if i < 10 else RED
        ldd.ellipse((x - 10, y - 10, x + 10, y + 10), fill=col)
leds.save(f"{OUT}/dh_leds.png")

# =====================================================================
# PREVIEW — positions = LSL LAYOUT
# =====================================================================
def cell_img(sh, i, cols, rows):
    w, h = sh.width / cols, sh.height / rows; c, r = i % cols, i // cols
    return sh.crop((int(c * w), int(r * h), int((c + 1) * w), int((r + 1) * h)))
def paste_center(dst, img, cx, cy, w, h, tint=None):
    im = img.resize((int(w), int(h)), Image.LANCZOS)
    if tint:
        a = im.split()[3]; im = Image.composite(Image.new("RGBA", im.size, tint), Image.new("RGBA", im.size, CLEAR), a)
    dst.paste(im, (int(cx - w / 2), int(cy - h / 2)), im)
def digits_at(dst, s, cells, xs, y, w, h, tint=None):
    s = s.rjust(cells)[-cells:]
    for ch_, xc in zip(s, xs): paste_center(dst, cell_img(digits, DIG_INDEX.get(ch_, 10), 4, 4), xc, y, w, h, tint)
def needle_at(dst, c, frac):
    paste_center(dst, needle.rotate(-(SWEEP_START + SWEEP * frac), resample=Image.BICUBIC), c[0], c[1], 400, 400)
def card(hdg): return ["N","NE","E","SE","S","SW","W","NW"][int((hdg + 22.5) // 45) % 8]

def preview(name, metric=False, sport=False, speed="0", rpm=0.11, msg=5, gear="P", hdg=315, arrow_i=10, dist="", dunit="",
            odo="9704.2", coolant="22", temp_lvl=1, temp_tint=(90, 160, 255, 255), fuel_lvl=11, dil="1.00",
            region="Bay City - Moloch\nRoute 66 Rest Stop", speed_tint=None, tells=(), leds_lvl=0, clock="12:27"):
    im = make_panel(metric, sport)
    spd = float(speed); needle_at(im, LG, rpm); needle_at(im, RG, spd / (260 if metric else 160))
    paste_center(im, cell_img(leds, leds_lvl, 2, 8), 512, 22, 264, 33)
    digits_at(im, speed, 3, [464, 512, 560], 118, 46, 72, speed_tint)
    paste_center(im, cell_img(labels, LAB_INDEX["km/h" if metric else "mph"], 4, 8), 512, 168, 88, 22)
    paste_center(im, cell_img(arrows, arrow_i, 4, 4), LG[0], 190, 76, 76)
    digits_at(im, dist, 4, [LG[0] - 45, LG[0] - 15, LG[0] + 15, LG[0] + 45], 254, 28, 40)
    paste_center(im, cell_img(labels, LAB_INDEX.get(dunit, 6), 4, 8), LG[0], 288, 88, 22)
    digits_at(im, clock, 5, [LG[0] - 48, LG[0] - 24, LG[0], LG[0] + 24, LG[0] + 48], 330, 22, 34)
    paste_center(im, cell_img(msgs, msg, 2, 8), RG[0], 178, 220, 28)
    paste_center(im, ring.rotate(hdg, resample=Image.BICUBIC), RG[0], 280, 118, 118)
    paste_center(im, cell_img(cards, CARDS.index(card(hdg)), 4, 4), RG[0], 279, 54, 54)
    digits_at(im, f"{hdg:03d}°", 4, [RG[0] - 33, RG[0] - 11, RG[0] + 11, RG[0] + 33], 352, 22, 28, LABEL)
    d = ImageDraw.Draw(im); f_ft = font(F_REG, 17); y = 250
    for ln in region.split("\n"): text_center(d, (512, y), ln, f_ft, LABEL); y += 22
    paste_center(im, cell_img(gears, "PRND123456".index(gear) if gear else 10, 4, 4), 512, 352, 50, 50, AMBER)
    digits_at(im, dil, 4, [479, 501, 523, 545], 394, 20, 30)
    paste_center(im, cell_img(bars, temp_lvl, 4, 4), 30, 250, 24, 230, temp_tint)
    paste_center(im, cell_img(bars, fuel_lvl, 4, 4), 994, 250, 24, 230, WHITE)
    digits_at(im, coolant, 3, [222, 246, 270], 452, 22, 34)
    digits_at(im, odo, 6, [790, 814, 838, 862, 886, 910], 452, 22, 34)
    paste_center(im, cell_img(labels, LAB_INDEX["km" if metric else "mi"], 4, 8), 962, 452, 60, 15)
    for k, (ti, tc) in enumerate(tells): paste_center(im, cell_img(tells_img, ti, 4, 8), 112 + 100 * k, 490, 100, 26, tc)
    bg = vgrad(PW + 80, PH + 80, (120, 150, 190, 255), (60, 90, 70, 255)); bg.paste(im, (40, 40), im)
    bg.save(f"{OUT}/{name}.png")

preview("preview_parked", tells=((10, GREY),))
preview("preview_driving", metric=True, speed="63", rpm=0.42, msg=0, gear="4", hdg=272, arrow_i=4, dist="1.2", dunit="km",
        coolant="88", temp_lvl=8, temp_tint=WHITE, fuel_lvl=9, dil="0.98", region="Kama City\nWaterfront Drive", leds_lvl=5, clock="12:29")
preview("preview_warning", sport=True, speed="104", rpm=0.80, msg=2, gear="5", hdg=180, arrow_i=0, dist="2.1", dunit="mi",
        coolant="118", temp_lvl=15, temp_tint=RED, fuel_lvl=2, dil="0.71", region="Nautilus - Halcyon", speed_tint=RED,
        tells=((1, AMBER), (4, RED), (5, AMBER), (8, AMBER), (9, RED)), leds_lvl=12, clock="12:31")
print("done ->", OUT)
