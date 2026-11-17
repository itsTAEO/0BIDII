// =====================================================================
//  DRIVE HUD v0.4  —  CAR MODULE   (drop into the ROOT prim of any car you own)
//
//  Gives the driver's DriveHUD real data + hard consequences:
//   - real collision events with impact speed and zone (front/rear/left/right)
//   - pothole hits: any object named "*pothole*" you drive over, plus hard landings
//   - enforcement: the HUD tells us a speed cap (limp mode) or 0 (engine dead)
//     and we hold the car to it. No HUD in range for 30 s → cap released.
//
//  Set the car's DESCRIPTION field to its license plate (e.g. "NJ 4ABC12").
//  Works alongside the car's own driving script; doesn't touch it.
// =====================================================================

integer CAR_CHANNEL = -7717333;
float   MIN_IMPACT  = 2.0;     // m/s relative speed below which we ignore bumps
float   HUD_TIMEOUT = 30.0;    // release enforcement if the HUD goes silent

key   driver = NULL_KEY;
key   hud = NULL_KEY;          // the HUD prim that talked to us
float hudHeard = -999.0;
float limitKmh = -1.0;
float cooldown = 0.0;
float clock = 0.0;
vector lastVel;
integer hListen;

string plate()
{
    string d = llStringTrim(llGetObjectDesc(), STRING_TRIM);
    if (d == "" || llStringLength(d) > 12) return "NO PLATE";
    return d;
}

key findDriver()
{
    // prefer the sit target; fall back to the first seated avatar in the linkset
    key k = llAvatarOnSitTarget();
    if (k != NULL_KEY) return k;
    integer i; integer n = llGetNumberOfPrims();
    for (i = n; i > 1; --i)
    {
        key lk = llGetLinkKey(i);
        if (llGetAgentSize(lk) != ZERO_VECTOR) return lk;
    }
    return NULL_KEY;
}

hello()
{
    if (driver == NULL_KEY) return;
    llRegionSayTo(driver, CAR_CHANNEL, "CARMOD|HELLO|1|" + (string)llGetKey() + "|" + plate());
}

tellHud(string m) { if (driver != NULL_KEY) llRegionSayTo(driver, CAR_CHANNEL, "CARMOD|" + m); }

string zoneOf(vector contact)
{
    vector local = (contact - llGetPos()) / llGetRot();
    list bb = llGetBoundingBox(llGetKey());
    vector lo = llList2Vector(bb, 0); vector hi = llList2Vector(bb, 1);
    float halfLen = (hi.x - lo.x) * 0.5;
    if (local.x >  halfLen * 0.4) return "F";
    if (local.x < -halfLen * 0.4) return "B";
    if (local.y > 0.0) return "L";
    return "R";
}

default
{
    state_entry()
    {
        hListen = llListen(CAR_CHANNEL, "", NULL_KEY, "");
        llSetTimerEvent(0.1);
        llResetTime();
        lastVel = ZERO_VECTOR;
        driver = findDriver();
        if (driver != NULL_KEY) hello();
    }
    on_rez(integer p) { llResetScript(); }

    changed(integer c)
    {
        if (c & CHANGED_LINK)
        {
            key d = findDriver();
            if (d != driver)
            {
                driver = d; limitKmh = -1.0; hud = NULL_KEY;
                if (driver != NULL_KEY) hello();
            }
        }
    }

    listen(integer chan, string name, key id, string m)
    {
        list p = llParseString2List(m, ["|"], []);
        if (llList2String(p, 0) != "HUD") return;
        // only the driver's HUD may command us
        if (llGetOwnerKey(id) != driver) return;
        hud = id; hudHeard = clock;
        string op = llList2String(p, 1);
        if (op == "HELLO") hello();
        else if (op == "LIMIT") limitKmh = (float)llList2String(p, 2);
    }

    collision_start(integer n)
    {
        if (driver == NULL_KEY || clock < cooldown) return;
        integer i;
        for (i = 0; i < n; ++i)
        {
            string nm = llToLower(llDetectedName(i));
            if (llSubStringIndex(nm, "pothole") >= 0) { tellHud("POTHOLE"); cooldown = clock + 0.7; return; }
            float v = llVecMag(llGetVel() - llDetectedVel(i));
            if (v < MIN_IMPACT) jump next;
            tellHud("HIT|" + (string)v + "|" + zoneOf(llDetectedPos(i)) + "|" + llDetectedName(i));
            cooldown = clock + 0.7;
            return;
            @next;
        }
    }

    land_collision_start(vector pos)
    {
        if (driver == NULL_KEY || clock < cooldown) return;
        float vz = llFabs(lastVel.z);
        if (vz > 1.5) { tellHud("BUMP|" + (string)((vz - 1.5) / 4.0)); cooldown = clock + 0.7; }
    }

    timer()
    {
        float dt = llGetAndResetTime(); clock += dt;
        vector vel = llGetVel();
        lastVel = vel;
        if (driver == NULL_KEY) return;
        if (limitKmh >= 0.0 && clock - hudHeard > HUD_TIMEOUT) limitKmh = -1.0;   // HUD gone: don't strand the car
        if (limitKmh < 0.0) return;
        if (limitKmh == 0.0)
        {   // engine dead: hold it still (gravity still applies)
            if (llVecMag(<vel.x, vel.y, 0.0>) > 0.2) llSetVelocity(<0.0, 0.0, vel.z>, FALSE);
            llSetAngularVelocity(ZERO_VECTOR, FALSE);
            return;
        }
        float cap = limitKmh / 3.6;
        float sp = llVecMag(<vel.x, vel.y, 0.0>);
        if (sp > cap) { vector h = <vel.x, vel.y, 0.0> * (cap / sp); llSetVelocity(<h.x, h.y, vel.z>, FALSE); }
    }
}
