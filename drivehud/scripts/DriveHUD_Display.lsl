// =====================================================================
//  DRIVE HUD v0.5  —  DISPLAY script  (goes in the HUD root prim, next to DriveHUD_Engine)
//
//  This script only DRAWS. It knows nothing about fuel, damage, etc.
//  The Engine script sends it one state string per tick over a link message
//  (channel 100) and it moves needles / flips sprites. It sends touches back
//  on channel 200 and takes layout commands on channel 300.
//
//  11th-gen Civic Si cluster: shift-light LED bar top | tach (nav + clock in
//  center) | digital speed, region, gear, sim dilation | speedo (message +
//  compass in center) | H/C coolant and F/E fuel dash gauges | coolant °C,
//  drive mode + odometer bottom | telltale strip along the bottom edge.
// =====================================================================

// ---------- ORIENTATION FLAGS (flip ONE at a time if something looks wrong) ----------
integer MIRROR_POS = FALSE;   // whole layout mirrored left<->right
integer MIRROR_TEX = FALSE;   // digits are mirror-image glyphs
float   ROT_SIGN   = 1.0;     // needles sweep the wrong way → -1.0
float   FRONT      = 1.0;     // you only see the panel, no digits → -1.0

// ---------- ARTWORK ----------
float PANEL_W = 0.48;   // HUD units at scale 1.0 (art is 1024 px wide)
float PANEL_H = 0.24;   //                        (art is 512 px tall)
// NOTE: SL prims can't be smaller than 0.01 m → nothing in LAYOUT under ~22 px.
string TEX_PANEL_MPH = "dh_panel_mph";
string TEX_PANEL_KMH = "dh_panel_kmh";
string TEX_PANEL_MPH_S = "dh_panel_mph_sport";
string TEX_PANEL_KMH_S = "dh_panel_kmh_sport";
string TEX_LEDS   = "dh_leds";      // 2x8: shift-light bar, 13 levels
string TEX_CARD   = "dh_card";      // 4x4: N NE E SE S SW W NW
string TEX_RING   = "dh_ring";      // compass tick ring, rotated by heading
string TEX_NEEDLE = "dh_needle";
string TEX_DIGITS = "dh_digits";    // 4x4: 0-9 blank . - ° : %
string TEX_LABELS = "dh_labels";    // 4x8: km/h mph km mi m ft blank ARRIVED
string TEX_GEARS  = "dh_gears";     // 4x4: P R N D 1 2 3 4 5 6 blank
string TEX_ARROWS = "dh_arrows";    // 4x4: turn hints, 8 pin, 9 dot
string TEX_MSGS   = "dh_msgs";      // 2x8: messages
string TEX_BARS   = "dh_bars";      // 4x4: 16 bar levels
string TEX_TELL   = "dh_tell";      // 4x8: telltale pills

integer LBL_KMH = 0; integer LBL_MPH = 1; integer LBL_KM = 2; integer LBL_MI = 3;
integer LBL_M = 4;   integer LBL_FT = 5;  integer LBL_BLANK = 6; integer LBL_ARRIVED = 7;
integer ARW_DOT = 9; integer ARW_BLANK = 10;

float SWEEP_START = -135.0;   // needle angle at zero (deg, clockwise from up)
float SWEEP = 270.0;

// LAYOUT — name, center x, center y, width, height, texture, cols, rows  (pixels of the 1024x512 panel art)
list LAYOUT = [
    "lneedle", 250.0, 250.0, 400.0, 400.0, "dh_needle", 1, 1,
    "rneedle", 774.0, 250.0, 400.0, 400.0, "dh_needle", 1, 1,
    "leds",    512.0,  22.0, 264.0,  33.0, "dh_leds",   2, 8,
    "s1",      464.0, 118.0,  46.0,  72.0, "dh_digits", 4, 4,
    "s2",      512.0, 118.0,  46.0,  72.0, "dh_digits", 4, 4,
    "s3",      560.0, 118.0,  46.0,  72.0, "dh_digits", 4, 4,
    "sunit",   512.0, 168.0,  88.0,  22.0, "dh_labels", 4, 8,
    "narrow",  250.0, 190.0,  76.0,  76.0, "dh_arrows", 4, 4,
    "n1",      205.0, 254.0,  28.0,  40.0, "dh_digits", 4, 4,
    "n2",      235.0, 254.0,  28.0,  40.0, "dh_digits", 4, 4,
    "n3",      265.0, 254.0,  28.0,  40.0, "dh_digits", 4, 4,
    "n4",      295.0, 254.0,  28.0,  40.0, "dh_digits", 4, 4,
    "nunit",   250.0, 288.0,  88.0,  22.0, "dh_labels", 4, 8,
    "c1",      202.0, 330.0,  22.0,  34.0, "dh_digits", 4, 4,
    "c2",      226.0, 330.0,  22.0,  34.0, "dh_digits", 4, 4,
    "c3",      250.0, 330.0,  22.0,  34.0, "dh_digits", 4, 4,
    "c4",      274.0, 330.0,  22.0,  34.0, "dh_digits", 4, 4,
    "c5",      298.0, 330.0,  22.0,  34.0, "dh_digits", 4, 4,
    "msg",     774.0, 178.0, 220.0,  28.0, "dh_msgs",   2, 8,
    "ring",    774.0, 280.0, 118.0, 118.0, "dh_ring",   1, 1,
    "hcard",   774.0, 279.0,  54.0,  54.0, "dh_card",   4, 4,
    "h1",      741.0, 352.0,  22.0,  28.0, "dh_digits", 4, 4,
    "h2",      763.0, 352.0,  22.0,  28.0, "dh_digits", 4, 4,
    "h3",      785.0, 352.0,  22.0,  28.0, "dh_digits", 4, 4,
    "h4",      807.0, 352.0,  22.0,  28.0, "dh_digits", 4, 4,
    "region",  512.0, 296.0,  22.0,  22.0, "",          1, 1,
    "gear",    512.0, 352.0,  50.0,  50.0, "dh_gears",  4, 4,
    "d1",      479.0, 394.0,  22.0,  32.0, "dh_digits", 4, 4,
    "d2",      501.0, 394.0,  22.0,  32.0, "dh_digits", 4, 4,
    "d3",      523.0, 394.0,  22.0,  32.0, "dh_digits", 4, 4,
    "d4",      545.0, 394.0,  22.0,  32.0, "dh_digits", 4, 4,
    "barl",     30.0, 250.0,  24.0, 230.0, "dh_bars",   4, 4,
    "barr",    994.0, 250.0,  24.0, 230.0, "dh_bars",   4, 4,
    "e1",      222.0, 452.0,  22.0,  34.0, "dh_digits", 4, 4,
    "e2",      246.0, 452.0,  22.0,  34.0, "dh_digits", 4, 4,
    "e3",      270.0, 452.0,  22.0,  34.0, "dh_digits", 4, 4,
    "t1",      790.0, 452.0,  22.0,  34.0, "dh_digits", 4, 4,
    "t2",      814.0, 452.0,  22.0,  34.0, "dh_digits", 4, 4,
    "t3",      838.0, 452.0,  22.0,  34.0, "dh_digits", 4, 4,
    "t4",      862.0, 452.0,  22.0,  34.0, "dh_digits", 4, 4,
    "t5",      886.0, 452.0,  22.0,  34.0, "dh_digits", 4, 4,
    "t6",      910.0, 452.0,  22.0,  34.0, "dh_digits", 4, 4,
    "tunit",   966.0, 452.0,  88.0,  22.0, "dh_labels", 4, 8,
    "tl1",     112.0, 490.0, 100.0,  26.0, "dh_tell",   4, 8,
    "tl2",     212.0, 490.0, 100.0,  26.0, "dh_tell",   4, 8,
    "tl3",     312.0, 490.0, 100.0,  26.0, "dh_tell",   4, 8,
    "tl4",     412.0, 490.0, 100.0,  26.0, "dh_tell",   4, 8,
    "tl5",     512.0, 490.0, 100.0,  26.0, "dh_tell",   4, 8,
    "tl6",     612.0, 490.0, 100.0,  26.0, "dh_tell",   4, 8,
    "tl7",     712.0, 490.0, 100.0,  26.0, "dh_tell",   4, 8,
    "tl8",     812.0, 490.0, 100.0,  26.0, "dh_tell",   4, 8,
    "tl9",     912.0, 490.0, 100.0,  26.0, "dh_tell",   4, 8
];
integer LAYOUT_STRIDE = 8;

// ---------- COLORS ----------
vector C_WHITE = <0.96, 0.96, 0.98>;
vector C_GREY  = <0.56, 0.56, 0.60>;
vector C_GREEN = <0.24, 0.82, 0.35>;
vector C_AMBER = <1.0, 0.70, 0.08>;
vector C_RED   = <0.92, 0.18, 0.16>;
vector C_BLUE  = <0.35, 0.63, 1.0>;
vector C_DIM   = <0.30, 0.30, 0.34>;

// ---------- LINK MESSAGE CHANNELS ----------
integer LM_STATE = 100;   // Engine -> Display : state string
integer LM_TOUCH = 200;   // Display -> Engine : "touch|<prim name>"
integer LM_CMD   = 300;   // Engine -> Display : "setup" | "layout" | "scale|1.2"

// ---------- STATE ----------
list  linkOf;
list  cellCache;
list  tintCache;      // [link, colorCode, ...]
integer metric = FALSE;
integer sport = FALSE;
float  scale = 1.0;
integer lastMinute = -1;
float  lastL = -999.0;
float  lastR = -999.0;
float  lastRing = -999.0;

// =====================================================================
//  LAYOUT / SETUP
// =====================================================================
integer L(string name)
{
    integer i = llListFindList(linkOf, [name]);
    if (i < 0) return -1;
    return llList2Integer(linkOf, i + 1);
}
integer layoutRow(string name)
{
    integer n = llGetListLength(LAYOUT);
    integer i;
    for (i = 0; i < n; i += LAYOUT_STRIDE)
        if (llList2String(LAYOUT, i) == name) return i;
    return -1;
}
string panelTex()
{
    if (metric) { if (sport) return TEX_PANEL_KMH_S; return TEX_PANEL_KMH; }
    if (sport) return TEX_PANEL_MPH_S; return TEX_PANEL_MPH;
}
vector px2pos(float cx, float cy, float xlayer)
{
    float y = (0.5 - cx / 1024.0) * PANEL_W * scale;
    if (MIRROR_POS) y = -y;
    return <xlayer, y, (0.5 - cy / 512.0) * PANEL_H * scale>;
}
vector px2size(float w, float h) { return <0.01, w / 1024.0 * PANEL_W * scale, h / 512.0 * PANEL_H * scale>; }

applyRole(integer link, integer row)
{
    string name = llList2String(LAYOUT, row);
    float cx = llList2Float(LAYOUT, row + 1);
    float cy = llList2Float(LAYOUT, row + 2);
    float w  = llList2Float(LAYOUT, row + 3);
    float h  = llList2Float(LAYOUT, row + 4);
    string tex = llList2String(LAYOUT, row + 5);
    integer cols = llList2Integer(LAYOUT, row + 6);
    integer rows = llList2Integer(LAYOUT, row + 7);
    float xl = 0.014 * FRONT;
    if (tex == TEX_NEEDLE || tex == TEX_RING) xl = 0.010 * FRONT;
    list p = [PRIM_NAME, name, PRIM_POS_LOCAL, px2pos(cx, cy, xl), PRIM_SIZE, px2size(w, h),
              PRIM_FULLBRIGHT, ALL_SIDES, TRUE, PRIM_GLOW, ALL_SIDES, 0.0,
              PRIM_BUMP_SHINY, ALL_SIDES, PRIM_SHINY_NONE, PRIM_BUMP_NONE, PRIM_TEXT, "", ZERO_VECTOR, 0.0];
    if (tex == "")
        p += [PRIM_COLOR, ALL_SIDES, ZERO_VECTOR, 0.0, PRIM_TEXTURE, ALL_SIDES, TEXTURE_BLANK, <1,1,0>, ZERO_VECTOR, 0.0];
    else
    {
        float rx = 1.0 / cols;  if (MIRROR_TEX) rx = -rx;
        p += [PRIM_COLOR, ALL_SIDES, C_WHITE, 1.0, PRIM_ALPHA_MODE, ALL_SIDES, PRIM_ALPHA_MODE_BLEND, 0,
              PRIM_TEXTURE, ALL_SIDES, tex, <rx, 1.0 / rows, 0>, ZERO_VECTOR, 0.0];
    }
    llSetLinkPrimitiveParamsFast(link, p);
}
applyRoot()
{
    llSetLinkPrimitiveParamsFast(LINK_ROOT, [PRIM_SIZE, <0.01, PANEL_W * scale, PANEL_H * scale>,
        PRIM_FULLBRIGHT, ALL_SIDES, TRUE, PRIM_GLOW, ALL_SIDES, 0.0, PRIM_COLOR, ALL_SIDES, <1,1,1>, 1.0,
        PRIM_ALPHA_MODE, ALL_SIDES, PRIM_ALPHA_MODE_BLEND, 0,
        PRIM_TEXTURE, ALL_SIDES, panelTex(), <1,1,0>, ZERO_VECTOR, 0.0, PRIM_TEXT, "", ZERO_VECTOR, 0.0]);
}
resetCaches() { cellCache = []; tintCache = []; lastL = -999.0; lastR = -999.0; lastRing = -999.0; lastMinute = -1; }

setup()
{
    if (!checkTextures()) return;
    integer n = llGetNumberOfPrims();
    integer roles = llGetListLength(LAYOUT) / LAYOUT_STRIDE;
    if (n - 1 < roles)
    {
        llOwnerSay("Need " + (string)roles + " child prims linked to the panel, found " + (string)(n - 1)
                   + ". Add " + (string)(roles - (n - 1)) + " more cubes, re-link (panel LAST), and run setup again.");
        return;
    }
    applyRoot();
    integer i;
    for (i = 2; i <= n; ++i)
    {
        integer r = i - 2;
        if (r < roles) applyRole(i, r * LAYOUT_STRIDE);
        else llSetLinkPrimitiveParamsFast(i, [PRIM_NAME, "spare", PRIM_COLOR, ALL_SIDES, ZERO_VECTOR, 0.0,
                                             PRIM_SIZE, <0.01, 0.01, 0.01>, PRIM_POS_LOCAL, <0, 0, -0.5>]);
    }
    findLinks(); resetCaches();
    llOwnerSay("Layout applied to " + (string)roles + " prims. Attach me as a HUD if you haven't.");
}
relayout()
{
    if (!checkTextures()) return;
    applyRoot();
    integer i; integer n = llGetListLength(linkOf);
    for (i = 0; i < n; i += 2)
    {
        integer row = layoutRow(llList2String(linkOf, i));
        if (row >= 0) applyRole(llList2Integer(linkOf, i + 1), row);
    }
    resetCaches();
}
findLinks()
{
    linkOf = [];
    integer n = llGetNumberOfPrims(); integer i;
    for (i = 2; i <= n; ++i)
    {
        string nm = llToLower(llStringTrim(llGetLinkName(i), STRING_TRIM));
        if (layoutRow(nm) >= 0) linkOf += [nm, i];
    }
}
integer checkTextures()
{
    list need = [TEX_PANEL_MPH, TEX_PANEL_KMH, TEX_PANEL_MPH_S, TEX_PANEL_KMH_S, TEX_LEDS, TEX_CARD, TEX_RING, TEX_NEEDLE, TEX_DIGITS, TEX_LABELS, TEX_GEARS, TEX_ARROWS, TEX_MSGS, TEX_BARS, TEX_TELL];
    integer ok = TRUE; integer i;
    for (i = 0; i < llGetListLength(need); ++i)
    {
        string t = llList2String(need, i);
        if (llGetInventoryType(t) != INVENTORY_TEXTURE) { llOwnerSay("Missing texture in panel contents: " + t); ok = FALSE; }
    }
    return ok;
}

// =====================================================================
//  SPRITE HELPERS
// =====================================================================
setCell(string name, integer idx)
{
    integer link = L(name);
    if (link < 1) return;
    integer ci = llListFindList(cellCache, [link]);
    if (ci >= 0)
    {
        if (llList2Integer(cellCache, ci + 1) == idx) return;
        cellCache = llListReplaceList(cellCache, [idx], ci + 1, ci + 1);
    }
    else cellCache += [link, idx];
    integer row = layoutRow(name);
    string tex   = llList2String(LAYOUT, row + 5);
    integer cols = llList2Integer(LAYOUT, row + 6);
    integer rows = llList2Integer(LAYOUT, row + 7);
    integer c = idx % cols; integer r = idx / cols;
    float rx = 1.0 / cols;  if (MIRROR_TEX) rx = -rx;
    llSetLinkPrimitiveParamsFast(link, [PRIM_TEXTURE, ALL_SIDES, tex, <rx, 1.0 / rows, 0>,
                                        <(c + 0.5) / cols - 0.5, 0.5 - (r + 0.5) / rows, 0>, 0.0]);
}
integer digitIndex(string ch)
{
    if (ch == "")  return 10;
    if (ch == ".") return 11;
    if (ch == "-") return 12;
    if (ch == "°") return 13;
    if (ch == ":") return 14;
    if (ch == "%") return 15;
    integer d = (integer)ch;
    if (d < 0 || d > 9) return 10;
    return d;
}
setDigits(string prefix, integer count, string s)
{
    integer len = llStringLength(s); integer i;
    for (i = 1; i <= count; ++i)
    {
        integer si = len - count + i - 1;
        string ch = "";
        if (si >= 0) ch = llGetSubString(s, si, si);
        setCell(prefix + (string)i, digitIndex(ch));
    }
}
vector codeColor(integer code)
{
    if (code == 1) return C_AMBER;
    if (code == 2) return C_RED;
    if (code == 3) return C_GREY;
    if (code == 4) return C_BLUE;
    if (code == 5) return C_GREEN;
    if (code == 6) return C_DIM;
    return C_WHITE;
}
// tint a prim by color code, cached
setTint(string name, integer code)
{
    integer link = L(name);
    if (link < 1) return;
    integer ci = llListFindList(tintCache, [link]);
    if (ci >= 0)
    {
        if (llList2Integer(tintCache, ci + 1) == code) return;
        tintCache = llListReplaceList(tintCache, [code], ci + 1, ci + 1);
    }
    else tintCache += [link, code];
    llSetLinkPrimitiveParamsFast(link, [PRIM_COLOR, ALL_SIDES, codeColor(code), 1.0]);
}
tintDigits(string prefix, integer count, integer code)
{
    integer i;
    for (i = 1; i <= count; ++i) setTint(prefix + (string)i, code);
}
setNeedle(string name, float frac)
{
    integer link = L(name);
    if (link < 1) return;
    if (frac < 0.0) frac = 0.0;  if (frac > 1.0) frac = 1.0;
    float rot = -(SWEEP_START + SWEEP * frac) * DEG_TO_RAD * ROT_SIGN;
    float rx = 1.0;  if (MIRROR_TEX) rx = -1.0;
    llSetLinkPrimitiveParamsFast(link, [PRIM_TEXTURE, ALL_SIDES, TEX_NEEDLE, <rx, 1.0, 0>, ZERO_VECTOR, rot]);
}

// ---------- formatting ----------
string pad3(integer d) { string s = (string)d; while (llStringLength(s) < 3) s = "0" + s; return s; }
string f1(float f) { string s = (string)f; integer dot = llSubStringIndex(s, "."); if (dot < 0) return s; return llGetSubString(s, 0, dot + 1); }
string f2(float f) { string s = (string)f; integer dot = llSubStringIndex(s, "."); if (dot < 0) return s; return llGetSubString(s, 0, dot + 2); }
list distParts(float m)   // -> [digits, label idx]
{
    if (metric)
    {
        if (m < 1000.0) return [(string)((integer)m), LBL_M];
        if (m < 100000.0) return [f1(m / 1000.0), LBL_KM];
        return [(string)((integer)(m / 1000.0)), LBL_KM];
    }
    float ft = m * 3.28084;
    if (ft < 1000.0) return [(string)((integer)ft), LBL_FT];
    float mi = m / 1609.344;
    if (mi < 100.0) return [f1(mi), LBL_MI];
    return [(string)((integer)mi), LBL_MI];
}

// =====================================================================
//  RENDER one state string from the Engine.
//  Fields (| separated):
//   0 mps  1 rpmFrac  2 gearIdx  3 hdg  4 arrowIdx  5 navMeters(-1 none,-2 arrived)
//   6 msgIdx  7 telltales "sprite/color,..."x9  8 tempC  9 fuelFrac  10 fuelColor
//   11 dil  12 odoMeters  13 speedColor  14 engineOn  15 metric  16 sport  17.. regionText
// =====================================================================
render(string st)
{
    list f = llParseStringKeepNulls(st, ["|"], []);
    float mps      = llList2Float(f, 0);
    float rpm      = llList2Float(f, 1);
    integer gear   = llList2Integer(f, 2);
    float hdg      = llList2Float(f, 3);
    integer arrow  = llList2Integer(f, 4);
    float navM     = llList2Float(f, 5);
    integer msg    = llList2Integer(f, 6);
    string tells   = llList2String(f, 7);
    float tempC    = llList2Float(f, 8);
    float fuel     = llList2Float(f, 9);
    integer fuelC  = llList2Integer(f, 10);
    float dil      = llList2Float(f, 11);
    float odo      = llList2Float(f, 12);
    integer spdC   = llList2Integer(f, 13);
    integer engOn  = llList2Integer(f, 14);
    integer met    = llList2Integer(f, 15);
    integer spt    = llList2Integer(f, 16);
    string region  = llDumpList2String(llList2List(f, 17, -1), "|");

    if (met != metric || spt != sport) { metric = met; sport = spt; applyRoot(); resetCaches(); }

    // digital speed + speedo needle
    integer spd; float sf;
    if (metric) { spd = (integer)llRound(mps * 3.6);     sf = mps * 3.6 / 260.0;     setCell("sunit", LBL_KMH); }
    else        { spd = (integer)llRound(mps * 2.23694); sf = mps * 2.23694 / 160.0; setCell("sunit", LBL_MPH); }
    setDigits("s", 3, (string)spd);
    tintDigits("s", 3, spdC);
    if (llFabs(sf - lastR) > 0.003) { setNeedle("rneedle", sf); lastR = sf; }

    // tach needle, gear (amber like Honda), shift-light bar
    if (llFabs(rpm - lastL) > 0.003) { setNeedle("lneedle", rpm); lastL = rpm; }
    setCell("gear", gear); setTint("gear", 1);
    integer lv = 0;
    if (engOn && rpm > 0.45) lv = (integer)((rpm - 0.45) / 0.37 * 12.0 + 0.5);
    if (lv > 12) lv = 12;  if (lv < 0) lv = 0;
    setCell("leds", lv);

    // clock (SL time, 12-hour) under the nav widget
    integer secs = (integer)llGetWallclock();
    integer minute = secs / 60;
    if (minute != lastMinute)
    {
        integer hh = (minute / 60) % 12; if (hh == 0) hh = 12;
        integer mm = minute % 60;
        string ms = (string)mm; if (mm < 10) ms = "0" + ms;
        setDigits("c", 5, (string)hh + ":" + ms);
        lastMinute = minute;
    }

    // compass: rotating tick ring (N notch points to true north), big cardinal, small grey degrees
    if (llFabs(hdg - lastRing) > 1.0)
    {
        integer lk = L("ring");
        float rx = 1.0;  if (MIRROR_TEX) rx = -1.0;
        if (lk > 0) llSetLinkPrimitiveParamsFast(lk, [PRIM_TEXTURE, ALL_SIDES, TEX_RING, <rx, 1.0, 0>, ZERO_VECTOR, hdg * DEG_TO_RAD * ROT_SIGN]);
        lastRing = hdg;
    }
    setCell("hcard", ((integer)((hdg + 22.5) / 45.0)) % 8);
    setDigits("h", 4, pad3((integer)llRound(hdg) % 360) + "°");
    tintDigits("h", 4, 3);

    // nav (tach center)
    setCell("narrow", arrow);
    if (navM < -1.5)      { setDigits("n", 4, ""); setCell("nunit", LBL_ARRIVED); }
    else if (navM < 0.0)  { setDigits("n", 4, ""); setCell("nunit", LBL_BLANK); }
    else { list dp = distParts(navM); setDigits("n", 4, llList2String(dp, 0)); setCell("nunit", llList2Integer(dp, 1)); }

    // message (speedo center)
    setCell("msg", msg);

    // telltales (bottom strip)
    list tl = llParseString2List(tells, [","], []);
    integer i;
    for (i = 0; i < 9; ++i)
    {
        list sc = llParseString2List(llList2String(tl, i), ["/"], []);
        integer sprite = llList2Integer(sc, 0);
        integer col = llList2Integer(sc, 1);
        if (col == 0) sprite = 0;
        setCell("tl" + (string)(i + 1), sprite);
        if (sprite) setTint("tl" + (string)(i + 1), col);
    }

    // coolant: segmented H/C gauge (40°C empty .. 130°C full) + digits bottom-left
    integer tl_ = (integer)((tempC - 40.0) / 90.0 * 15.0 + 0.5);
    if (tl_ < 0) tl_ = 0;  if (tl_ > 15) tl_ = 15;
    setCell("barl", tl_);
    if (tempC < 60.0) setTint("barl", 4); else if (tempC > 110.0) setTint("barl", 2); else setTint("barl", 0);
    setDigits("e", 3, (string)((integer)llRound(tempC)));

    // fuel F/E gauge
    integer fl = (integer)(fuel * 15.0 + 0.5);
    if (fl < 0) fl = 0;  if (fl > 15) fl = 15;
    setCell("barr", fl);
    setTint("barr", fuelC);

    // sim dilation
    setDigits("d", 4, f2(dil));

    // odometer (km or mi, 1 decimal, 6 cells)
    if (metric) { setDigits("t", 6, f1(odo / 1000.0));   setCell("tunit", LBL_KM); }
    else        { setDigits("t", 6, f1(odo / 1609.344)); setCell("tunit", LBL_MI); }

    // region / info text
    integer lr = L("region");
    if (lr > 0) llSetLinkPrimitiveParamsFast(lr, [PRIM_TEXT, region, C_GREY, 1.0]);
}

default
{
    state_entry()
    {
        findLinks();
        if (llGetListLength(linkOf) == 0)
            llOwnerSay("DISPLAY: no laid-out prims found. Link " + (string)(llGetListLength(LAYOUT) / LAYOUT_STRIDE)
                       + " cubes to this panel, then type /7 setup");
    }
    on_rez(integer p) { llResetScript(); }
    attach(key id) { if (id != NULL_KEY) resetCaches(); }
    changed(integer c)
    {
        if (c & CHANGED_LINK) { findLinks(); resetCaches(); }
        if (c & CHANGED_INVENTORY) checkTextures();
    }
    touch_start(integer n)
    {
        if (llDetectedKey(0) != llGetOwner()) return;
        integer link = llDetectedLinkNumber(0);
        string nm = "root";
        if (link != LINK_ROOT) nm = llToLower(llGetLinkName(link));
        llMessageLinked(LINK_THIS, LM_TOUCH, "touch|" + nm, "");
    }
    link_message(integer sender, integer num, string msg, key id)
    {
        if (num == LM_STATE) { render(msg); return; }
        if (num != LM_CMD) return;
        list p = llParseString2List(msg, ["|"], []);
        string c = llList2String(p, 0);
        if      (c == "setup")  setup();
        else if (c == "layout") relayout();
        else if (c == "scale")  { scale = llList2Float(p, 1); relayout(); }
        else if (c == "reset")  resetCaches();
    }
}
