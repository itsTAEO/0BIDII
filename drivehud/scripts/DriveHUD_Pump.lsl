// =====================================================================
//  DRIVE HUD v0.4  —  FUEL PUMP   (drop into any prim; make it look like a pump)
//  Touch → pick an amount → the driver's DriveHUD adds fuel to their current car.
//  Driver must be within 10 m (the HUD enforces that). Price is RP flavor only.
// =====================================================================
integer CAR_CHANNEL = -7717333;
float   PRICE_PER_L = 3.0;      // L$ per liter, text only
integer dlgChan; integer dlgHandle; key customer;

default
{
    state_entry()
    {
        dlgChan = -1000000 - (integer)llFrand(1000000.0);
        llSetText("⛽ FUEL\ntouch to fill", <1,1,1>, 1.0);
    }
    touch_start(integer n)
    {
        customer = llDetectedKey(0);
        if (dlgHandle) llListenRemove(dlgHandle);
        dlgHandle = llListen(dlgChan, "", customer, "");
        llDialog(customer, "How much fuel?  (L$" + (string)((integer)PRICE_PER_L) + "/L)", ["10 L", "20 L", "40 L", "60 L"], dlgChan);
        llSetTimerEvent(60.0);
    }
    listen(integer c, string name, key id, string m)
    {
        float liters = (float)llGetSubString(m, 0, 1);
        llRegionSayTo(id, CAR_CHANNEL, "PUMP|FUEL|" + (string)liters);
        llSay(0, name + " pumped " + (string)((integer)liters) + " L for L$" + (string)((integer)(liters * PRICE_PER_L)) + ".");
        llListenRemove(dlgHandle); dlgHandle = 0; llSetTimerEvent(0.0);
    }
    timer() { if (dlgHandle) llListenRemove(dlgHandle); dlgHandle = 0; llSetTimerEvent(0.0); }
}
