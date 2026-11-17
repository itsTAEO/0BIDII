# DriveHUD — Spec & Decisions

## Scope
- Purpose: realistic driving-RP vehicle sim + Honda Civic Si cluster HUD for Second Life. Works in ANY car (reads owner avatar's motion); full realism when the car carries the Car Module.
- Visual reference (v0.5, verified from video frames 2026-09-07): YouTube "Steering Wheel and Digital Cluster in the Honda Civic SI" (Cars With Steve). Si NORMAL mode = navy-black gradient faces, NO blue ring (faint light edge arc), regular-weight white numbers inside the tick ring, thin red glowing needle, twin red redline arcs, LED shift-light dimples on top bezel, segmented H/C + F/E side gauges with thermometer/pump icons, tach center = content + divider + clock, speedo center = "Navigation" compass oval with cardinal + red N tick, bottom row = outside temp °C | NORMAL | green odometer icon + km. SPORT mode adds a red ring.
- Mateo: LSL beginner → heavy comments, `/7 setup` lays out prims.

## Decisions
- Both modes: HUD standalone + optional Car Module in owned cars.
- Enforcement: HARD with limp mode — engine <25% or flat tire → 40 km/h cap; temp >125 → 60; fuel 0 or engine ≤2% → car stops. Standalone = warnings only.
- Fuel: full tank ≈ 6 h cruising (50 L, 0.8 L/h idle + 13 L/h × load).
- Logging: LinksetData (per-car records + last 40 events) AND HTTP POST telemetry (3 s) + events to a user URL (Google Apps Script recipe in guide).
- Police radar: HUD broadcasts JSON on -7717444 once/s while moving; Radar gun script consumes it.

## Architecture v0.5
HUD root prim holds two scripts:
- **Display** — rendering only. 51 child cubes via LAYOUT (pixel coords of 1024x512 art). Link msgs: 100 state in, 200 touch out, 300 layout cmds in. Computes clock (llGetWallclock, 12 h), cardinal from heading, LED level from rpm (>0.45 → 12 dots at 0.82), coolant digits from tempC. Panel texture = metric × sport.
- **Engine** — sim, persistence, commands, HTTP, radar. Car identity = root prim name of the seat object (`OBJECT_ROOT`), plate = object description. LSD keys `car:<name>`, `cfg` (metric, logurl, autopage, sport), `events`. State string fields: mps|rpm|gear|hdg|arrow|navM|msg|tells×9|tempC|fuelFrac|fuelCol|dil|odo|spdCol|engineOn|metric|sport|regionText.
- **CarModule** (car root) — collision_start → HIT zone from bounding box; "*pothole*" objects + hard landings; enforces LIMIT via llSetVelocity 10 Hz; releases if HUD silent 30 s.
- **Pump** — dialog → `PUMP|FUEL|liters`. **Radar** — lists cars in range, fastest first.

## Sim model (Engine) — unchanged from v0.4
- Coolant: heat 0.2+0.5·load °C/s; kc 0.0015 closed, 0.006+0.00008·kmh open (>85°C), × (0.25+0.75·cool). Warm-up ~5 min. >115 damages engine.
- Oil life 25 h / 500 km; level −1/400 h, pothole −5%; <25% → oil pressure + wear. Tires: front bald 400 km, rear /1.4, cornering ×≤4; TPMS <28, flat <15. Damage dmg=clamp((v−3)/35)·0.5 by zone. Brakes wear on decel < −1.5.
- Standalone impact: Δv > 5 m/s (zone from Δv in car frame); |Δvz| > 2.5 → pothole.
- Message priority: no fuel > overheat > oil press > limp > hit > pothole > border now > border > tpms > low fuel > service > lag > arrived > wp set > not seated.

## Protocol
−7717333: `PUMP|FUEL|L`, `SERVICE|<what>`, `CARMOD|HELLO|1|primkey|plate`, `CARMOD|HIT|mps|F/B/L/R|name`, `CARMOD|BUMP|sev`, `CARMOD|POTHOLE`; HUD→module `HUD|HELLO`, `HUD|LIMIT|kmh`.
−7717444: `{"k","d","p","c","v","h","r","x","y"}`.

## Textures (13)
dh_panel_mph, dh_panel_kmh, dh_panel_mph_sport, dh_panel_kmh_sport, dh_needle, dh_leds (2x8), dh_digits (Liberation Sans Regular, cell-filled), dh_labels (units + N..NW), dh_gears, dh_arrows, dh_msgs (2x8), dh_bars (dash segments), dh_tell.
Palette: bg #0E111A→#040508, face #1E2434→#08090E, tick #EBEEF5, needle/redline #E82824, amber #FFB214, sport ring #DC1E28.

## Constraints learned
- Min prim 0.01 m → nothing under ~22 px at PANEL 0.48×0.24.
- llList2Float on integer list elements unreliable → floats in LAYOUT.
- Orientation flags (FRONT, MIRROR_POS, MIRROR_TEX, ROT_SIGN) in Display until verified in-world.
- Attachments hear llRegionSayTo aimed at their wearer — module→HUD relies on this.
- Regular-weight digit glyphs must fill sprite cells or spacing looks gappy.

## Status
v0.5 delivered 2026-09-07. NOT compiled or tested in-world. Next: Mateo builds, reports compile errors / flags / sim feel.

## v0.6 backlog
Mechanic shop object, ignition on/off + key fob, battery/alternator + headlights telltale, tire-rotation reminder from log, next-region predictor, route notecards, lap timer, alphanumeric font sheet (replace last floating text), Honda-style radio widget in tach center as alt page.

## Files
- DriveHUD/scripts/DriveHUD_Display.lsl, DriveHUD_Engine.lsl, DriveHUD_CarModule.lsl, DriveHUD_Pump.lsl, DriveHUD_Radar.lsl
- DriveHUD/Build_Guide.md — assembly, realism table, Google Sheets logging recipe, protocol
- DriveHUD/drivehud_textures.py — regenerates all PNGs + previews
