<p align="center"><img src="packaging/icon/0bidii-wordmark.svg" width="220" alt="0BIDII logo: a flipped OBD-II plug frame filled with the word 0BIDII"></p>

# 0BIDII

OBD-II app for the 2023 Civic Si + Veepeak OBDCheck BLE. Read-only unless you ask for a service action. It runs on your laptop:

- **Its own app window** (click the icon, or just run `0bidii`): a separate Chrome/Chromium/Edge/Brave app-mode window when one of those is installed, otherwise a normal browser tab. Opens right away, no adapter needed. Prefer a tab anyway? `0bidii gauge` (or right-click the icon → Open in browser). Connect or pair from the window. Tach with the red 6.5k+ band, speedo, big digital mph, boost bar with peak, info panels in the dials, extra readings and a 60-second boost/rpm trace. Full screen shows just the cluster; one-click logging
- **Dark and light mode**: the footer button cycles Auto (follows your system), Dark and Light, and remembers your pick
- **Service**: clear trouble codes, reset modules and send expert requests, behind safety checks (see below)
- **Pairing mode** built in: on Linux it scans, pairs the Veepeak (sends the PIN for you) and connects straight over Bluetooth. On Mac/Windows it walks you through system pairing, then lets you pick the port. It remembers the adapter and reconnects next time
- **Terminal dash** with the same cluster layout (`0bidii dash`)
- **Drive logging** to CSV: tiered multi-PID polling (fast values several times a second), a dense record of every wide-open-throttle pull, misfire counters, readiness and the ECU calibration at trip start and end, plus a compact trip summary that flags anything off. How it works: [docs/data-collection.md](docs/data-collection.md)
- **0BIDII Link**: fuel, range, mileage, oil life, warning lights and battery on your iPhone, HondaLink style (see below)
- **Claude Desktop connector**, so you can ask Claude *"how are my fuel trims?"* or *"log this drive"* and it reads the car directly

The logo is the outer frame of an OBD-II plug, flipped upside down, filled with **0BIDII**, all flat white vector shapes. Regenerate it with `cargo run -p xtask -- desktop-icon`.

## 🔒 Safety: reads by default, writes only behind checks

Everything 0BIDII does on its own is a read. Changing anything in the car goes through a separate, gated path:

| Rule | What it means |
|---|---|
| **Car stopped, engine off, ignition on** | Read from the car right before sending. Turn the engine off and the key/button to ON |
| **Battery 12.0 V or more** | A sagging battery mid-write can corrupt a module. Can't read it = no go |
| **Typed confirmation** | `CLEAR`, `RESET` or `WRITE`, every time |
| **One approval, one request** | Each confirmed action gets a single-use approval for exactly one request, valid 30 seconds. Writes are sent once and never retried |
| **Backup before clearing** | Stored, pending and permanent codes, freeze frame and readiness are saved to `~/0BIDII/service/` first |
| **Audit log** | Every clear, reset and write, refused ones included: `0bidii service-log` or `~/0BIDII/service/log.jsonl` |
| **Never sent, ever** | ECU flashing (0x34-0x38), raw memory writes (0x3D), communication control (0x28), DTC-setting control (0x85) and link control (0x87). Flashing over a Bluetooth ELM327 can brick a module if the link blips; the others can silence modules or hide faults |
| **Claude stays read-only** | The connector has no write tools. Claude can tell you a clear makes sense; you do it |

**Before you clear codes:** it turns off the check-engine light and erases the codes and freeze frame, and it **resets the readiness monitors**. The car fails an emissions inspection until they finish (often 50-100 miles of mixed driving). If the fault is still there, the code comes back. Permanent codes can't be cleared by any tool; the car drops them after it confirms the repair.

### Using Service

In the window: connect, click **Service**. It shows the safety checks live, your current codes, and three tools:

- **Clear trouble codes**: OBD mode 04 to every module that answers
- **Reset a module**: soft, key off/on, or hard reset (UDS 0x11) of the engine computer, every module, or a module header you type
- **Expert: send a request**: one raw request (hex, service first) to `ecm`, `functional` or a header like `18DA10F1`. It tells you what the service is before sending. Reads go straight through; writes (0x10, 0x14, 0x27, 0x2E, 0x2F, 0x31, 0x3E, 0x08) need the checks and `WRITE`. Most real writes need the module unlocked first (security access), and the module will answer "security access denied" until then

The demo car has a **Switch demo engine off** button, so you can try all of it safely.

In a terminal:

```bash
0bidii clear-codes                       # shows the checks and the warning, asks you to type CLEAR
0bidii reset-module --module ecm --kind soft
0bidii send 18DA10F1 "22 F1 90"          # reads need no confirmation
0bidii send ecm "2E F1 90 01"            # a write: checks + type WRITE
0bidii service-log
0bidii clear-codes --mock --demo-engine-off --confirm CLEAR   # try it on the demo car
```

> Don't look at the laptop while driving. Start a log, put the laptop down, drive, review it parked.

---

## 1. Install (one time)

0BIDII is one program written in Rust, with the dashboard built in. No Python, no runtime to install.

**Fedora:** use the RPM (see [Fedora: RPM package](#fedora-rpm-package)): `./packaging/fedora/build-rpm.sh --install`.

**Anywhere else (Mac, Windows, other Linux):** install Rust from [rustup.rs](https://rustup.rs), then in this folder:

```bash
cargo install --locked --path crates/zerobidii      # puts 0bidii in ~/.cargo/bin
```

For the separate app window you want Chrome, Chromium, Edge or Brave installed (Firefox has no app mode, so with only Firefox it opens as a tab).

**Try it right now, no car needed** (simulated Civic: idle → cruise → boost pull):

```bash
0bidii                      # the app window; pick "Try the demo car"
0bidii gauge                # same thing in a browser tab
0bidii dash --mock          # terminal version
```

## 2. Pair and connect the Veepeak

Plug the Veepeak into the OBD port (under the dash, driver's side), ignition ON, then open **0BIDII**. The Connect window pops up by itself whenever you're not connected.

**Linux (Fedora etc.): pairing mode does it all.** Press **Start scan**, pick **VEEPEAK** (it's flagged *Looks like an OBD adapter*), press **Pair**, then **Connect**. 0BIDII sends the PIN (1234 by default; change it in the box if yours differs) and talks to the adapter straight over Bluetooth, with no `rfcomm bind`, no sudo, and nothing to redo after a reboot. This needs `bluetoothctl` (Fedora: `sudo dnf install bluez`, already there on most desktops).

**Windows**
1. Settings → Bluetooth & devices → Add device → Bluetooth → **VEEPEAK**. PIN `1234` (or `0000`) if asked.
2. Back in 0BIDII press **Refresh** and connect to the COM port (Bluetooth & devices → More Bluetooth settings → **COM Ports** → the **Outgoing** one, e.g. `COM5`).

**Mac**
1. System Settings → Bluetooth → connect **VEEPEAK** (PIN `1234` if asked).
2. Back in 0BIDII press **Refresh** and connect to the port named like `/dev/cu.VEEPEAK-…`. If none shows up, macOS isn't exposing it as a serial port; Windows or Linux is more dependable.

Leave **Reconnect to this adapter automatically next time** ticked and 0BIDII connects on its own whenever you open it. **Disconnect** in the bottom bar turns that off for the session.

From a terminal instead:

```bash
0bidii ports                         # flags the likely adapter
0bidii info --port COM5              # or /dev/rfcomm0, or bt:00:1D:A5:68:98:8B on Linux
```

(`--port` is optional when auto-detect finds it. You can also set `OBIDI_PORT`.)

### Your own car picture

The dash shows a simple generic car in the middle. To put your own car there, save a photo or drawing of it (rear view looks best) as **`car.png`** (or `car.jpg`, `car.webp`, `car.svg`) in your **`~/0BIDII`** folder, up to 5 MB, and reopen the app. A transparent PNG blends in best with the dark background. Delete the file to go back to the generic car.

### Car make detection and logos

When the app connects, it reads the car's VIN and works out the make, model year and country from a built-in table of about 150 manufacturer codes (34 makes). The make shows up under the car, for example **2023 Honda**. To check a VIN yourself: `0bidii vin 2HGFE1E54PH000001`.

The app doesn't come with any brand logos (they're trademarks), but it has a slot for them. Put a logo file named after the make in **`~/0BIDII/logos/`**, for example `honda.svg`, `toyota.png` or `ford.webp`. When that make is detected, the logo replaces the car icon, recolored to the dash theme. Transparent SVG or PNG files work best. `0bidii logos --create` makes the folder and lists the exact file names it looks for.

The middle of the dash shows, in this order: your `car.png`, then the detected make's logo, then the generic car.

## 3. Hook it into Claude Desktop

This uses the **Claude Desktop app** on the laptop (connectors run locally, not in the browser).

```bash
0bidii claude-setup --write --port COM5      # makes a backup of your config first
```

Fully quit and reopen Claude Desktop. Want to test with the fake car first? Use `0bidii claude-setup --write --mock`, then rerun with `--port` when the car's ready.

Things to ask Claude:
- "Connect to the car and give me a snapshot."
- "Any trouble codes?"
- "Start logging, label it commute." … "Stop logging and tell me how it looked."
- "Run a discovery on 2600–26FF and tell me which Honda readings are real."

## 4. Commands

| Command | What it does |
|---|---|
| `0bidii` | The 0BIDII app window (same as clicking the icon). Opens without the adapter; connect, pair or try the demo car from there. `--port`/`--mock` connect right away |
| `0bidii gauge` | The same dashboard in a browser tab instead of its own window. `--no-browser` if you'll open it yourself |
| `0bidii clear-codes` | Clear trouble codes (engine off, ignition on; type CLEAR) |
| `0bidii reset-module` | Restart a module: `--module ecm|all|<header> --kind soft|key|hard` |
| `0bidii send <header> <hex>` | Expert: one raw request; writes need the checks and WRITE |
| `0bidii service-log` | Every clear, reset and write, refused ones included |
| `0bidii doctor` | Checks whether the app window can open here and says what to install if not |
| `0bidii vin <VIN>` | Decodes a VIN: make, model year, country, check digit |
| `0bidii logos --create` | Makes `~/0BIDII/logos` and lists the file names it looks for |
| `0bidii dash` | Civic-style cluster + readings. `--log` records at the same time, `--classic` gives the plain table. Needs a terminal 86+ columns wide (falls back to the table otherwise) |
| `0bidii log` | Hands-free recording until Ctrl+C (or `--seconds 900`), then a summary; the trip summary lands in `~/0BIDII/trips` |
| `0bidii summary [file]` | Re-summarize a log (latest by default) |
| `0bidii codes` | Stored / pending / permanent codes. **Never clears** |
| `0bidii discover` | Tests the forum Honda PIDs and scans mode 22 IDs (`--start 2600 --end 26FF`) |
| `0bidii info` / `ports` | Connection details / find the adapter |
| `0bidii claude-setup` | Add the connector to Claude Desktop |
| `0bidii link ...` | 0BIDII Link, the phone side (see the Link section) |

Add `--mock` to any car command to use the simulator.

Files land in your home folder under **`0BIDII/logs`** (CSV) and **`0BIDII/discovery`** (JSON). Drop a CSV into a Claude chat any time for a deeper look.

## 5. What it reads

Standard: rpm, speed, load, throttle/pedal, timing, MAP + baro → **boost**, short/long fuel trims, commanded + wideband lambda, DI rail pressure, catalyst temp, module voltage.

From the forums (10th-gen Civic, verify on yours):

| Key | Request | Status |
|---|---|---|
| `ect_f` coolant | `0167` byte B | Confirmed on 10th gen |
| `iat1_f` intake air | `0168` byte B | Confirmed on 10th gen |
| `iat2_f` / `iat3_f` | `0168` bytes C / D | One of these is probably post-intercooler. Whichever climbs under boost wins |
| `knock_control` | `22 2662` | From a 2020 Accord. Read pinned at ~2.99 on a Civic, likely wrong |

There's **no oil temp**. The 1.5T doesn't have the sensor.

### First week plan
1. **Baseline:** `0bidii log --label stock-baseline` on a normal commute (before springs/wheels).
2. **Discovery:** engine warm, parked, idling: `0bidii discover`. Then send the JSON to Claude.
3. Promote whatever checks out in `crates/zerobidii/src/pids.rs` (`confirmed: true`).

## 0BIDII Link: HondaLink, but yours

Honda pulled fuel level, mileage, oil life and warning-lamp alerts from the HondaLink app, and the 2023 Si doesn't have the cell modem that HondaLink's remote features ran on anyway. **Link** brings those back as its own phone app. It's part of 0BIDII (one install, one adapter connection), but on purpose it only does the everyday-driver stuff:

| On your phone | Where it comes from |
|---|---|
| **Fuel** %, gallons left, **range** | Standard fuel-level PID. Range starts at 31 mpg (EPA) and learns your real mpg, skipping fill-ups |
| **Mileage** | The car's odometer PID if it answers. If not, set it once from the dash and Link keeps counting (it survives clearing codes) |
| **Oil life** | An estimate that learns from your dash (below) until the hunter finds Honda's own number, then Honda's number |
| **Warning lights** | Check-engine light and how many codes are stored. To read or clear them, use the laptop |
| **12 V battery** | Voltage plus a plain-English verdict |

**Link is read-only, always.** The phone server has no route into Service, and every API call needs your Link key (`0bidii link key`; `--new` makes a fresh one and logs out every phone). Settings you change on the phone (oil change, dash %, odometer) only change Link's own notes in `~/0BIDII/link/`.

### Three ways to get it on your iPhone

**1. Laptop in the car (works today).** In the 0BIDII window click **Phone**, tick **Share Link on this Wi-Fi or hotspot**, and scan the QR code with the iPhone camera. Then in Safari: **Share → Add to Home Screen**. The phone and laptop must be on the same network; easiest is the laptop joining your phone's hotspot. Sharing stays on next time you open 0BIDII. (Fedora Workstation's firewall already allows it. If yours doesn't: `sudo firewall-cmd --add-port=8099/tcp`.) No window? `0bidii link serve` does the same from a terminal and prints the QR code.

**2. From anywhere, the HondaLink way: car box + relay.** HondaLink's modem sent your car's status to Honda's servers, and your phone read it from there. Same idea, with your own hardware:

```
 USB OBD cable ── Pi Zero 2 W (car box) ──phone hotspot──> XNAS2 relay <──Tailscale── iPhone, anywhere
```

- The **car box** reads the car while you drive and sends its status every minute over your phone's hotspot. Run it from switched (accessory) USB power so it never drains the battery while parked. That matches HondaLink anyway: a parked car's computers are asleep, so what you see later is the last reading from your drive.
- The **relay** on XNAS2 remembers it. Check fuel from the break room at 3am and you get what the car said when you parked.
- Settings you change on the phone wait on the relay and reach the car box next time it checks in.

Relay on XNAS2 (Docker; ZimaOS runs it fine):

```bash
docker build -f packaging/link/Dockerfile.relay -t 0bidii-link-relay .
docker run -d --name 0bidii-link-relay --restart unless-stopped -p 8099:8099 -v /DATA/AppData/0bidii-link:/data 0bidii-link-relay
docker logs 0bidii-link-relay       # the phone link and the relay key
```

Put XNAS2 and your iPhone on Tailscale and open `http://xnas2:8099/?k=<key>` (or the HTTPS address `tailscale serve --bg 8099` gives you, which direct mode below needs). On a plain Linux box: `0bidii link relay`, or the systemd unit in `packaging/link/`.

Car box (Raspberry Pi OS). The Veepeak only talks to one device at a time, so give the box **its own cheap USB ELM327 cable** on a hidden OBD splitter. That keeps the Veepeak free for the laptop and phone, and USB is steadier than Bluetooth anyway:

```bash
curl https://sh.rustup.rs -sSf | sh            # once: Rust for the Pi
cargo install --locked --path 0bidii/crates/zerobidii
0bidii link serve --port /dev/ttyUSB0 --push https://xnas2.<tailnet>.ts.net --push-key <relay key>
```

(Borrowing the Veepeak over Bluetooth works too, `--port bt:<MAC>`, but then the laptop can't connect while the box holds it.) To start it at boot, use `packaging/link/0bidii-link-carbox.service`, and have the Pi auto-join your phone's hotspot.

**3. Phone straight to the Veepeak (no laptop, no box).** Tap **Read the car directly** in Link. Safari can't use Bluetooth, so on iPhone open your HTTPS relay address in the free **Bluefy** browser instead. It reads fuel, lights, mileage and battery live; oil life comes from the last sync. Close other OBD apps first, since the Veepeak only talks to one device at a time. This one is untested on the real car, so treat it as a bonus.

### First-time setup (2 minutes)

1. **Log your last oil change**: Update → Oil change, with the odometer from the sticker. Or: `0bidii link oil-change --odometer 16100`
2. **Set the odometer** if Link shows "—" for mileage: Update → Odometer. Or: `0bidii link set-odometer 18432`
3. **Every few weeks, type in the dash oil life %**: Update → Oil life on the dash. Or: `0bidii link dash-oil 70`. Each reading teaches the estimator how fast *your* driving uses up oil life, and that carries over to the next oil change.

### How the oil-life estimate works

Honda's Maintenance Minder works it out in the engine computer from how you drive. Link estimates it as 100 % minus whichever is bigger: effective miles × the wear rate it has learned from your dash readings, or the share of Honda's one-year limit that's gone by. Miles count extra when they're hard on oil (cold engine and short trips, very hot, high load), and idling counts too. It shows "due soon" at 15 %, "due now" at 5 % and "past due" at 0 %, Honda's thresholds.

### Hunting Honda's real number (optional, read-only)

The real % lives in the gauge cluster or engine computer as a manufacturer data ID that nobody has published for the 11th gen. The hunter only ever sends reads (`22 xx xx`), and stops if the battery drops below 12.2 V.

```bash
0bidii link hunt sweep --module meter            # ignition ON, engine off. ~1 hour; Ctrl+C pauses, rerun resumes
0bidii link hunt snapshot --module meter --dash 70   # note the dash % right now
# ...a week or two later, once the dash % has dropped...
0bidii link hunt snapshot --module meter --dash 52
0bidii link hunt rank --module meter             # a byte that matched every time = Honda's number
0bidii link hunt use 1 --module meter            # Link now shows Honda's number
```

Nothing on the meter? Try `--module engine`.

### Link commands

| Command | What it does |
|---|---|
| `0bidii link status` | Read fuel, mileage, oil life, lights and battery once |
| `0bidii link serve` | No window: read the car and serve Link to phones. Add `--push <relay>` on the car box |
| `0bidii link relay` | The always-on relay (XNAS2) |
| `0bidii link oil-change` / `dash-oil` / `set-odometer` | The same updates as the phone's Update sheet |
| `0bidii link key` | Show the Link key (`--new` to change it) |
| `0bidii link hunt sweep / snapshot / rank / use` | Find Honda's own oil-life value |

Add `--mock` to try any of it on the demo car (fuel, mileage counter, a check-engine light with `OBIDI_MOCK_DTC=1`, and an oil-life value hidden in the cluster for the hunter to find).

## Linux: Flatpak version

If you'd rather have a sandboxed app with a menu icon on a non-Fedora distro, use the Flatpak.

### Build and install (one time, a few minutes)

```bash
sudo apt install flatpak flatpak-builder     # Fedora: dnf · Arch: pacman
./packaging/flatpak/build.sh
```

This vendors the Rust dependencies (so the sandboxed build runs offline), pulls the freedesktop runtime and the Rust SDK extension from Flathub, builds the app, installs it for your user, and writes a shareable `0bidii.flatpak` bundle. To put it on another Linux machine: `flatpak install --user 0bidii.flatpak`.

Open **0BIDII** from your app menu: the dash opens in your browser (a sandboxed app can't start the host's Chrome in app mode, so it's a tab; the RPM or `cargo install` gets you the separate window). Right-click for **Open in browser**, **Demo car** or **Terminal dash**.

### Hook up the Veepeak

The sandbox can't pair devices (there's no `bluetoothctl` inside it), so pair once in your desktop's Bluetooth settings (VEEPEAK, PIN 1234). Then on the Connect screen, type the adapter's address as `bt:00:1D:A5:68:98:8B` (shown in your Bluetooth settings) and press **Connect**; 0BIDII remembers it.

If the direct connection is refused, fall back to a serial port on the host:

```bash
sudo rfcomm bind 0 <MAC> 1       # creates /dev/rfcomm0 (redo after each reboot)
sudo usermod -aG dialout $USER   # Arch: uucp. Log out and back in once.
```

and connect to `/dev/rfcomm0` instead. The **RPM version below has full in-app pairing**, so on Fedora it's the smoother choice.

### Claude on Linux

The official Claude Desktop Linux beta reads `~/.config/Claude/claude_desktop_config.json`, and the Flatpak is allowed to edit just that folder:

```bash
flatpak run io.github.zerobidii.ZeroBIDII claude-setup --write --port /dev/rfcomm0
```

It registers the connector as `flatpak run --command=0bidii io.github.zerobidii.ZeroBIDII mcp ...`, so Claude launches the sandboxed app. Using Claude Code in a terminal? Drop `--write` and it prints the `claude mcp add ...` line to paste.

### What the sandbox is allowed to do

| Permission | Why |
|---|---|
| `--device=all` | Open `/dev/rfcomm0` / USB serial. Flatpak has no serial-only permission |
| `~/0BIDII` | Save logs and discovery reports |
| `~/.config/Claude` | Only so `claude-setup --write` can add the connector |
| `--share=network` | So your browser can reach the dash on `127.0.0.1`, and for Link's phone sharing. The dash answers local requests only and the app never contacts the internet on its own |
| `--allow=bluetooth` | Connect to the paired adapter directly over Bluetooth |

Logs still land in `~/0BIDII/logs`, same as any other install.

## Fedora: RPM package

Fedora 43–45, x86_64 or aarch64. One native binary, no Python, nothing pulled from PyPI.

```bash
./packaging/fedora/build-rpm.sh --install
```

It installs the build tools it needs (`rust`, `cargo`, `rpm-build`), vendors the Rust crates so `rpmbuild` itself runs offline, runs the test suite, and installs the package with dnf. Without `--install` it leaves the RPM in `dist-rpm/`; install that file later with `sudo dnf install ./dist-rpm/0bidii-*.rpm` (use `dnf`, not `rpm -i`: Fedora 45's rpm refuses unsigned packages on its own, while dnf allows a local file you chose to install).

Then open **0BIDII** from your app grid, straight into the dashboard. For its own window it uses Chromium, Chrome, Edge or Brave in app mode (`sudo dnf install chromium` if you have none of them); with only Firefox it opens as a tab. Close the window and it shuts down. Right-click the icon for **Open in browser**, **Demo car** or **Terminal dash**.

To remove it: `sudo dnf remove 0bidii`.

### Hook up the Veepeak on Fedora

Use **pairing mode** in the 0BIDII window (section 2): Start scan → Pair → Connect. It connects straight over Bluetooth, so there's no `rfcomm bind`, no sudo, and nothing to redo after a reboot.

Only if the direct connection is refused (0BIDII tells you if so), use the old serial-port route:

```bash
sudo dnf install bluez-deprecated      # provides the rfcomm tool
sudo rfcomm bind 0 <MAC> 1             # creates /dev/rfcomm0 (redo after each reboot)
sudo usermod -aG dialout $USER         # log out and back in once
```

### Claude on Fedora

```bash
0bidii claude-setup --write --port bt:00:1D:A5:68:98:8B      # your adapter's address
```

This registers the connector with the Claude Desktop Linux beta. Using Claude Code instead? Drop `--write` to get the `claude mcp add ...` line.

No firewall or SELinux changes are needed: the browser dash only listens on `127.0.0.1`.

## Troubleshooting

- **"didn't answer within…"**: ignition off, wrong port, or the adapter's paired to your phone. Disconnect the phone (Car Scanner) first; it only talks to one device at a time.
- **"port busy / access denied"**: only one program can hold the adapter. Close `0bidii dash` before asking Claude, or tell Claude to `disconnect` before using the terminal.
- **"car isn't answering"**: ignition must be ON. Engine running is best.
- **It opens in a browser tab instead of its own window**: run `0bidii doctor`. It checks the display and looks for Chrome, Chromium, Edge or Brave (the window is one of those in app mode). On Fedora the fix is `sudo dnf install chromium`. When this happens, the dash also shows a note at the bottom explaining why, and the reason is saved in `~/0BIDII/window.log`. (Stock Fedora only has Firefox, which has no app mode, so a tab is the fallback.)
- **Values show `—`**: the car didn't answer that request. Normal for unconfirmed forum PIDs.
- **Slow updates**: classic Bluetooth gets roughly 5–15 readings/s total. Use `--keys rpm,boost_psi,stft_pct` to log fewer things faster.
- **Battery**: pull the adapter if the car will sit 4+ days.

### Upgrading from the Python version (0.10 and older)

0.11 is a rewrite in Rust with the same features, commands, dashboard and phone app. Your `~/0BIDII` folder (settings, Link key and state, logs, service history, car picture, logos) carries over as is. Remove the old install first (`sudo dnf remove 0bidii`, or `pip uninstall 0bidii`), install the new one, then run `0bidii claude-setup --write` once so Claude Desktop starts the new binary. The window no longer uses GTK/WebKit: it's Chrome/Chromium/Edge/Brave app mode, or a browser tab.

### Upgrading from 0.8.0 or older

0.8.1 uses the 0BIDII name everywhere. The old `0bidi` and `civic-obd` commands are gone (use `0bidii`), settings now only come from `OBIDI_*` environment variables, and the app ID is now `io.github.zerobidii.ZeroBIDII`. App IDs can't start with a digit, so the 0 is spelled out. After upgrading, re-pin the app to your dock if it was pinned, and run `0bidii claude-setup --write` once so Claude Desktop points at the new name. Flatpak users: `flatpak uninstall io.github.zerobidi.ZeroBiDi` removes the old copy. Your `~/0BIDII` folder (logs, settings, car picture, logos) carries over as is.

## Dev

```bash
cargo test                          # 80+ tests: the simulator, both web servers, the MCP connector
cargo run -- --mock                 # run from source with the demo car
cargo run -p xtask -- desktop-icon  # redraw the logo (packaging/icon)
```

Layout: [`crates/zerobidii`](crates/zerobidii) is the laptop app (`0bidii`), [`zimaos/server`](zimaos/server) the ZimaOS server (`0bidii-zima`), [`crates/httpd`](crates/httpd) the small HTTP server both use, and [`xtask`](xtask) the icon tools.

## ZimaOS version (XNAS2)

[`zimaos/`](zimaos/) is the self-hosted web version: Dash, Link, Log, Trips and Setup in one page, served from XNAS2 and opened from the phone (live Bluetooth dash in **Bluefy** on iPhone). Setup, HTTPS via Tailscale, and updating are in [`zimaos/README.md`](zimaos/README.md).

## Side project: DriveHUD (Second Life)

[`drivehud/`](drivehud/) is a separate project: a driver's HUD for SL roleplay sims, with diagnostics for roleplay mechanics. It has nothing to do with the car app's code.
