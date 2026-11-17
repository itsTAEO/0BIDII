# DriveHUD (Second Life): side project

A driver's HUD for SL roleplay sims: an 11th-gen Civic Si-style cluster on top of a vehicle sim (fuel, oil, coolant, damage, tires, limp mode), with diagnostics for roleplay mechanics. It works in any car, and gets full realism in cars carrying the Car Module. This is separate from the 0BIDII car app.

**Status:** v0.5. Not yet compiled or tested in-world.

| File | What it is |
|---|---|
| [`Build_Guide.md`](Build_Guide.md) | Step-by-step in-world build, commands, protocol, troubleshooting |
| [`SPEC.md`](SPEC.md) | Design decisions, architecture, sim model, v0.6 backlog |
| `scripts/DriveHUD_Display.lsl` | HUD root prim, rendering only |
| `scripts/DriveHUD_Engine.lsl` | HUD root prim, the sim, persistence, logging, radar broadcast |
| `scripts/DriveHUD_CarModule.lsl` | Root prim of cars you own: real collisions + enforcement |
| `scripts/DriveHUD_Pump.lsl` | Fuel pump object |
| `scripts/DriveHUD_Radar.lsl` | Police radar gun |
| `drivehud_textures.py` | Regenerates all textures + previews: `python3 drivehud_textures.py textures` (needs Pillow) |

Generated PNGs aren't committed. Run the script to make them.
