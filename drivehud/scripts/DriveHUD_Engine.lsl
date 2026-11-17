// =====================================================================
//  DRIVE HUD v0.6  —  ENGINE script  (goes in the HUD root prim, next to DriveHUD_Display)
//
//  The vehicle simulation. Works in ANY car by watching your avatar's motion;
//  unlocks real collisions + hard enforcement when the car has DriveHUD_CarModule.
//
//  SIMULATES (per car, saved in LinksetData so it survives relog):
//   - fuel (tank sized so a full tank ≈ 6 h of cruising), oil life + oil level
//   - coolant temperature: cold start warm-up, thermostat, overheating when the
//     radiator is damaged or oil is low
//   - engine health → limp mode (speed cap) → dead engine
//   - body damage by zone (front/rear/left/right), suspension, brakes
//   - 4 tires: wear (front wears faster; rotate them), pressure, TPMS, flats
//   - odometer, engine hours, service intervals
//  LOGS: HTTP POST telemetry every few seconds + every event to LOG_URL (/7 logurl ...)
//  RADAR: broadcasts speed/plate/position once a second for police radar tools
//
//  Chat:  /7 help
// =====================================================================

// ---------- SETTINGS ----------
integer CMD_CHANNEL   = 7;
integer CAR_CHANNEL   = -7717333;   // car module / pumps / service objects
integer RADAR_CHANNEL = -7717444;   // police radar broadcast
float   TICK          = 0.2;
float   LOG_EVERY     = 3.0;        // seconds between telemetry posts
float   SAVE_EVERY    = 10.0;

// Realism tuning
float   DEFAULT_TANK  = 50.0;       // liters
float   BURN_IDLE     = 0.8;        // L/h at idle
float   BURN_LOAD     = 13.0;       // extra L/h at full load  (0.8+13*0.5 ≈ 7.3 L/h cruise → ~6.8 h tank)
float   OIL_HOURS     = 25.0;       // engine hours per oil change
float   OIL_KM        = 500.0;      // or km per oil change, whichever first
float   TIRE_KM       = 400.0;      // km to bald on the front axle (rear ~1.4x)
float   AMBIENT_C     = 20.0;
list    GEAR_TOPS     = [22.0, 45.0, 72.0, 105.0, 145.0, 200.0];   // km/h per simulated gear
float   RPM_IDLE      = 0.11;
float   RPM_SHIFT     = 0.82;
float   EDGE_WARN_S   = 4.0;
float   EDGE_DANGER_S = 2.0;
float   LAG_DILATION  = 0.80;

// ---------- CONSTANTS ----------
integer LM_STATE = 100; integer LM_TOUCH = 200; integer LM_CMD = 300;
integer ARW_STRAIGHT = 0; integer ARW_SL = 1; integer ARW_SR = 2; integer ARW_L = 3; integer ARW_R = 4;
integer ARW_SHL = 5; integer ARW_SHR = 6; integer ARW_U = 7; integer ARW_PIN = 8; integer ARW_BLANK = 10;
integer GEAR_P = 0; integer GEAR_N = 2;
// message sprite indices (dh_msgs)
integer MSG_NONE = 0; integer MSG_BORDER = 1; integer MSG_BORDER_NOW = 2; integer MSG_LAG = 3; integer MSG_ARRIVED = 4;
integer MSG_NOT_SEATED = 5; integer MSG_WP_SET = 6; integer MSG_LOW_FUEL = 7; integer MSG_NO_FUEL = 8; integer MSG_OVERHEAT = 9;
integer MSG_OIL_PRESS = 10; integer MSG_TPMS = 11; integer MSG_HIT = 12; integer MSG_POTHOLE = 13; integer MSG_LIMP = 14; integer MSG_SERVICE = 15;
// telltale sprite indices (dh_tell)
integer TL_FUEL = 1; integer TL_OIL = 2; integer TL_OILP = 3; integer TL_TEMP = 4; integer TL_TPMS = 5;
integer TL_BRAKE = 6; integer TL_CHECK = 7; integer TL_DMG = 8; integer TL_LIMP = 9; integer TL_ENGOFF = 10;
// color codes understood by Display
integer COL_WHITE = 0; integer COL_AMBER = 1; integer COL_RED = 2; integer COL_GREY = 3; integer COL_BLUE = 4; integer COL_GREEN = 5; integer COL_DIM = 6;

// ---------- CAR RECORD ----------
// One float per field, saved as JSON under LinksetData key "car:<name>".
list CAR_KEYS = ["odo","fuel","tank","oil","oillvl","eng","cool","susp","brk","dmgF","dmgB","dmgL","dmgR",
                 "t1","t2","t3","t4","p1","p2","p3","p4","rotOdo","oilOdo","hours","hits","temp","seen","potholes"];
integer I_ODO=0;  integer I_FUEL=1; integer I_TANK=2; integer I_OIL=3;  integer I_OILLVL=4; integer I_ENG=5;  integer I_COOL=6;
integer I_SUSP=7; integer I_BRK=8;  integer I_DMGF=9; integer I_DMGB=10; integer I_DMGL=11; integer I_DMGR=12;
integer I_T1=13;  integer I_P1=17;  integer I_ROTODO=21; integer I_OILODO=22; integer I_HOURS=23; integer I_HITS=24;
integer I_TEMP=25; integer I_SEEN=26; integer I_POTHOLES=27;
list car;   // current record

// ---------- STATE ----------
integer metric = FALSE;
integer sport = FALSE;      // NORMAL / SPORT drive mode (red sweep + label)
integer themeMode = 0;      // 0 dark, 1 light, 2 auto (follows the SL sun), like 0BIDII's Auto/Dark/Light
string  logUrl = "";
key     carRoot = NULL_KEY;   // root prim of the car we're in
string  carName = "";
string  carPlate = "";
key     moduleKey = NULL_KEY; // prim holding DriveHUD_CarModule
float   moduleHeard = -999.0;
integer engineOn = FALSE;
float   rpmFrac = 0.0;
integer gearIdx = 0;
integer limitKmh = -1;        // -1 none, 0 dead, else cap
float   limitSent = -999.0;
float   tripMeters = 0.0;
integer haveWP = FALSE; vector wpGlobal; string wpRegion = ""; float wpSetAt = -999.0;
float   clock = 0.0;
float   lastMps = 0.0; vector lastVel = ZERO_VECTOR; float lastHdg = 0.0;
float   hitUntil = -1.0; float potUntil = -1.0; float eventCooldown = -1.0;
float   lastLog = -999.0; float lastSave = -999.0; float lastRadar = -999.0;
integer page = 0; integer autoPage = FALSE; float pageFlip = 0.0;
list    events;               // last 40 event strings
integer hCmd = 0; integer hCar = 0;

// =====================================================================
//  RECORD HELPERS
// =====================================================================
float G(integer i) { return llList2Float(car, i); }
S(integer i, float v) { car = llListReplaceList(car, [v], i, i); }
float clamp01(float v) { if (v < 0.0) return 0.0; if (v > 1.0) return 1.0; return v; }
integer pct(float v) { return (integer)llRound(v * 100.0); }
string f1(float f) { string s = (string)f; integer d = llSubStringIndex(s, "."); if (d < 0) return s; return llGetSubString(s, 0, d + 1); }

list defaultCar()
{
    return [0.0, DEFAULT_TANK, DEFAULT_TANK, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0,
            0.0, 0.0, 0.0, 0.0, 35.0, 35.0, 35.0, 35.0, 0.0, 0.0, 0.0, 0.0, AMBIENT_C, (float)llGetUnixTime(), 0.0];
}
string lsdKey(string name) { return "car:" + llToLower(llStringTrim(name, STRING_TRIM)); }

loadCar()
{
    car = defaultCar();
    string j = llLinksetDataRead(lsdKey(carName));
    if (j == "") return;
    integer i;
    for (i = 0; i < llGetListLength(CAR_KEYS); ++i)
    {
        string v = llJsonGetValue(j, [llList2String(CAR_KEYS, i)]);
        if (v != JSON_INVALID) S(i, (float)v);
    }
    // cool down while we were away (10-minute time constant)
    float away = (float)llGetUnixTime() - G(I_SEEN);
    if (away > 0.0) S(I_TEMP, AMBIENT_C + (G(I_TEMP) - AMBIENT_C) * llPow(2.71828, -away / 600.0));
}
saveCar()
{
    if (carName == "") return;
    S(I_SEEN, (float)llGetUnixTime());
    list kv = []; integer i;
    for (i = 0; i < llGetListLength(CAR_KEYS); ++i) kv += [llList2String(CAR_KEYS, i), G(i)];
    llLinksetDataWrite(lsdKey(carName), llList2Json(JSON_OBJECT, kv));
    lastSave = clock;
}
loadCfg()
{
    string j = llLinksetDataRead("cfg");
    if (j == "") return;
    string v = llJsonGetValue(j, ["metric"]);  if (v != JSON_INVALID) metric = (integer)v;
    v = llJsonGetValue(j, ["logurl"]);         if (v != JSON_INVALID) logUrl = v;
    v = llJsonGetValue(j, ["autopage"]);       if (v != JSON_INVALID) autoPage = (integer)v;
    v = llJsonGetValue(j, ["sport"]);          if (v != JSON_INVALID) sport = (integer)v;
    v = llJsonGetValue(j, ["theme"]);          if (v != JSON_INVALID) themeMode = (integer)v;
    string e = llLinksetDataRead("events");
    if (e != "") events = llJson2List(e);
}
saveCfg()
{
    llLinksetDataWrite("cfg", llList2Json(JSON_OBJECT, ["metric", metric, "logurl", logUrl, "autopage", autoPage, "sport", sport, "theme", themeMode]));
}

integer isLight()
{
    if (themeMode == 1) return TRUE;
    if (themeMode == 2) { vector sun = llGetSunDirection(); return sun.z > 0.0; }   // day in the sim → light
    return FALSE;
}
string themeName() { return llList2String(["dark", "light", "auto"], themeMode); }

// =====================================================================
//  EVENTS + LOGGING
// =====================================================================
logEvent(string type, string detail)
{
    string line = (string)llGetUnixTime() + " " + carName + " " + type + " " + detail;
    events += [line];
    if (llGetListLength(events) > 40) events = llDeleteSubList(events, 0, 0);
    llLinksetDataWrite("events", llList2Json(JSON_ARRAY, events));
    if (logUrl != "")
        llHTTPRequest(logUrl, [HTTP_METHOD, "POST", HTTP_MIMETYPE, "application/json"],
            llList2Json(JSON_OBJECT, ["type", "event", "event", type, "detail", detail] + telemetryKV()));
}
list telemetryKV()
{
    vector p = llGetPos();
    return ["ts", llGetUnixTime(), "driver", llGetDisplayName(llGetOwner()), "car", carName, "plate", carPlate,
            "carkey", (string)carRoot, "region", llGetRegionName(), "x", (integer)p.x, "y", (integer)p.y, "z", (integer)p.z,
            "kmh", f1(lastMps * 3.6), "hdg", (integer)lastHdg, "rpm", f1(rpmFrac * 8000.0), "gear", gearIdx,
            "fuel_l", f1(G(I_FUEL)), "temp_c", (integer)G(I_TEMP), "oil_life", pct(G(I_OIL)), "oil_lvl", pct(G(I_OILLVL)),
            "eng", pct(G(I_ENG)), "cool", pct(G(I_COOL)), "susp", pct(G(I_SUSP)), "brk", pct(G(I_BRK)),
            "dmg", llList2Json(JSON_ARRAY, [pct(G(I_DMGF)), pct(G(I_DMGB)), pct(G(I_DMGL)), pct(G(I_DMGR))]),
            "tire_wear", llList2Json(JSON_ARRAY, [pct(G(I_T1)), pct(G(I_T1+1)), pct(G(I_T1+2)), pct(G(I_T1+3))]),
            "tire_psi", llList2Json(JSON_ARRAY, [f1(G(I_P1)), f1(G(I_P1+1)), f1(G(I_P1+2)), f1(G(I_P1+3))]),
            "odo_km", f1(G(I_ODO) / 1000.0), "hours", f1(G(I_HOURS)), "limit", limitKmh, "module", moduleKey != NULL_KEY];
}
postTelemetry()
{
    if (logUrl == "") return;
    llHTTPRequest(logUrl, [HTTP_METHOD, "POST", HTTP_MIMETYPE, "application/json"],
        llList2Json(JSON_OBJECT, ["type", "telemetry"] + telemetryKV()));
    lastLog = clock;
}
radarBroadcast(float mps, float hdg)
{
    vector p = llGetPos();
    llRegionSay(RADAR_CHANNEL, llList2Json(JSON_OBJECT, ["k", (string)carRoot, "d", llGetDisplayName(llGetOwner()),
        "p", carPlate, "c", carName, "v", f1(mps * 3.6), "h", (integer)hdg, "r", llGetRegionName(), "x", (integer)p.x, "y", (integer)p.y]));
    lastRadar = clock;
}

// =====================================================================
//  DAMAGE MODEL
// =====================================================================
// impact speed m/s, zone "F" "B" "L" "R", source name
impact(float v, string zone, string src)
{
    float dmg = clamp01((v - 3.0) / 35.0) * 0.5;
    if (dmg <= 0.0) return;
    if (zone == "F") { S(I_DMGF, clamp01(G(I_DMGF) + dmg)); S(I_COOL, clamp01(G(I_COOL) - dmg * 1.2)); S(I_ENG, clamp01(G(I_ENG) - dmg * 0.4)); }
    else if (zone == "B") S(I_DMGB, clamp01(G(I_DMGB) + dmg));
    else if (zone == "L") { S(I_DMGL, clamp01(G(I_DMGL) + dmg)); S(I_P1,     G(I_P1)     - dmg * 20.0); }
    else                  { S(I_DMGR, clamp01(G(I_DMGR) + dmg)); S(I_P1 + 1, G(I_P1 + 1) - dmg * 20.0); }
    S(I_SUSP, clamp01(G(I_SUSP) - dmg * 0.3));
    S(I_HITS, G(I_HITS) + 1.0);
    hitUntil = clock + 4.0;
    logEvent("HIT", zone + " " + f1(v * 3.6) + "kmh dmg=" + (string)pct(dmg) + " src=" + src);
    llOwnerSay("*CRUNCH* " + zone + " impact at " + f1(v * 3.6) + " km/h (" + src + ")");
}
pothole(float sev)
{
    sev = clamp01(sev);
    S(I_SUSP, clamp01(G(I_SUSP) - (0.02 + 0.06 * sev)));
    integer t = (integer)llFrand(4.0); if (llFrand(1.0) < 0.6) t = (integer)llFrand(2.0);   // front-biased
    S(I_P1 + t, G(I_P1 + t) - (2.0 + 6.0 * sev));
    if (G(I_P1 + t) < 0.0) S(I_P1 + t, 0.0);
    if (sev > 0.7) S(I_OILLVL, clamp01(G(I_OILLVL) - 0.05));   // oil pan strike
    S(I_POTHOLES, G(I_POTHOLES) + 1.0);
    potUntil = clock + 3.0;
    logEvent("POTHOLE", "sev=" + (string)pct(sev) + " tire=" + (string)(t + 1));
}
integer anyFlat() { integer i; for (i = 0; i < 4; ++i) if (G(I_P1 + i) < 15.0 || G(I_T1 + i) >= 1.0) return TRUE; return FALSE; }
float minPsi() { float m = 99.0; integer i; for (i = 0; i < 4; ++i) if (G(I_P1 + i) < m) m = G(I_P1 + i); return m; }
float maxDmg() { float m = G(I_DMGF); if (G(I_DMGB) > m) m = G(I_DMGB); if (G(I_DMGL) > m) m = G(I_DMGL); if (G(I_DMGR) > m) m = G(I_DMGR); return m; }

integer computeLimit(integer seated)
{
    if (!seated) return -1;
    if (G(I_FUEL) <= 0.01 || G(I_ENG) <= 0.02) return 0;
    if (G(I_ENG) < 0.25 || anyFlat()) return 40;
    if (G(I_TEMP) > 125.0) return 60;
    return -1;
}
sendLimit()
{
    if (moduleKey == NULL_KEY) return;
    llRegionSayTo(moduleKey, CAR_CHANNEL, "HUD|LIMIT|" + (string)limitKmh);
    limitSent = clock;
}

// =====================================================================
//  SERVICE
// =====================================================================
service(string what)
{
    if (carName == "") { llOwnerSay("Sit in the car you want serviced first."); return; }
    if (what == "oil")         { S(I_OIL, 1.0); S(I_OILLVL, 1.0); S(I_OILODO, G(I_ODO)); }
    else if (what == "rotate") { float a = G(I_T1); float b = G(I_T1+1); S(I_T1, G(I_T1+2)); S(I_T1+1, G(I_T1+3)); S(I_T1+2, a); S(I_T1+3, b); S(I_ROTODO, G(I_ODO)); }
    else if (what == "tires")  { integer i; for (i = 0; i < 4; ++i) { S(I_T1 + i, 0.0); S(I_P1 + i, 35.0); } S(I_ROTODO, G(I_ODO)); }
    else if (what == "air")    { integer i; for (i = 0; i < 4; ++i) S(I_P1 + i, 35.0); }
    else if (what == "brakes") S(I_BRK, 1.0);
    else if (what == "coolant"){ S(I_COOL, 1.0); S(I_TEMP, AMBIENT_C); }
    else if (what == "repair") { S(I_DMGF, 0.0); S(I_DMGB, 0.0); S(I_DMGL, 0.0); S(I_DMGR, 0.0); S(I_SUSP, 1.0); S(I_ENG, 1.0); S(I_COOL, 1.0); }
    else if (what == "all")    { service("oil"); service("tires"); service("brakes"); service("repair"); return; }
    else { llOwnerSay("Service options: oil, rotate, tires, air, brakes, coolant, repair, all"); return; }
    saveCar(); logEvent("SERVICE", what);
    llOwnerSay("Service done: " + what + ".");
}
refuel(float liters, string src)
{
    if (carName == "") return;
    float before = G(I_FUEL);
    S(I_FUEL, before + liters); if (G(I_FUEL) > G(I_TANK)) S(I_FUEL, G(I_TANK));
    saveCar(); logEvent("REFUEL", f1(G(I_FUEL) - before) + "L " + src);
    llOwnerSay("Fueled +" + f1(G(I_FUEL) - before) + " L → " + f1(G(I_FUEL)) + "/" + f1(G(I_TANK)) + " L");
}

status()
{
    if (carName == "") { llOwnerSay("Not in a car."); return; }
    llOwnerSay("== " + carName + " [" + carPlate + "] ==\n"
        + "ODO " + f1(G(I_ODO)/1000.0) + " km   hours " + f1(G(I_HOURS)) + "   trip " + f1(tripMeters/1000.0) + " km\n"
        + "FUEL " + f1(G(I_FUEL)) + "/" + f1(G(I_TANK)) + " L   TEMP " + (string)((integer)G(I_TEMP)) + "°C\n"
        + "OIL life " + (string)pct(G(I_OIL)) + "%  level " + (string)pct(G(I_OILLVL)) + "%  (change due in "
        + f1(OIL_KM - (G(I_ODO) - G(I_OILODO))/1000.0) + " km)\n"
        + "ENGINE " + (string)pct(G(I_ENG)) + "%  COOLING " + (string)pct(G(I_COOL)) + "%  SUSP " + (string)pct(G(I_SUSP)) + "%  BRAKES " + (string)pct(G(I_BRK)) + "%\n"
        + "DAMAGE F" + (string)pct(G(I_DMGF)) + " R" + (string)pct(G(I_DMGB)) + " L" + (string)pct(G(I_DMGL)) + " R" + (string)pct(G(I_DMGR)) + "  hits " + (string)((integer)G(I_HITS)) + "  potholes " + (string)((integer)G(I_POTHOLES)) + "\n"
        + "TIRES wear " + (string)pct(G(I_T1)) + "/" + (string)pct(G(I_T1+1)) + "/" + (string)pct(G(I_T1+2)) + "/" + (string)pct(G(I_T1+3))
        + "%  psi " + f1(G(I_P1)) + "/" + f1(G(I_P1+1)) + "/" + f1(G(I_P1+2)) + "/" + f1(G(I_P1+3)) + "  (rotated " + f1((G(I_ODO)-G(I_ROTODO))/1000.0) + " km ago)\n"
        + "module: " + llList2String(["none (standalone)", "connected"], moduleKey != NULL_KEY) + "   limit: " + (string)limitKmh + "   log: " + llList2String(["off", "on"], logUrl != ""));
}

help()
{
    string c = "/" + (string)CMD_CHANNEL + " ";
    llOwnerSay("DRIVE HUD v0.6\n"
        + c + "setup | layout | scale 1.2      HUD build & size\n"
        + c + "units | mode sport|normal        mph<->km/h, drive mode\n"
        + c + "theme dark|light|auto          0BIDII colors (auto follows the sun)\n"
        + c + "sweeptest                       check the violet arcs line up\n"
        + c + "wp | wp clear | reset            waypoint, trip reset\n"
        + c + "status                          full car report\n"
        + c + "page [auto]                     center text: region <-> maintenance\n"
        + c + "service oil|rotate|tires|air|brakes|coolant|repair|all\n"
        + c + "refuel 20 | tank 60             add liters / set tank size\n"
        + c + "log | logurl https://... | logurl off\n"
        + c + "newcar                          wipe this car's record\n"
        + "Touch: mph label=units, arrow=waypoint, mode label=normal/sport, panel=help, warning/odometer=status");
}

// =====================================================================
//  CAR IDENTITY
// =====================================================================
enterCar(key root)
{
    if (carRoot != NULL_KEY) saveCar();
    carRoot = root;
    list d = llGetObjectDetails(root, [OBJECT_NAME, OBJECT_DESC]);
    carName = llList2String(d, 0);
    carPlate = llStringTrim(llList2String(d, 1), STRING_TRIM);
    if (carPlate == "" || llStringLength(carPlate) > 12) carPlate = "NO PLATE";
    loadCar();
    moduleKey = NULL_KEY; moduleHeard = -999.0;
    rpmFrac = 0.0; limitKmh = -1;
    llRegionSayTo(root, CAR_CHANNEL, "HUD|HELLO");
    string welcome = carName;
    if (llLinksetDataRead(lsdKey(carName)) == "") welcome += " (new car — fresh record)";
    llOwnerSay("Engine on: " + welcome + ". Fuel " + f1(G(I_FUEL)) + " L, oil " + (string)pct(G(I_OIL)) + "%, temp " + (string)((integer)G(I_TEMP)) + "°C.");
    logEvent("ENTER", carPlate);
}
leaveCar()
{
    if (carRoot == NULL_KEY) return;
    logEvent("LEAVE", "odo=" + f1(G(I_ODO)/1000.0));
    saveCar();
    if (moduleKey != NULL_KEY) llRegionSayTo(moduleKey, CAR_CHANNEL, "HUD|LIMIT|-1");
    carRoot = NULL_KEY; carName = ""; carPlate = ""; moduleKey = NULL_KEY; engineOn = FALSE; limitKmh = -1;
}

// =====================================================================
//  THE TICK
// =====================================================================
update()
{
    float dt = llGetAndResetTime();
    if (dt <= 0.0) dt = TICK;
    clock += dt;

    // ---- who am I sitting on? ----
    key root = llList2Key(llGetObjectDetails(llGetOwner(), [OBJECT_ROOT]), 0);
    integer seated = (root != llGetOwner() && root != NULL_KEY);
    if (seated && root != carRoot) enterCar(root);
    if (!seated && carRoot != NULL_KEY) leaveCar();

    // ---- motion ----
    vector pos = llGetPos();
    vector velRaw = llGetVel();
    vector vel = velRaw; vel.z = 0.0;
    float mps = llVecMag(vel);
    float kmh = mps * 3.6;
    float accel = (mps - lastMps) / dt;
    vector fwd = llRot2Fwd(llGetRot());
    float hdg = llAtan2(fwd.x, fwd.y) * RAD_TO_DEG; if (hdg < 0.0) hdg += 360.0;
    float dHdg = hdg - lastHdg; if (dHdg > 180.0) dHdg -= 360.0; if (dHdg < -180.0) dHdg += 360.0;
    integer moduleOn = (clock - moduleHeard) < 10.0 && moduleKey != NULL_KEY;

    if (seated)
    {
        // ---- standalone collision / pothole detection (module does it better) ----
        if (!moduleOn && clock > eventCooldown && lastMps > 3.0)
        {
            vector dv = velRaw - lastVel;
            float dvH = llVecMag(<dv.x, dv.y, 0.0>);
            if (dvH > 5.0)
            {
                vector local = dv / llGetRot();       // push direction in car frame
                string zone = "F";
                if (llFabs(local.y) > llFabs(local.x)) { if (local.y < 0.0) zone = "L"; else zone = "R"; }
                else if (local.x > 0.0) zone = "B";
                impact(dvH, zone, "?");
                eventCooldown = clock + 1.0;
            }
            else if (llFabs(dv.z) > 2.5 && mps > 2.0)
            {
                pothole((llFabs(dv.z) - 2.5) / 4.0);
                eventCooldown = clock + 1.0;
            }
        }

        // ---- engine state ----
        engineOn = (G(I_FUEL) > 0.01 && G(I_ENG) > 0.02);

        // ---- odometer / trip ----
        if (mps > 0.3) { S(I_ODO, G(I_ODO) + mps * dt); tripMeters += mps * dt; }

        // ---- simulated gearbox → rpm + load ----
        float rpmTarget = 0.0;
        if (engineOn)
        {
            if (kmh < 1.0) { gearIdx = GEAR_N; rpmTarget = RPM_IDLE; }
            else
            {
                integer g; float lo = 0.0; integer n = llGetListLength(GEAR_TOPS);
                for (g = 0; g < n; ++g)
                {
                    float hi = llList2Float(GEAR_TOPS, g);
                    if (kmh < hi || g == n - 1)
                    {
                        float fr = (kmh - lo) / (hi - lo); if (fr > 1.0) fr = 1.0;
                        gearIdx = 4 + g; rpmTarget = RPM_IDLE + fr * (RPM_SHIFT - RPM_IDLE);
                        g = n;   // break
                    }
                    lo = hi;
                }
            }
        }
        else gearIdx = GEAR_N;
        rpmFrac += (rpmTarget - rpmFrac) * 0.5;
        float load = clamp01((rpmTarget - RPM_IDLE) / (RPM_SHIFT - RPM_IDLE));
        if (accel > 0.8) load = clamp01(load + 0.3);

        if (engineOn)
        {
            // ---- fuel ----
            float cold = 1.0; if (G(I_TEMP) < 60.0) cold = 1.3;
            S(I_FUEL, G(I_FUEL) - (BURN_IDLE + BURN_LOAD * load) * cold * dt / 3600.0);
            if (G(I_FUEL) < 0.0) S(I_FUEL, 0.0);
            if (G(I_FUEL) <= 0.01) { logEvent("STALL", "out of fuel"); llOwnerSay("Engine stalled — out of fuel."); }
            S(I_HOURS, G(I_HOURS) + dt / 3600.0);

            // ---- coolant temperature ----
            float T = G(I_TEMP);
            float heat = 0.2 + 0.5 * load;
            if (G(I_OILLVL) < 0.3) heat += 0.15;                       // low oil runs hot
            float kc = 0.0015;                                          // thermostat closed
            if (T > 85.0) kc = 0.006 + 0.00008 * kmh;                   // thermostat open + airflow
            kc *= (0.25 + 0.75 * G(I_COOL));                            // damaged radiator cools poorly
            T += (heat - kc * (T - AMBIENT_C)) * dt;
            if (T > 140.0) T = 140.0;
            S(I_TEMP, T);
            if (T > 115.0) S(I_ENG, clamp01(G(I_ENG) - dt * 0.0005 * ((T - 115.0) / 10.0 + 1.0)));

            // ---- oil ----
            float oilRate = dt / (OIL_HOURS * 3600.0); if (T > 115.0) oilRate *= 3.0;
            S(I_OIL, G(I_OIL) - oilRate);
            if ((G(I_ODO) - G(I_OILODO)) / 1000.0 > OIL_KM && G(I_OIL) > 0.0) S(I_OIL, G(I_OIL) - oilRate * 2.0);   // km interval also counts
            if (G(I_OIL) < 0.0) S(I_OIL, 0.0);
            S(I_OILLVL, clamp01(G(I_OILLVL) - dt / (400.0 * 3600.0)));
            if (G(I_OIL) <= 0.0)     S(I_ENG, clamp01(G(I_ENG) - dt * 0.00005));
            if (G(I_OILLVL) < 0.25)  S(I_ENG, clamp01(G(I_ENG) - dt * 0.0005));
        }
        else
        {   // engine off but seated: cool slowly
            S(I_TEMP, G(I_TEMP) - 0.003 * (G(I_TEMP) - AMBIENT_C) * dt);
            rpmFrac *= 0.7;
        }

        // ---- tires ----
        if (mps > 0.3)
        {
            float corner = 1.0 + llFabs(dHdg / dt) / 30.0; if (corner > 4.0) corner = 4.0;
            float wear = mps * dt / (TIRE_KM * 1000.0) * corner;
            S(I_T1,     clamp01(G(I_T1)     + wear));
            S(I_T1 + 1, clamp01(G(I_T1 + 1) + wear));
            S(I_T1 + 2, clamp01(G(I_T1 + 2) + wear / 1.4));
            S(I_T1 + 3, clamp01(G(I_T1 + 3) + wear / 1.4));
            integer i; for (i = 0; i < 4; ++i) { float p = G(I_P1 + i) - 0.02 * dt / 3600.0; if (p < 0.0) p = 0.0; S(I_P1 + i, p); }
        }
        // ---- brakes ----
        if (accel < -1.5) S(I_BRK, clamp01(G(I_BRK) + accel * dt * 0.00015));

        // ---- enforcement ----
        integer lim = computeLimit(seated);
        if (lim != limitKmh || clock - limitSent > 5.0) { limitKmh = lim; sendLimit(); }

        // ---- periodic ----
        if (clock - lastSave > SAVE_EVERY) saveCar();
        if (clock - lastLog > LOG_EVERY) postTelemetry();
        if (mps > 0.5 && clock - lastRadar > 1.0) radarBroadcast(mps, hdg);
    }
    else
    {
        rpmFrac *= 0.7; gearIdx = GEAR_P;
    }

    // ---- border / lag ----
    float tEdge = 999.0;
    if (mps > 2.0)
    {
        float tx = 999.0; float ty = 999.0;
        if (vel.x >  0.05) tx = (256.0 - pos.x) / vel.x;  if (vel.x < -0.05) tx = -pos.x / vel.x;
        if (vel.y >  0.05) ty = (256.0 - pos.y) / vel.y;  if (vel.y < -0.05) ty = -pos.y / vel.y;
        tEdge = tx; if (ty < tx) tEdge = ty;
    }
    integer border = 0; if (tEdge < EDGE_DANGER_S) border = 2; else if (tEdge < EDGE_WARN_S) border = 1;
    float dil = llGetRegionTimeDilation();

    // ---- nav ----
    integer arrow = ARW_BLANK; float navM = -1.0; integer arrived = FALSE;
    if (haveWP)
    {
        vector d = wpGlobal - (llGetRegionCorner() + pos); d.z = 0.0;
        float dist = llVecMag(d);
        float b = llAtan2(d.x, d.y) * RAD_TO_DEG; if (b < 0.0) b += 360.0;
        float rel = b - hdg; if (rel > 180.0) rel -= 360.0; if (rel < -180.0) rel += 360.0;
        float ar = llFabs(rel);
        arrow = ARW_STRAIGHT; navM = dist;
        if (dist < 15.0) { arrow = ARW_PIN; arrived = TRUE; navM = -2.0; }
        else if (ar > 160.0) arrow = ARW_U;
        else if (ar > 110.0) { if (rel < 0.0) arrow = ARW_SHL; else arrow = ARW_SHR; }
        else if (ar > 45.0)  { if (rel < 0.0) arrow = ARW_L;   else arrow = ARW_R; }
        else if (ar > 15.0)  { if (rel < 0.0) arrow = ARW_SL;  else arrow = ARW_SR; }
    }

    // ---- message priority ----
    // The HUD's speedo info module shows the car's warning lights itself (from the telltales,
    // cycling). This message is for the sim events, so those come first: a collision or a
    // region border must get through even while a warning light is on.
    integer msg = MSG_NONE;
    float fuelFrac = 0.0; if (seated) fuelFrac = G(I_FUEL) / G(I_TANK);
    if (clock < hitUntil)                      msg = MSG_HIT;
    else if (clock < potUntil)                 msg = MSG_POTHOLE;
    else if (border == 2)                      msg = MSG_BORDER_NOW;
    else if (border == 1)                      msg = MSG_BORDER;
    else if (arrived)                          msg = MSG_ARRIVED;
    else if (haveWP && clock - wpSetAt < 3.0)  msg = MSG_WP_SET;
    else if (dil < LAG_DILATION)               msg = MSG_LAG;
    else if (seated && !engineOn && G(I_FUEL) <= 0.01) msg = MSG_NO_FUEL;
    else if (seated && G(I_TEMP) > 115.0)      msg = MSG_OVERHEAT;
    else if (seated && G(I_OILLVL) < 0.25)     msg = MSG_OIL_PRESS;
    else if (seated && limitKmh > 0)           msg = MSG_LIMP;
    else if (seated && anyFlat())              msg = MSG_TPMS;
    else if (seated && minPsi() < 28.0)        msg = MSG_TPMS;
    else if (seated && fuelFrac < 0.12)        msg = MSG_LOW_FUEL;
    else if (seated && G(I_OIL) < 0.15)        msg = MSG_SERVICE;
    else if (!seated)                          msg = MSG_NOT_SEATED;

    // ---- telltales: 9 slots "sprite/color" ----
    list tl = [];
    if (!seated) tl = ["0/0","0/0","0/0","0/0","0/0","0/0","0/0","0/0","0/0"];
    else
    {
        integer c;
        c = 0; if (fuelFrac < 0.12) c = COL_AMBER; if (fuelFrac < 0.04) c = COL_RED;                      tl += [(string)TL_FUEL + "/" + (string)c];
        c = 0; if (G(I_OIL) < 0.15) c = COL_AMBER; if (G(I_OIL) <= 0.0) c = COL_RED;                       tl += [(string)TL_OIL + "/" + (string)c];
        c = 0; if (G(I_OILLVL) < 0.25) c = COL_RED;                                                        tl += [(string)TL_OILP + "/" + (string)c];
        c = 0; if (G(I_TEMP) > 110.0) c = COL_RED; else if (engineOn && G(I_TEMP) < 50.0) c = COL_BLUE;     tl += [(string)TL_TEMP + "/" + (string)c];
        c = 0; if (minPsi() < 28.0) c = COL_AMBER; if (anyFlat()) c = COL_RED;                             tl += [(string)TL_TPMS + "/" + (string)c];
        c = 0; if (G(I_BRK) < 0.2) c = COL_AMBER; if (G(I_BRK) < 0.05) c = COL_RED;                        tl += [(string)TL_BRAKE + "/" + (string)c];
        c = 0; if (G(I_ENG) < 0.6 || G(I_OIL) <= 0.0) c = COL_AMBER; if (G(I_ENG) < 0.25) c = COL_RED;     tl += [(string)TL_CHECK + "/" + (string)c];
        c = 0; if (maxDmg() > 0.2 || G(I_SUSP) < 0.6) c = COL_AMBER; if (maxDmg() > 0.6) c = COL_RED;      tl += [(string)TL_DMG + "/" + (string)c];
        if (limitKmh == 0)      tl += [(string)TL_LIMP + "/" + (string)COL_RED];
        else if (limitKmh > 0)  tl += [(string)TL_LIMP + "/" + (string)COL_AMBER];
        else if (!engineOn)     tl += [(string)TL_ENGOFF + "/" + (string)COL_GREY];
        else                    tl += ["0/0"];
    }

    // ---- colors ----
    integer spdC = COL_WHITE; if (border == 2 || limitKmh == 0) spdC = COL_RED; else if (border == 1 || limitKmh > 0) spdC = COL_AMBER;
    integer fuelC = COL_DIM; if (seated) { fuelC = COL_WHITE; if (fuelFrac < 0.12) fuelC = COL_AMBER; if (fuelFrac < 0.04) fuelC = COL_RED; }

    // ---- center text ----
    if (autoPage && clock > pageFlip) { page = !page; pageFlip = clock + 6.0; }
    string txt;
    if (page == 1 && seated)
        txt = "OIL " + (string)pct(G(I_OIL)) + "%  ENG " + (string)pct(G(I_ENG)) + "%  COOL " + (string)pct(G(I_COOL)) + "%\n"
            + "TIRES " + (string)((integer)G(I_P1)) + " " + (string)((integer)G(I_P1+1)) + " " + (string)((integer)G(I_P1+2)) + " " + (string)((integer)G(I_P1+3)) + " psi\n"
            + "DMG F" + (string)pct(G(I_DMGF)) + " R" + (string)pct(G(I_DMGB)) + " L" + (string)pct(G(I_DMGL)) + " R" + (string)pct(G(I_DMGR)) + "  SUSP " + (string)pct(G(I_SUSP)) + "%";
    else
    {
        txt = llGetRegionName();
        string parcel = llList2String(llGetParcelDetails(pos, [PARCEL_DETAILS_NAME]), 0);
        if (parcel != "") txt += "\n" + parcel;
        if (haveWP && wpRegion != llGetRegionName()) txt += "\n→ " + wpRegion;
        if (seated) txt += "\n" + (string)((integer)G(I_TEMP)) + "°C   " + f1(G(I_FUEL)) + " L";
    }

    float odo = 0.0; if (seated) odo = G(I_ODO);
    float tempC = AMBIENT_C; if (seated) tempC = G(I_TEMP);
    llMessageLinked(LINK_THIS, LM_STATE,
        f1(mps) + "|" + (string)rpmFrac + "|" + (string)gearIdx + "|" + f1(hdg) + "|" + (string)arrow + "|" + f1(navM) + "|"
        + (string)msg + "|" + llDumpList2String(tl, ",") + "|" + f1(tempC) + "|" + (string)fuelFrac + "|" + (string)fuelC + "|"
        + (string)dil + "|" + f1(odo) + "|" + (string)spdC + "|" + (string)engineOn + "|" + (string)metric + "|" + (string)sport + "|"
        + (string)isLight() + "|" + txt, "");

    lastMps = mps; lastVel = velRaw; lastHdg = hdg;
    if (mps < 0.1 && !seated) llSetTimerEvent(1.0); else llSetTimerEvent(TICK);
}

// =====================================================================
//  COMMANDS
// =====================================================================
command(string m)
{
    m = llStringTrim(m, STRING_TRIM);
    string lm = llToLower(m);
    list p = llParseString2List(m, [" "], []);
    string a = llToLower(llList2String(p, 0));
    string b = llToLower(llList2String(p, 1));
    if      (a == "setup" || a == "layout" || a == "sweeptest") llMessageLinked(LINK_THIS, LM_CMD, a, "");
    else if (a == "scale")   { float s = (float)b; if (s < 0.3 || s > 3.0) { llOwnerSay("Scale 0.3 - 3.0"); return; } llMessageLinked(LINK_THIS, LM_CMD, "scale|" + (string)s, ""); }
    else if (a == "units")   { metric = !metric; saveCfg(); }
    else if (a == "mode")    { sport = (b == "sport"); if (b == "") sport = !sport; saveCfg(); llOwnerSay("Drive mode: " + llList2String(["NORMAL", "SPORT"], sport)); }
    else if (a == "theme")   { integer t = llListFindList(["dark", "light", "auto"], [b]); if (t < 0) t = (themeMode + 1) % 3; themeMode = t; saveCfg(); llOwnerSay("Theme: " + themeName() + llList2String(["", "  (needs dh_panel_*_light in the panel, else the panel stays dark)"], themeMode != 0)); }
    else if (a == "wp")      { if (b == "clear") { haveWP = FALSE; llOwnerSay("Waypoint cleared."); } else { wpGlobal = llGetRegionCorner() + llGetPos(); wpRegion = llGetRegionName(); haveWP = TRUE; wpSetAt = clock; llOwnerSay("Waypoint set."); } }
    else if (a == "reset")   { tripMeters = 0.0; llOwnerSay("Trip reset."); }
    else if (a == "page")    { if (b == "auto") { autoPage = !autoPage; saveCfg(); llOwnerSay("Auto page: " + (string)autoPage); } else page = !page; }
    else if (a == "status")  status();
    else if (a == "service") service(b);
    else if (a == "refuel")  { float l = (float)b; if (l <= 0.0) l = 10.0; refuel(l, "manual"); }
    else if (a == "tank")    { if (carName == "") return; float t = (float)b; if (t < 5.0 || t > 500.0) { llOwnerSay("Tank 5-500 L"); return; } S(I_TANK, t); if (G(I_FUEL) > t) S(I_FUEL, t); saveCar(); llOwnerSay("Tank set to " + f1(t) + " L"); }
    else if (a == "log")     { llOwnerSay("Last events:\n" + llDumpList2String(events, "\n")); }
    else if (a == "logurl")  { if (b == "off" || b == "") logUrl = ""; else logUrl = llList2String(p, 1); saveCfg(); llOwnerSay("Log URL: " + llList2String(["off", logUrl], logUrl != "")); }
    else if (a == "newcar")  { if (carName == "") return; llLinksetDataDelete(lsdKey(carName)); car = defaultCar(); saveCar(); llOwnerSay("Record wiped for " + carName); }
    else if (a == "help")    help();
    else llOwnerSay("Unknown command. /" + (string)CMD_CHANNEL + " help");
}

startListens()
{
    if (hCmd) llListenRemove(hCmd);
    if (hCar) llListenRemove(hCar);
    hCmd = llListen(CMD_CHANNEL, "", llGetOwner(), "");
    hCar = llListen(CAR_CHANNEL, "", NULL_KEY, "");
}

default
{
    state_entry()
    {
        loadCfg();
        car = defaultCar();
        startListens();
        llResetTime();
        llSetTimerEvent(TICK);
        llOwnerSay("DRIVE HUD v0.6 engine online. /" + (string)CMD_CHANNEL + " help");
    }
    on_rez(integer p) { llResetScript(); }
    attach(key id)
    {
        if (id != NULL_KEY) { startListens(); llSetTimerEvent(TICK); }
        else { leaveCar(); llSetTimerEvent(0.0); }
    }
    changed(integer c)
    {
        if (c & CHANGED_OWNER) llResetScript();
        if (c & CHANGED_REGION) logEvent("REGION", llGetRegionName());
    }
    timer() { update(); }

    link_message(integer sender, integer num, string m, key id)
    {
        if (num != LM_TOUCH) return;
        string nm = llList2String(llParseString2List(m, ["|"], []), 1);
        string first = llGetSubString(nm, 0, 0);
        if (nm == "sunit")                 command("units");
        else if (nm == "region")           command("page");
        else if (nm == "root")             help();
        else if (nm == "mode")             command("mode");
        else if (first == "n")             { if (haveWP) command("wp clear"); else command("wp"); }
        else if (nm == "wicon" || nm == "msg" || first == "t") status();   // warning module, odometer
    }

    listen(integer chan, string name, key id, string m)
    {
        if (chan == CMD_CHANNEL) { command(m); return; }
        // ---- objects: car module, pumps, service bays ----
        list p = llParseString2List(m, ["|"], []);
        string kind = llList2String(p, 0);
        string op = llList2String(p, 1);
        if (kind == "CARMOD")
        {
            // only trust the car we're sitting in
            key root = llList2Key(llGetObjectDetails(id, [OBJECT_ROOT]), 0);
            if (root != carRoot) return;
            moduleKey = id; moduleHeard = clock;
            if (op == "HELLO")       { llOwnerSay("Car module connected (" + llList2String(p, 3) + ")."); limitSent = -999.0; }
            else if (op == "HIT")    impact((float)llList2String(p, 2), llList2String(p, 3), llList2String(p, 4));
            else if (op == "BUMP")   pothole((float)llList2String(p, 2));
            else if (op == "POTHOLE") pothole(1.0);
            return;
        }
        // pumps / service bays must be close
        vector opos = llList2Vector(llGetObjectDetails(id, [OBJECT_POS]), 0);
        if (llVecDist(opos, llGetPos()) > 10.0) return;
        if (kind == "PUMP" && op == "FUEL")      refuel((float)llList2String(p, 2), name);
        else if (kind == "SERVICE")              service(llToLower(op));
    }

    http_response(key r, integer status, list meta, string body) { }
}
