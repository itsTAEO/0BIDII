// =====================================================================
//  DRIVE HUD v0.4  —  POLICE RADAR GUN   (wear it or rez it; works off the HUD's broadcast)
//  Every DriveHUD broadcasts speed/plate/position once a second on RADAR_CHANNEL.
//  This shows the cars within RANGE, fastest first, red if over the limit.
//  Chat:  /8 limit 50      set the posted limit (in current units)
//         /8 units         mph <-> km/h
//         /8 range 80      detection range in meters
// =====================================================================
integer RADAR_CHANNEL = -7717444;
integer CMD_CHANNEL = 8;
float   RANGE = 60.0;
float   LIMIT = 35.0;          // in current units
integer METRIC = FALSE;

list hits;   // [carkey, driver, plate, kmh, dist, time, ...] stride 6
integer STRIDE = 6;
float clock = 0.0;

string spd(float kmh) { if (METRIC) return (string)((integer)llRound(kmh)) + " km/h"; return (string)((integer)llRound(kmh * 0.621371)) + " mph"; }
float limitKmh() { if (METRIC) return LIMIT; return LIMIT / 0.621371; }

redraw()
{
    // keep readings < 3 s old, sort fastest first
    list keyed = []; integer i;
    for (i = 0; i < llGetListLength(hits); i += STRIDE)
        if (clock - llList2Float(hits, i + 5) < 3.0) keyed += [llList2Float(hits, i + 3)] + llList2List(hits, i, i + STRIDE - 1);
    keyed = llListSort(keyed, STRIDE + 1, FALSE);          // stride 7, sorted on speed, descending
    string t = "RADAR  limit " + spd(limitKmh()) + "\n";
    vector col = <0.6, 1.0, 0.6>; integer shown = 0;
    hits = [];
    for (i = 0; i < llGetListLength(keyed); i += STRIDE + 1)
    {
        float kmh = llList2Float(keyed, i);
        if (shown < 4)
        {
            string mark = ""; if (kmh > limitKmh()) { mark = "  !!"; col = <1.0, 0.3, 0.3>; }
            t += llList2String(keyed, i + 2) + "  " + spd(kmh) + mark + "   " + (string)((integer)llList2Float(keyed, i + 5)) + " m   [" + llList2String(keyed, i + 3) + "]\n";
            ++shown;
        }
        hits += llList2List(keyed, i + 1, i + STRIDE);
    }
    if (shown == 0) { t += "no targets"; col = <0.8, 0.8, 0.8>; }
    llSetText(t, col, 1.0);
}

default
{
    state_entry()
    {
        llListen(RADAR_CHANNEL, "", NULL_KEY, "");
        llListen(CMD_CHANNEL, "", llGetOwner(), "");
        llSetTimerEvent(1.0); llResetTime(); redraw();
    }
    listen(integer c, string name, key id, string m)
    {
        if (c == CMD_CHANNEL)
        {
            list p = llParseString2List(llToLower(m), [" "], []);
            string a = llList2String(p, 0);
            if (a == "limit") LIMIT = (float)llList2String(p, 1);
            else if (a == "units") METRIC = !METRIC;
            else if (a == "range") RANGE = (float)llList2String(p, 1);
            redraw(); return;
        }
        // broadcast from a DriveHUD: {"k":carkey,"d":driver,"p":plate,"c":car,"v":kmh,"h":hdg,"r":region,"x":..,"y":..}
        if (llJsonGetValue(m, ["r"]) != llGetRegionName()) return;
        vector mine = llGetPos();
        float dist = llVecDist(<(float)llJsonGetValue(m, ["x"]), (float)llJsonGetValue(m, ["y"]), mine.z>, mine);
        if (dist > RANGE) return;
        key ck = (key)llJsonGetValue(m, ["k"]);
        integer i = llListFindList(hits, [ck]);
        list row = [ck, llJsonGetValue(m, ["d"]), llJsonGetValue(m, ["p"]), (float)llJsonGetValue(m, ["v"]), dist, clock];
        if (i >= 0) hits = llListReplaceList(hits, row, i, i + STRIDE - 1); else hits += row;
        redraw();
    }
    timer() { clock += 1.0; redraw(); }
}
