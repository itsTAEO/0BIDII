# DRIVE HUD v0.6 — Build Guide (0BIDII-style cluster + realistic vehicle sim)

Zero LSL experience assumed. ~30 min in-world the first time. Build in a sandbox or on land you can build on.

## What you're building

A driver's cluster in the **0BIDII design language**, the same look as the 0BIDII car app: a night-navy panel with a violet glow behind each dial and Barlow type. Each dial has an open 270° track with a **violet sweep** that fills to the value and a short white pointer riding the rim, and the tach has a thick red redline band with red numerals.

- **Tach** (left): nav arrow + distance + clock in the center. Past the redline, the pointer and sweep turn red.
- **Center**: big bold speed, a TEMP bar, the gear, **0BIDII Link's fuel gauge** (10 bars, red reserve block, F, and a % that goes amber when low), and the drive mode (NORMAL / SPORT).
- **Speedo** (right): **one info module** in its center, like a real car's driver display. When warning lights are on, it shows the **real warning-light symbol** with a message under it (fuel pump, maintenance wrench, oil can, coolant thermometer, TPMS, brake, check engine, collision, reduced-power turtle, key), reds first, **switching to the next warning every 2.5 s**. Sim events (collision, pothole, region border, waypoint) take over while they last. With nothing on, it shows the heading. Sim dilation sits below it. The sweep turns amber or red with speed warnings (limp mode, region border).
- **Bottom**: coolant °C on the left, odometer on the right.
- **Dark and light themes**, just like 0BIDII: `/7 theme dark|light|auto` (auto follows the sim's sun).

Under it runs a vehicle simulation: fuel, oil, coolant warm-up and overheating, engine health, body damage by zone, tires (wear/pressure/TPMS), brakes, suspension — **per car, saved so it survives relog**. Works in any car by watching your motion; put the **Car Module** in cars you own for real collision events and hard consequences (limp mode / dead engine).

One panel prim with the gauge artwork, plus **49 identical little cubes**. You don't position or name anything by hand — `/7 setup` does it.

Scripts:

| Script                    | Where it goes                               |
|---------------------------|---------------------------------------------|
| `DriveHUD_Display.lsl`    | HUD panel (root prim)                       |
| `DriveHUD_Engine.lsl`     | HUD panel (root prim) — same prim, 2 scripts|
| `DriveHUD_CarModule.lsl`  | ROOT prim of each car you own (optional)    |
| `DriveHUD_Pump.lsl`       | any prim you want to be a gas pump          |
| `DriveHUD_Radar.lsl`      | a police radar gun (rez or wear)            |

Textures: run `python3 drivehud_textures.py textures` (needs Pillow; the Barlow font is bundled in `fonts/`). You get:

| File                     | What it is                                              |
|--------------------------|---------------------------------------------------------|
| `dh_panel_mph.png`       | cluster art, dark theme, speedo 0-160 mph               |
| `dh_panel_kmh.png`       | cluster art, dark theme, speedo 0-260 km/h              |
| `dh_panel_mph_light.png` / `dh_panel_kmh_light.png` | light theme (**optional**)   |
| `dh_needle.png`          | the short rim pointer (rotated + tinted by the script)  |
| `dh_digits.png`          | 8×2: 0-9, blank, . - ° : %                              |
| `dh_bigdigits.png`       | 8×2: bold digits for the big speed                      |
| `dh_labels.png`          | 4×8: km/h mph km mi m ft blank ARRIVED NORMAL SPORT     |
| `dh_gears.png`           | 4×4: P R N D 1 2 3 4 5 6                                |
| `dh_card.png`            | 4×4: N…NW for the heading                               |
| `dh_arrows.png`          | 4×4: turn arrows, pin, dot                              |
| `dh_msgs.png`            | 2×16: info-module messages (tinted per warning)         |
| `dh_hbar.png`            | 2×16: TEMP bar fill, 32 levels                          |
| `dh_fuelsegs.png`        | 2×16: Link fuel gauge, 0-10 bars lit                    |
| `dh_icons.png`           | 4×4: warning-light symbols (tinted amber/red by the script) |

`preview_*.png` are just for you: parked, driving, warning (dark), driving (light), and `preview_icons.png` with every warning symbol. `layout_lsl.txt` is the LAYOUT list the Display script uses; it's already pasted in.

## Step 1 — Upload the textures

1. Viewer menu **Build → Upload → Image** (Ctrl+U), or **Bulk upload** to do them all at once. L$10 each on the main grid: 13 required (L$130), plus 2 more (L$20) if you want the light theme. **Free on the Aditi beta grid** if you want to test there first.
2. Inventory names must stay exactly as the filenames minus `.png` (the viewer does that automatically). The script finds them **by name**, so don't rename.

> Tip: leave "lossless compression" unchecked; they're small and compress fine. Do NOT tick "temporary" — temp textures vanish.

## Step 2 — Rez the panel

1. **Build** (Ctrl+B), click the ground to rez a box.
2. **General** tab → name it `DriveHUD`.
3. Don't bother with size/texture — the script sets all of that.

## Step 3 — Rez 49 cubes

1. Rez another box. Size doesn't matter (script resizes).
2. Shift-drag it to copy. Repeat until you have **49** cubes. Don't rename them. Clustered near the panel is fine; they just need to be selectable.
   - Fast way: copy once → 2, select both and copy → 4, → 8, → 16, → 32, → 64 (spares are fine — the script hides extras).

Two of the cubes become the violet sweep arcs. The script turns them into hollow cylinders by itself, so there's nothing special to do.

## Step 4 — Link

1. Drag-select all the cubes (or shift-click them all).
2. **Shift-click the panel LAST.** Last-selected = root. This is the one thing you can't get wrong.
3. **Ctrl+L**. Panel highlights yellow, cubes blue.
4. Sanity check: with the linkset selected, the edit window says "Objects: 50" (or more with spares).

## Step 5 — Load the panel

1. Edit the panel, **Content** tab.
2. Drag all the `dh_*` textures from your inventory into the Content tab.
3. Inventory → **New Script**, name it `DriveHUD_Display`. Open, select all, delete, paste `DriveHUD_Display.lsl`, **Save** → "Compile successful."
4. Again: **New Script** named `DriveHUD_Engine`, paste `DriveHUD_Engine.lsl`, Save.
5. Drag BOTH scripts into the panel's Content tab.
6. You'll see: `DISPLAY: no laid-out prims found. Link 49 cubes to this panel, then type /7 setup` and `DRIVE HUD v0.6 engine online.`

## Step 6 — `/7 setup`

Type `/7 setup` in local chat. In about a second every cube snaps into place, gets its texture, and the panel becomes the cluster. You'll get `Layout applied to 49 prims.`

If it says you're short on prims: rez more, **unlink** (Ctrl+Shift+L), re-select everything with panel last, relink, `/7 setup` again.

## Step 7 — Attach & fix orientation

1. Right-click the object → **Take**. In inventory, right-click → **Attach to HUD → Bottom** (or Top Left, your call).
2. Look at it. Then, in order:

| You see…                                | Fix (top of the Display script, then Save, then `/7 layout`) |
|-----------------------------------------|--------------------------------------------------|
| Just the panel, no digits/pointers      | `FRONT = -1.0`                                   |
| Layout is left-right mirrored (tach on the right) | `MIRROR_POS = TRUE`                   |
| Digits are mirror-image (backwards 3s)  | `MIRROR_TEX = TRUE`                              |
| Pointers sweep the wrong way (speed up → pointer goes left) | `ROT_SIGN = -1.0`            |
| Too big / too small                     | `/7 scale 0.8` (or 1.3, etc.) — no script edit   |

3. **Check the violet arcs:** type `/7 sweeptest`. Both pointers run from 0 to full, and each violet arc should grow along with its pointer, starting at 0 and going clockwise.

| During `/7 sweeptest` you see…            | Fix                                   |
|-------------------------------------------|---------------------------------------|
| The arc grows from the wrong end (from max back toward 0) | `SWEEP_FLIP = TRUE`   |
| The arc is the right length but rotated (starts at the top, the side, …) | `SWEEP_TURN = 90` (then 180, 270 until it lines up) |
| No arcs at all                            | `FRONT` is probably wrong too; fix that first |

These flags exist because SL's HUD coordinate conventions are annoying and I'd rather you flip one number than me guess wrong. You'll most likely need zero or one of them.

4. To move the HUD on screen: right-click it → Edit → drag the arrows.

## Step 8 — Test drive

- On foot: gear **P**, tach at 0, "Not in a vehicle" in the speedo, fuel gauge greyed out.
- Sit in any car: you get `Engine on: <car name> (new car — fresh record). Fuel 50 L, oil 100%, temp 20°C.` Gear **N**, tach at idle with a short violet sweep, the TEMP bar violet (cold) and the speedo showing the coolant symbol with "Engine cold", coolant digits bottom-left read 20°C. Watch it climb to ~85-90°C over about 5 minutes; the bar turns green and the speedo goes back to the heading once warm.
- Drive: the speed pointer, sweep and big digits move together; the tach "shifts" through 1-6, and past 6.5 the tach pointer and sweep turn red. Clock in the tach center is SL time. The fuel gauge drops a bar at a time (full tank ≈ 6 h of cruising); under 12% the % turns amber. Odometer counts.
- Hit something at speed: `*CRUNCH* F impact at 42 km/h`, the collision symbol + "Collision detected" in the speedo, then "Body damage" joins the warning rotation. A hard front hit damages the radiator → temp creeps up under load → overheating → engine health drops → LIMP (the speedo sweep goes amber).
- Aim at a sim edge: the border symbol + "Region border ahead" / "Region border now" (speedo sweep amber, then red).
- Several warnings at once (say low fuel, overheating and a low tire): the speedo info module steps through them every 2.5 s, reds first.
- `/7 status` any time for the full report. `/7 page` flips the floating text to the maintenance summary.
- `/7 theme light`: light panel and colors, like 0BIDII's light mode. `/7 theme auto` follows the sim's sun.
- Touch: **mph label** = units (swaps the dial art), **arrow** = set/clear waypoint, **mode label** = NORMAL/SPORT, **warning icon / odometer** = status, **panel** = help.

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
| Engine      | 100→0. Loses health from overheating, no oil, front collisions. <60% CHECK ENG, <25% LIMP (40 km/h cap), ≤2% dead. | — |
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
| `/7 sweeptest`   | run both dials 0→full to check the violet arcs line up |
| `/7 wp` / `/7 wp clear` | set / remove waypoint                          |
| `/7 units`       | mph ↔ km/h — swaps the speedo dial art too            |
| `/7 mode sport` / `normal` | drive mode: SPORT turns the tach sweep red   |
| `/7 theme dark` / `light` / `auto` | 0BIDII dark or light colors; auto follows the sim's sun |
| `/7 reset`       | reset trip (odometer is per car and never resets)     |
| `/7 status`      | full car report in chat                               |
| `/7 page [auto]` | floating text: region ↔ maintenance (auto = alternate) |
| `/7 service X`   | oil, rotate, tires, air, brakes, coolant, repair, all |
| `/7 refuel 20`   | add liters (RP without a pump)                        |
| `/7 tank 60`     | set this car's tank size                              |
| `/7 log`         | last 40 events in chat                                |
| `/7 logurl URL`  | set / `logurl off` the HTTP logging endpoint          |
| `/7 newcar`      | wipe this car's record                                |
| `/7 help`        | list                                                  |

## Tweaking the look

- **Colors, fonts, positions**: everything lives in `drivehud_textures.py`. The palettes at the top are copied from 0BIDII's `dash.html` (dark + light) and Link's fuel gauge. Edit, rerun `python3 drivehud_textures.py textures`, re-upload only the PNGs that changed, and replace them in the panel's Content tab (same names).
- **Moving an element**: change its `L(...)` line in the script's LAYOUT section, rerun it, then paste the new `textures/layout_lsl.txt` over the `list LAYOUT = [...]` in `DriveHUD_Display.lsl`. Save, `/7 layout`. The art and the script come from the same numbers, so they stay lined up.
- **Tint colors in-world** (what the script colors digits, warnings and arcs with) are the `DARK` / `LIGHT` lists at the top of the Display script.
- **Warning rotation speed**: `ROTATE_SECS` at the top of the Display script (default 2.5).
- **Gear feel**: `GEAR_TOPS` (km/h where each simulated gear tops out), `RPM_IDLE`, `RPM_SHIFT` in the Engine script.
- **Speedo range** is baked into the panel art (160 mph / 260 km/h). Change the `dial(...)` calls in the Python and the `/ 160.0` / `/ 260.0` in the Display script's `render()` together.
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
- **`/7 theme light` but the panel stays dark** → the two `dh_panel_*_light` textures aren't in the panel. The digits and warnings still switch colors; upload those two for the full light look.
- **Digits show but are the wrong glyph / all zeros** → wrong sheet on a prim. `/7 layout` re-applies textures.
- **Some prims show a blurry grey square** → texture still loading; give it 10 s. If it persists, that texture failed to upload — re-upload.
- **Violet arcs in the wrong place, or a solid ring/pie instead of an arc** → run `/7 sweeptest` and use the table in Step 7. If you see a filled pie, the cylinder didn't get its hollow; `/7 layout` re-applies it.
- **Floating region text overlaps the mode label** → floating text sits above its carrier; nudge the `region` row's center y (452) down in the Python's LAYOUT, regenerate, paste, `/7 layout`.
- **"Engine stalled" the moment I sat down** → that car's saved record is empty. `/7 refuel 50` or `/7 newcar`.
- **Car module says nothing** → it must be in the ROOT prim, and the car needs a sit target or seated avatar in the linkset. Re-sit.
- **Car won't move / crawls** → you're in limp mode or dead. `/7 status` tells you why; `/7 service repair` + `/7 refuel` fixes it (RP cost is on you).
- **Logging not arriving** → Apps Script must be deployed as *Anyone* can access, and the URL must end in `/exec`. `/7 log` shows events are being recorded locally regardless.
- **Pointer doesn't line up with the numbers** → the dial sweep is 270° starting at 7:30 o'clock; if it's offset by a constant, `ROT_SIGN` is the fix; if it's stretched, the speedo range in `render()` doesn't match the dial art.
- **Speed reads 0 while driving** → not actually seated, or the car is frozen at a region crossing.

## Ideas for next versions

1. Mechanic shop object with a menu + RP pricing (protocol already supports `SERVICE|...`)
2. Ignition: engine off/on by command instead of auto-start on sit (key fob RP)
3. Battery + alternator, headlights telltale
4. Tire-rotation reminder computed from the log
5. Next-region predictor, route notecards, lap timer
6. Fuel range under the fuel gauge, like Link's "mi range"
7. A small "2/4" pager under the warning module when several warnings are up
8. Alphanumeric font sheet to replace the floating region text
