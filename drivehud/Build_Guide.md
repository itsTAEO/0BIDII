# DRIVE HUD v0.5 — Build Guide (Civic Si cluster + realistic vehicle sim)

Zero LSL experience assumed. ~30 min in-world the first time. Build in a sandbox or on land you can build on.

## What you're building

The 11th-gen Civic Si cluster, matched to the Cars With Steve video: shift-light LED bar across the top bezel, tach on the left (nav arrow + distance + clock in its center, twin red arcs at redline), digital speed in the middle, speedo on the right (message line + a compass dish: rotating tick ring, big cardinal, degrees), segmented H/C coolant and F/E fuel gauges on the sides, coolant °C / drive mode / green odometer along the bottom, and a **telltale strip** on the bottom edge (FUEL, OIL LIFE, OIL PRESS, TEMP, TPMS, BRAKE, CHECK ENGINE, DAMAGE, LIMP). Thin red glowing needles. `/7 mode sport` swaps to the red-ring SPORT theme.

Under it runs a vehicle simulation: fuel, oil, coolant warm-up and overheating, engine health, body damage by zone, tires (wear/pressure/TPMS), brakes, suspension — **per car, saved so it survives relog**. Works in any car by watching your motion; put the **Car Module** in cars you own for real collision events and hard consequences (limp mode / dead engine).

One panel prim with the gauge artwork, plus **52 identical little cubes**. You don't position or name anything by hand — `/7 setup` does it.

Scripts (all in the zip):

| Script                    | Where it goes                               |
|---------------------------|---------------------------------------------|
| `DriveHUD_Display.lsl`    | HUD panel (root prim)                       |
| `DriveHUD_Engine.lsl`     | HUD panel (root prim) — same prim, 2 scripts|
| `DriveHUD_CarModule.lsl`  | ROOT prim of each car you own (optional)    |
| `DriveHUD_Pump.lsl`       | any prim you want to be a gas pump          |
| `DriveHUD_Radar.lsl`      | a police radar gun (rez or wear)            |

Files you need (all in the `textures/` folder):

| File               | What it is                                          |
|--------------------|-----------------------------------------------------|
| `dh_panel_mph.png` | cluster art NORMAL, speedo 0-160 mph                |
| `dh_panel_kmh.png` | cluster art NORMAL, speedo 0-260 km/h               |
| `dh_panel_mph_sport.png` / `dh_panel_kmh_sport.png` | SPORT theme (red ring)    |
| `dh_needle.png`    | thin red needle with glow (rotated by the script)   |
| `dh_leds.png`      | 2×8: shift-light LED bar, 13 levels                 |
| `dh_card.png`      | 4×4: big cardinals N…NW for the compass             |
| `dh_ring.png`      | compass tick ring with red N notch (rotates)        |
| `dh_digits.png`    | 4×4: 0-9, blank, . - ° : %                          |
| `dh_labels.png`    | 4×8: km/h mph km mi m ft blank ARRIVED + N…NW       |
| `dh_gears.png`     | 4×4: P R N D 1 2 3 4 5 6                            |
| `dh_arrows.png`    | 4×4: turn arrows, pin, dot                          |
| `dh_msgs.png`      | 2×8: Honda-style center messages                    |
| `dh_bars.png`      | 4×4: segmented dash fill for the side gauges        |
| `dh_tell.png`      | 4×8: telltale pills (tinted by the script)          |

`preview_*.png` are just for you — parked, driving, and border-warning states.

## Step 1 — Upload the fifteen textures

1. Viewer menu **Build → Upload → Image** (Ctrl+U), or **Bulk upload** to do all fifteen at once. L$10 each on the main grid (L$150). Skip the two `_sport` panels if you don't care about the SPORT theme (the script still wants them present — upload a copy of the normal ones under those names if you're cheap). **Free on the Aditi beta grid** if you want to test there first.
2. Inventory names must stay exactly as the filenames minus `.png` (the viewer does that automatically). The script finds them **by name**, so don't rename.

> Tip: leave "lossless compression" unchecked; they're small and compress fine. Do NOT tick "temporary" — temp textures vanish.

## Step 2 — Rez the panel

1. **Build** (Ctrl+B), click the ground to rez a box.
2. **General** tab → name it `DriveHUD`.
3. Don't bother with size/texture — the script sets all of that.

## Step 3 — Rez 52 cubes

1. Rez another box. Size doesn't matter (script resizes).
2. Shift-drag it to copy. Repeat until you have **52** cubes. Don't rename them. Clustered near the panel is fine; they just need to be selectable.
   - Fast way: copy once → 2, select both and copy → 4, → 8, → 16, → 32, → 64 (spares are fine — the script hides extras).

## Step 4 — Link

1. Drag-select all 52 cubes (or shift-click them all).
2. **Shift-click the panel LAST.** Last-selected = root. This is the one thing you can't get wrong.
3. **Ctrl+L**. Panel highlights yellow, cubes blue.
4. Sanity check: with the linkset selected, the edit window says "Objects: 53" (or similar).

## Step 5 — Load the panel

1. Edit the panel, **Content** tab.
2. Drag all fifteen `dh_*` textures from your inventory into the Content tab.
3. Inventory → **New Script**, name it `DriveHUD_Display`. Open, select all, delete, paste `DriveHUD_Display.lsl`, **Save** → "Compile successful."
4. Again: **New Script** named `DriveHUD_Engine`, paste `DriveHUD_Engine.lsl`, Save.
5. Drag BOTH scripts into the panel's Content tab.
6. You'll see: `DISPLAY: no laid-out prims found. Link 52 cubes to this panel, then type /7 setup` and `DRIVE HUD v0.5 engine online.`

## Step 6 — `/7 setup`

Type `/7 setup` in local chat. In about a second every cube snaps into place, gets its texture, and the panel becomes the cluster. You'll get `Layout applied to 52 prims.`

If it says you're short on prims: rez more, **unlink** (Ctrl+Shift+L), re-select everything with panel last, relink, `/7 setup` again.

## Step 7 — Attach & fix orientation

1. Right-click the object → **Take**. In inventory, right-click → **Attach to HUD → Bottom** (or Top Left, your call).
2. Look at it. Then, in order:

| You see…                                | Fix (top of script, then Save, then `/7 layout`) |
|-----------------------------------------|--------------------------------------------------|
| Just the panel, no digits/needles       | `FRONT = -1.0`                                   |
| Layout is left-right mirrored (tach on the right) | `MIRROR_POS = TRUE`                   |
| Digits are mirror-image (backwards 3s)  | `MIRROR_TEX = TRUE`                              |
| Needles sweep the wrong way (speed up → needle goes left) | `ROT_SIGN = -1.0`               |
| Too big / too small                     | `/7 scale 0.8` (or 1.3, etc.) — no script edit   |

These flags exist because SL's HUD coordinate conventions are annoying and I'd rather you flip one number than me guess wrong. You'll most likely need zero or one of them.

3. To move the HUD on screen: right-click it → Edit → drag the arrows.

## Step 8 — Test drive

- On foot: gear **P**, tach at 0, "Not in a vehicle."
- Sit in any car: you get `Engine on: <car name> (new car — fresh record). Fuel 50 L, oil 100%, temp 20°C.` Gear **N** (amber), tach at idle, H/C gauge one blue dash, coolant digits bottom-left read 20°C. Watch it climb to ~85-90°C over about 5 minutes.
- Drive: speed needle + digits, tach "shifts" through 1-6, the LED bar across the top fills green → amber → red toward redline. Clock in the tach center is SL time. Fuel drops slowly (full tank ≈ 6 h of cruising). Odometer counts.
- Hit something at speed: `*CRUNCH* F impact at 42 km/h`, "Collision detected", DAMAGE telltale. A hard front hit damages the radiator → temp creeps up under load → overheating → engine health drops → LIMP.
- Aim at a sim edge: "Region border ahead" / "REGION BORDER NOW".
- `/7 status` any time for the full report. `/7 page` flips the center text to the maintenance summary.
- Touch: **mph label** = units (swaps the dial art), **arrow** = set/clear waypoint, **center text** = page, **telltales / odometer** = status, **panel** = help.

## Step 9 — Car Module (cars you own)

1. Edit your car → Content tab of the **root** prim → drop in a New Script with `DriveHUD_CarModule.lsl` pasted in.
2. Set the car's **Description** field to its license plate, e.g. `NJ 4ABC12`. That's what radar guns see.
3. Sit in it. HUD says `Car module connected (NJ 4ABC12).` Now collisions are real events with zones, potholes register, and when the HUD says limp/dead the module holds the car to it.
4. Potholes: any object whose name contains `pothole` triggers a pothole hit when the car touches it. Make a flat invisible prim, name it `pothole`, drop it on a road. Hard landings after a jump also count.
5. Without the module (someone else's car): the HUD estimates impacts from sudden speed changes and warns, but can't stop the car. Honor system.

## Step 10 — Fuel pump & radar gun

- Pump: rez a prim, drop `DriveHUD_Pump.lsl` in. Touch → pick liters → the driver's HUD fills the tank (driver must be within 10 m). Or RP anywhere with `/7 refuel 20`.
- Radar: drop `DriveHUD_Radar.lsl` in a prim, wear it. Floating text lists cars in range, fastest first, red when over the limit. `/8 limit 35`, `/8 units`, `/8 range 80`.

## Realism model (so you can tune it)

| System      | How it behaves                                                                                   | Knob in Engine script |
|-------------|--------------------------------------------------------------------------------------------------|-----------------------|
| Fuel        | 0.8 L/h idle + up to 13 L/h under load, +30% while cold. Empty → engine dies.                    | `BURN_IDLE`, `BURN_LOAD`, `DEFAULT_TANK`, `/7 tank 60` per car |
| Coolant     | Warms 20→85°C in ~5 min, thermostat holds ~85-90. Damaged radiator (front hit) or low oil → overheats. >115°C eats engine health. | `AMBIENT_C`, cooling constants in `update()` |
| Oil         | Life 100→0 over 25 engine-hours or 500 km. Level drops slowly; oil-pan pothole strikes drop it 5%. <25% level = oil pressure warning + engine wear. | `OIL_HOURS`, `OIL_KM` |
| Engine      | 100→0. Loses health from overheating, no oil, front collisions. <60% CHECK ENGINE, <25% LIMP (40 km/h cap), ≤2% dead. | — |
| Tires       | Front bald in ~400 km, rear ~560. Cornering wears faster. Rotate to even it out. Slow natural leak; potholes and side hits knock pressure out. <28 psi TPMS, <15 psi flat → LIMP. | `TIRE_KM` |
| Brakes      | Wear on hard decelerations.                                                                       | — |
| Damage      | Impact ≥ 3 m/s. Zone from contact point. Front hits also hit radiator + engine.                  | `impact()` |
| Service     | `/7 service oil / rotate / tires / air / brakes / coolant / repair / all`                         | — |

Everything persists per car name in the HUD's LinksetData. `/7 newcar` wipes the record for the car you're in.

## Logging to Google Sheets (5 minutes)

1. New Google Sheet → **Extensions → Apps Script**. Paste:

```javascript
function doPost(e) {
  var d = JSON.parse(e.postData.contents);
  var sh = SpreadsheetApp.getActiveSpreadsheet().getSheetByName(d.type) ||
           SpreadsheetApp.getActiveSpreadsheet().insertSheet(d.type);
  var keys = Object.keys(d);
  if (sh.getLastRow() === 0) sh.appendRow(keys);
  sh.appendRow(keys.map(function(k){ return typeof d[k] === 'object' ? JSON.stringify(d[k]) : d[k]; }));
  return ContentService.createTextOutput("ok");
}
```
2. **Deploy → New deployment → Web app**, Execute as *Me*, Who has access *Anyone*. Copy the URL.
3. In SL: `/7 logurl https://script.google.com/macros/s/.../exec`
4. You get a `telemetry` tab (a row every 3 s while driving: speed, rpm, gear, fuel, temp, oil, damage, tires, position) and an `event` tab (collisions, potholes, refuels, services, region crossings). That's the dataset for tire-rotation reminders, police radar history, whatever you build next.

Any endpoint that accepts JSON POST works — your own server, a Discord webhook relay, etc.

## Chat commands (channel 7)

| Command          | Does                                                  |
|------------------|-------------------------------------------------------|
| `/7 setup`       | first-time: name + arrange + texture all child prims  |
| `/7 layout`      | re-arrange after you change a flag or SCALE           |
| `/7 scale 1.2`   | resize whole HUD live                                 |
| `/7 wp` / `/7 wp clear` | set / remove waypoint                          |
| `/7 units`       | mph ↔ km/h — swaps the speedo dial art too            |
| `/7 mode sport` / `normal` | cluster theme (red-ring SPORT like the real car) |
| `/7 reset`       | reset trip (odometer is per car and never resets)     |
| `/7 status`      | full car report in chat                               |
| `/7 page [auto]` | center text: region ↔ maintenance (auto = alternate)  |
| `/7 service X`   | oil, rotate, tires, air, brakes, coolant, repair, all |
| `/7 refuel 20`   | add liters (RP without a pump)                        |
| `/7 tank 60`     | set this car's tank size                              |
| `/7 log`         | last 40 events in chat                                |
| `/7 logurl URL`  | set / `logurl off` the HTTP logging endpoint          |
| `/7 newcar`      | wipe this car's record                                |
| `/7 help`        | list                                                  |

## Tweaking the look

- **Colors, tile layout, fonts**: edit `drivehud_textures.py`, rerun `python3 drivehud_textures.py textures`, re-upload only the PNGs that changed, replace them in the panel's Content tab (same names). No script change needed unless you moved things.
- **Moving an element**: change its pixel row in the `LAYOUT` list at the top of the script (center x, center y, width, height in panel pixels — same numbers as the Python preview), Save, `/7 layout`.
- **Gear feel**: `GEAR_TOPS` (km/h where each simulated gear tops out), `RPM_IDLE`, `RPM_SHIFT`.
- **Speedo range** is baked into the panel art (160 mph / 260 km/h). Change `range(0, 161, 20)` in the Python and `speedoFrac()` in the script together.
- Keep every prim ≥ ~22 px in both dimensions; SL clamps prims to 0.01 m minimum and the sprite will distort.

## Protocol (for building your own pumps, shops, radar)

Channel **-7717333** (objects → HUD, use `llRegionSayTo(driverKey, ...)`; must be within 10 m unless it's the car module):
- `PUMP|FUEL|<liters>` — add fuel
- `SERVICE|oil` (or rotate/tires/air/brakes/coolant/repair/all) — a mechanic shop object
- `CARMOD|HELLO|1|<primkey>|<plate>`, `CARMOD|HIT|<m/s>|<F|B|L|R>|<name>`, `CARMOD|BUMP|<severity>`, `CARMOD|POTHOLE` — car module → HUD
- HUD → module: `HUD|HELLO`, `HUD|LIMIT|<kmh>` (-1 none, 0 engine dead)

Channel **-7717444**: HUD broadcasts once a second while moving:
`{"k":carkey,"d":driver,"p":plate,"c":carname,"v":kmh,"h":heading,"r":region,"x":x,"y":y}`

## Troubleshooting

- **"Missing texture in panel contents: dh_xxx"** → it's not in the Content tab, or its name is off. Rename in inventory, drag in again.
- **Digits show but are the wrong glyph / all zeros** → wrong sheet on a prim. `/7 layout` re-applies textures.
- **Some prims show a blurry grey square** → texture still loading; give it 10 s. If it persists, that texture failed to upload — re-upload.
- **Region text overlaps the speed digits or gear** → floating text sits above its carrier; nudge the `region` row's center y (296) in the Display script, `/7 layout`.
- **"Engine stalled" the moment I sat down** → that car's saved record is empty. `/7 refuel 50` or `/7 newcar`.
- **Car module says nothing** → it must be in the ROOT prim, and the car needs a sit target or seated avatar in the linkset. Re-sit.
- **Car won't move / crawls** → you're in limp mode or dead. `/7 status` tells you why; `/7 service repair` + `/7 refuel` fixes it (RP cost is on you).
- **Logging not arriving** → Apps Script must be deployed as *Anyone* can access, and the URL must end in `/exec`. `/7 log` shows events are being recorded locally regardless.
- **Needle doesn't line up with the numbers** → gauge sweep is 270° starting at 7:30 o'clock; if it's offset by a constant, `ROT_SIGN` is the fix; if it's stretched, `speedoFrac()` denominator doesn't match the dial art.
- **Speed reads 0 while driving** → not actually seated, or the car is frozen at a region crossing.
- **Sharp-turn arrows look a bit odd** → known; they're the ugliest sprites in the set. Redraw them in the Python if it bugs you, or tell me.

## v0.5 ideas

1. Mechanic shop object with a menu + RP pricing (protocol already supports `SERVICE|...`)
2. Ignition: engine off/on by command instead of auto-start on sit (key fob RP)
3. Battery + alternator, headlights telltale
4. Tire-rotation reminder computed from the log
5. Next-region predictor, route notecards, lap timer
6. Alphanumeric font sheet to replace the last floating text
