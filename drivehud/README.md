# DriveHUD (Second Life): side project

A driver's HUD for SL roleplay sims: a cluster in the 0BIDII design language (with 0BIDII Link's fuel gauge) on top of a vehicle sim (fuel, oil, coolant, damage, tires, limp mode), with diagnostics for roleplay mechanics. It works in any car, and gets full realism in cars carrying the Car Module. This is separate from the 0BIDII car app.

**Status:** v0.6. Not yet compiled or tested in-world.

![DriveHUD, dark theme](previews/preview_driving_dark.png)

More in [`previews/`](previews/): warning state, parked, the light theme, and all the warning symbols.

| File | What it is |
|---|---|
| [`Build_Guide.md`](Build_Guide.md) | Step-by-step in-world build, commands, protocol, troubleshooting |
| [`SPEC.md`](SPEC.md) | Design decisions, architecture, sim model, v0.6 backlog |
| `scripts/DriveHUD_Display.lsl` | HUD root prim, rendering only |
| `scripts/DriveHUD_Engine.lsl` | HUD root prim, the sim, persistence, logging, radar broadcast |
| `scripts/DriveHUD_CarModule.lsl` | Root prim of cars you own: real collisions + enforcement |
| `scripts/DriveHUD_Pump.lsl` | Fuel pump object |
| `scripts/DriveHUD_Radar.lsl` | Police radar gun |
| `drivehud_textures.py` | Regenerates all textures, previews and the LSL layout: `python3 drivehud_textures.py textures` (needs Pillow) |
| `fonts/` | Barlow (SIL Open Font License), the typeface 0BIDII uses |

Generated textures aren't committed (only the previews). Run the script to make them.
