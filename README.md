# 0BIDII

A self-built OBD-II toolkit for a **2023 Honda Civic Si**. It started as a laptop scanner and grew into a small family of apps:

| Piece | Folder | What it is | Status |
|---|---|---|---|
| **0BIDII** | [`app/`](app/) | Desktop OBD-II app (Fedora). Talks to a Veepeak OBDCheck BLE adapter and uses a Civic-cluster-style dashboard. | Working, source being imported |
| **0BIDII Link** | [`link/`](link/) | Phone-friendly companion (iPhone) for everyday-driver info. It rebuilds what HondaLink used to show: fuel, oil life, mileage, warning lamps. | Planned |
| **0BIDII Server** | [`server/`](server/) | A self-hosted build for the ZimaOS home server, so nothing needs installing on the laptop or phone. Includes a maintenance log. | Planned |
| **DriveHUD** | [`drivehud/`](drivehud/) | A Second Life driving HUD for roleplay sims, with diagnostics for RP mechanics. | Prototype (LSL) |

## Hardware

- **Car:** 2023 Honda Civic Si
- **Adapter:** Veepeak OBDCheck BLE (ELM327-compatible, Bluetooth LE)
- **Laptop:** Fedora Linux
- **Phone:** iPhone

## Features (0BIDII desktop)

- Live data on a dashboard styled after the Civic's digital cluster, with dark and light themes
- Read and clear trouble codes
- Module resets and writes, **behind safety checks**
- Oil-life estimator, plus a read-only scan for Honda's own oil-life value
- Claude integration
- Packaged as an RPM; runs in its own app window, with browser mode as an option

## Repo layout

```
app/        0BIDII desktop app
link/       0BIDII Link (phone)
server/     ZimaOS-hosted build + maintenance log
drivehud/   Second Life DriveHUD (LSL)
docs/       Notes, PID references, specs, decisions
```

## ⚠️ Safety

Writing to modules or resetting them can leave a car undrivable. Never run write or reset features while driving, and make sure the battery is healthy first. Clearing codes also clears readiness monitors, so the car can fail an inspection until they're relearned.

## Don't commit

- Your VIN, raw logs that include it, or receipts with personal info
- API keys and tokens (keep them in `.env`, which is git-ignored)
- Build output (`*.rpm`, `dist/`, `build/`)

## License

Not chosen yet. Until one is added, all rights are reserved.
