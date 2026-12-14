# How 0BIDII collects data

This covers the laptop app (`0bidii log`, the dash's Log button, Claude's `start_logging`) and the ZimaOS web dash. Everything here is **read-only**: Mode 01 live data, Mode 03/07/0A codes, Mode 06 monitor results and Mode 09 vehicle info. Nothing in the logger clears, resets or writes, and the default log sends no Mode 22 requests.

## Requests, not PIDs

One CAN request can carry up to 6 Mode 01 PIDs (`01 0C 0D 0B 0E 24 44`), and the adapter answers them all at once (multi-frame when the reply is longer than 7 bytes). The app groups readings into requests, and **readings that get compared with each other always share a request**:

| Tier | Every | Request(s) |
|---|---|---|
| fast | as often as the adapter answers | `rpm speed map timing lambda lambda_cmd` · `throttle pedal cmd_throttle load maf fuel_rate` |
| medium | 2 s | `stft ltft iat1/2/3 o2_s2 rail boost_cmd/act` |
| slow | 10 s | `ect coolant fuel_level module_v baro ambient` · `oil_temp cat_temp runtime` |
| misfire | 30 s | Mode 06 MIDs A2-A5 |
| pull | instead of everything else for 10 s once pedal ≥ 85 % | `rpm map timing lambda lambda_cmd iat2` |

At connect the app reads the supported-PID bitmasks (0100, 0120, 0140, …) and only polls what the car lists. The forum Honda PIDs 67/68 are the exception: they're tried anyway. A reading the car never answers is dropped after three misses. Where the car lacks one, an alternate steps in: `o2_lambda` (PID 24) → `o2_lambda_wb` (34), `ect_f` (67) → `coolant_f` (05).

If the car or adapter rejects a multi-PID request, the app falls back to one PID per request. It only gives up on batching when PIDs the car itself lists as supported fail together; a forum PID that doesn't answer doesn't switch batching off.

Adapter setup: `ATZ ATE0 ATL0 ATS0 ATH1 ATCAF1 ATAT2 ATSP0`. Headers stay **on** (ATH1, not ATH0) because the parser needs them to tell the engine computer from the transmission and to reassemble each module's multi-frame reply. With headers off, two modules' frames can't be told apart.

### Rates

Override them in `~/0BIDII/config.json`:

```json
{
  "polling": {"fast_s": 0, "medium_s": 2, "slow_s": 10, "misfire_s": 30, "pull_enter_pct": 85, "pull_hold_s": 10}
}
```

`fast_s` is the minimum gap between fast cycles (0 = flat out). `misfire_s: 0` turns the Mode 06 reads off.

## The drive log (CSV)

**One row per request.** Every row is a single request to the car. Only the values that request returned are filled in; the rest of the row is blank. Nothing is carried forward. That rules out the old failure where a forward-filled row paired a stale commanded lambda (2.0, from a fuel cut) with a fresh measured lambda (0.82, from a pull): those two now always come from the same request, so they're from the same moment. It also makes a per-value "age" column unnecessary, because the age of every value is zero.

```
timestamp, elapsed_s, tier, pull, <readings…>, boost_psi, total_trim_pct, lambda_err, gear, mpg, fuel_level_smooth_pct, events, misfire_cyl1-4, misfire_total, misfire_per_1k_revs, misfire_units
```

- `tier` is one of `startup`, `fast`, `medium`, `slow`, `pull`, `misfire` (`custom` when you picked keys by hand).
- `pull` is 1 on pull-mode rows.
- Derived values are filled only when all their inputs are in the same row, with two exceptions:
  - **boost** uses the latest barometer. The barometer is read once before the first row (the `startup` row), so boost is right from row one, and again every slow cycle.
  - **mpg** uses the speed from the same polling cycle, under a second old.
- `events` lists `fuel_cut`, `wot` and `cold_start`, separated by `;`.
- **Misfire rows** carry the per-cylinder counts from each Mode 06 read, so increments can be lined up with what the engine was doing in the rows around them (cold start, lugging, a pull).

To get a "wide" view in a spreadsheet, filter by `tier` or fill down per column yourself. The raw rows stay honest.

The web dash keeps its own sample format (one sample every 0.5 s, every loop during a pull, fresh-or-blank). Values compared with each other are in the same request there too. Misfire columns (`misfire_cyl1-4`, `misfire_total`, `misfire_per_1k_revs`, `misfire_units_ok`) appear only in the sample right after a Mode 06 read.

## Derived values

| Value | How |
|---|---|
| `total_trim_pct` | STFT + LTFT (same request) |
| `lambda_err` | measured − commanded lambda (same request) |
| `gear` | RPM ÷ speed matched to the gear ratios ± 12 %. Blank when stopped, below 900 rpm or clutch in |
| `mpg` | fuel-rate PID 5E if the car has it, else MAF ÷ (14.7 × λ) ÷ 0.745 kg/L |
| `fuel_level_smooth_pct` | rolling median of the last 15 fuel-level reads (sloshing swings it 86-93 %) |
| `fuel_cut` | rpm ≥ 1000 and commanded (or measured) lambda ≥ 1.9 |
| `wot` | pedal (or throttle when there's no pedal PID) ≥ 85 % |
| `cold_start` | the trip's first coolant reading was below 120 °F; flagged until it warms past that |

The gear ratios default to the 2022+ Civic Si 6-speed (3.643 / 2.080 / 1.361 / 1.024 / 0.830 / 0.686, final drive 4.105) on 235/40R18 tires (2.027 m around). They're worth checking against your car once. Override them under `"derived"`: `gear_ratios`, `final_drive`, `tire_circumference_m`, `gear_tolerance`, `cold_start_f`, `wot_pct`, `fuel_cut_lambda`, `fuel_median_window`.

## Diagnostics at trip start and end

Before the first row and after the last one, the logger reads:

- stored, **pending** (Mode 07) and permanent codes;
- readiness monitors: PID 01 (since codes were cleared) and PID 41 (this drive cycle);
- Mode 06 misfire counters;
- the ECU calibration ID (09 04) and CVN (09 06), as a record of the software version.

## Misfires

Mode 06 MIDs A2-A5 hold cylinders 1-4. TID 0C is this drive (or the last completed one), TID 0B is the ECU's 10-drive average. Each record has a unit/scaling ID. 0x24 means counts. Any other unit is shown as **units?** and logged as `UNEXPECTED_UASID` instead of being shown as counts.

A few misfires per drive are normal on a healthy engine, so the tile and the summary don't turn red on any count. They use a **rate**: misfires per 1,000 engine revolutions this drive, with the revolutions counted from the RPM samples.

| Level | When (defaults) |
|---|---|
| neutral | under 2,000 revs into the drive, or under 5 per 1,000 revs |
| amber | ≥ 5 per 1,000 revs, **or** one cylinder has ≥ 10 and ≥ 4× the others' average (points at a coil, plug or injector) |
| red | ≥ 20 per 1,000 revs |

Why those numbers: a 4-cylinder four-stroke fires 2,000 times per 1,000 revs. OBD rules have the ECU flag misfire that would raise emissions. Manufacturers typically calibrate that somewhere around 1-3 % of firings over a 1,000-rev window (catalyst-damage misfire is higher and load dependent). 1 % = 20 per 1,000 revs, so red starts there. Amber at 0.25 % is still well below anything the ECU acts on. **These are reasoned defaults, not Honda's thresholds**, which aren't published. Change them under `"misfire_thresholds"`: `min_revs`, `amber_per_1k`, `red_per_1k`, `outlier_min_count`, `outlier_factor`.

On a healthy engine expect neutral, a total in the low single digits after a normal drive, and a rate well under 1 per 1,000 revs.

## Trip summaries (what Claude reads)

When a log stops, `~/0BIDII/trips/<time>_<label>.json` is written. It holds:

- min/avg/max per value and the miles driven;
- event counts and seconds;
- each pull: peak MAP/boost, max rpm, lowest timing, richest lambda, hottest IAT2;
- the LTFT trend (first third vs last third of the drive);
- the misfire assessment;
- the diagnostics snapshots from the start and end of the trip;
- the calibration ID and plain-English flags.

The Claude connector reads these with `trip_summary` (one trip) and `trip_history` (one line per trip plus trim drift, misfire-rate change and whether the calibration changed). Raw CSVs stay in `~/0BIDII/logs` and `summarize_log` still reads them.
