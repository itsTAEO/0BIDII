# 0BIDII on ZimaOS

Your whole 0BIDII setup, hosted on XNAS2. Nothing to install on the laptop or the iPhone: open a web address and you get:

| Tab | What it does | Works in |
|---|---|---|
| **Dash** | Live cluster: speed, tach, boost, coolant, IAT, trims, voltage… Records every drive as a trip. | Chrome/Edge (laptop, Android), **Bluefy** (iPhone). Needs HTTPS. |
| **Link** | The HondaLink stuff: fuel, odometer, oil-life estimate, check-engine light, codes, service due. Read and clear codes when connected. | Any browser |
| **Log** | Maintenance log: add services, snap or upload receipts, search, download the full log as **.md** (or .zip with receipts). | Any browser |
| **Trips** | Every drive: distance, top speed, max boost, a chart, CSV download. | Any browser |
| **Setup** | Car info, odometer, oil interval, service reminders, dark/light. | Any browser |

The server is one small Rust program with the web app built in (`0bidii-zima`, about 6 MB). It runs on the stock `alpine` image, so there's nothing custom to pull and no build step on the NAS.

---

## 0. Get the bundle

Build `0bidii-zima.zip` on the laptop (Fedora, from the repo folder):

```bash
./zimaos/package.sh          # → dist/0bidii-zima.zip
```

It builds a static Linux binary inside the `rust:alpine` container (Docker or Podman), so you don't need a Rust toolchain set up for it. Every push to GitHub also builds it: Actions → the latest run → **0bidii-zima** artifact.

## 1. Put the files on XNAS2

You need this file on the server: `/DATA/AppData/0bidii/app/0bidii-zima`.

**Option A: ZimaOS Files (no terminal).**
1. Open **Files** and go to `AppData`.
2. Upload `0bidii-zima.zip` there and **Extract**. The zip already contains a `0bidii` folder, so you end up with `AppData/0bidii/app/0bidii-zima`. If Files nests it as `0bidii-zima/0bidii/…`, move the inner `0bidii` up into `AppData`.

**Option B: SSH from your laptop.**
```bash
scp 0bidii-zima.zip root@xnas2.local:/DATA/AppData/
ssh root@xnas2.local
cd /DATA/AppData
docker run --rm -v "$PWD":/w -w /w alpine:3.22 unzip -o 0bidii-zima.zip
ls -l 0bidii/app/0bidii-zima     # should exist and be executable
```
(That uses busybox's `unzip` inside a throwaway container, because ZimaOS may not ship `unzip`.)

### Coming from the Python version?

Your data folder (`/DATA/AppData/0bidii/data`: database, receipts, login secret) works as is: same database, same files, and you stay logged in. Two things change:

1. In `AppData/0bidii/app`, delete `server.py` and the `web` folder, and put `0bidii-zima` there instead (step 1).
2. In ZimaOS, edit the app (or re-import `docker-compose.yml`): image `alpine:3.22`, command `/app/0bidii-zima`, healthcheck `/app/0bidii-zima healthcheck`.

## 2. Install the app

1. ZimaOS dashboard → **App Store** → **+** (top right) → **Install a customized app**.
2. Click **Import** → **Docker Compose** tab, then paste the contents of `docker-compose.yml`. Or upload the file.
3. Optional: set `OBIDII_PASSWORD` if you want a login. On your home network with Tailscale it's fine blank.
4. **Install**. Open it from the dashboard tile, or go to `http://xnas2.local:8780` (use the server's IP if `.local` doesn't resolve).

The tile icon points at `http://xnas2.local:8780/icons/icon-512.png`. If it shows blank, edit the app in ZimaOS and swap in the server's IP.

## 3. iPhone

**Log, Link, Trips (Safari, nothing to install):**
Open `http://xnas2.local:8780` in Safari → Share → **Add to Home Screen**. You get the 0BIDII icon, and it opens full screen like an app.

**Live dash on iPhone needs two things. That's an Apple limitation, not a choice:**
1. **Bluefy** (free in the App Store). Safari on iPhone doesn't support Web Bluetooth at all, and Bluefy is the browser that adds it.
2. **HTTPS.** Web Bluetooth only runs on secure pages. Do it once with Tailscale (next section).

So "zero installs" is true for everything except the live Bluetooth dash on the phone. On the laptop, Chrome/Edge does it all, but it needs the HTTPS address too.

## 4. HTTPS with Tailscale (recommended)

This also gets you to XNAS2 from the car on cellular.

1. Install **Tailscale** on XNAS2 (ZimaOS App Store) and on the iPhone. Log both into the same account.
2. In the Tailscale admin console → **DNS**, turn on **MagicDNS** and **HTTPS Certificates**.
3. On XNAS2, open a terminal in the Tailscale container (or SSH) and run:
   ```bash
   tailscale serve --bg --https=443 http://localhost:8780
   ```
   If `localhost` doesn't reach it from inside the container, use the server's LAN IP: `http://192.168.x.x:8780`.
4. Your app is now at `https://xnas2.<your-tailnet>.ts.net` (Tailscale prints the exact address). That's a real certificate, so iPhone and Bluefy trust it.
5. In **Bluefy**, open that HTTPS address. Bookmark it, or use Bluefy's add-to-home-screen.

**No Tailscale?** Put `cert.pem` and `key.pem` in `/DATA/AppData/0bidii/data/tls/` and restart the app. It then also serves HTTPS on port **8781**. A self-signed cert has to be installed and trusted on the iPhone (Settings → General → About → Certificate Trust Settings), which is a pain. Tailscale is easier.

## 5. Driving with it

1. Veepeak in the OBD port, ignition on.
2. Open the HTTPS address in Bluefy → **Dash** → **Connect adapter** → pick **VEEPEAK**. If it's not listed, tap "Show all Bluetooth devices".
3. It records the trip automatically. Samples go to XNAS2 every ~15 seconds. With no signal they queue on the phone (up to ~11 hours of driving) and sync later.
4. Fuel, voltage, coolant and the check-engine status update the **Link** tab, so you can see them later from the couch on any device.

**Read / clear codes:** Link tab while connected. Clearing asks for confirmation and saves the codes to your history first. Heads up: clearing resets the readiness monitors, and NJ inspection checks those.

**Odometer:** most Hondas don't report the odometer over standard OBD. If yours doesn't, the app uses the highest of: mileage from your log entries, or the number you set in Setup. Log mileage when you log service and the oil-life estimate stays honest.

## 6. Maintenance log

- **+** to add: date, mileage (pre-filled), category, what was done, parts, DIY or shop, costs (total adds itself), notes, receipts.
- **Receipts:** photos or PDFs. On iPhone you can take the photo right there. Big photos and HEIC get converted to a ~2400px JPEG so they open on the laptop too.
- Tap a record to view, add or remove receipts, edit or delete.
- **Full log (.md)** downloads everything as one Markdown file: summary, spend by category, service reminders, every record, trouble-code history. Receipt links point back at XNAS2.
- **.md + receipts (.zip)** is the same file with the receipt files bundled and linked relatively, so it works offline and is good for selling the car or for warranty claims. Also includes `records.json`.

## Updating

Replace `/DATA/AppData/0bidii/app/0bidii-zima` with the new one and restart the app in ZimaOS. Your data is in `/DATA/AppData/0bidii/data` and isn't touched.

Rather build an image? `docker build -f zimaos/Dockerfile -t 0bidii-zima .` from the repo root makes a self-contained one (binary inside, same env variables).

## Backups

Everything lives in `/DATA/AppData/0bidii/data`:
- `0bidii.db`: records, trips, settings, code history (SQLite)
- `receipts/`: the files
- `secret`: login signing key

That folder is the one to back up. The .zip export is also a full human-readable backup of the log.

## Honest limits

- **Bluefy offline:** if the phone has no signal *and* Bluefy can't load the page from cache, the dash won't open. Tailscale on cellular avoids this. Mid-drive dropouts are fine because samples queue.
- **Live dash on iPhone ≠ Safari.** That's Apple's decision, and nothing on the server side changes it.
- **No module writes/resets here.** The web version reads and clears standard codes only. The heavier tools stay in the laptop app.
- **Oil life is an estimate** from your log and intervals. The Maintenance Minder in the cluster is the authority.

## Dev

```bash
OBIDII_DATA=/tmp/obd OBIDII_WEB=zimaos/web cargo run -p obidii-zima   # run locally; OBIDII_WEB serves web/ live from disk
cargo test -p obidii-zima                                              # server tests
node --test zimaos/tests/test_obd.js                                   # OBD parser tests
cargo run -p xtask -- zima-icons zimaos/web/icons                      # rebuild icons from logo-mark.svg
```
