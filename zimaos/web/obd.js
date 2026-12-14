/* 0BIDII OBD layer: ELM327 over Web Bluetooth + pure response parsers.
 * Works in the browser (window.OBD) and in Node (module.exports) for tests. */
(function (root, factory) {
  const api = factory();
  if (typeof module === "object" && module.exports) module.exports = api;
  else root.OBD = api;
})(typeof self !== "undefined" ? self : this, function () {
  "use strict";

  // GATT services used by ELM327 BLE adapters (Veepeak OBDCheck BLE/BLE+, vLinker, OBDLink CX, clones)
  // Full 128-bit strings only: Bluefy (iPhone) is pickier than Chrome about short numeric UUIDs.
  const uuid16 = (n) => "0000" + n.toString(16).padStart(4, "0") + "-0000-1000-8000-00805f9b34fb";
  const SERVICES = [
    uuid16(0xfff0), uuid16(0xffe0), uuid16(0x18f0),
    "e7810a71-73ae-499d-8c15-faa9aef0c3f2",
  ];
  const NAME_PREFIXES = ["VEEPEAK", "Veepeak", "OBD", "OBDII", "OBDBLE", "vLink", "IOS-Vlink", "Android-Vlink", "OBDLink", "V-LINK"];

  const KMH_TO_MPH = 0.621371;
  const KPA_TO_PSI = 0.145038;
  const cToF = (c) => c * 9 / 5 + 32;

  // pid -> [key, bytes, decode(bytes) in imperial units, label]
  const PIDS = {
    "01": ["status", 4, (b) => ({ mil: !!(b[0] & 0x80), dtc_count: b[0] & 0x7f }), "Monitor status"],
    "04": ["load", 1, (b) => (b[0] * 100) / 255, "Engine load"],
    "05": ["coolant", 1, (b) => cToF(b[0] - 40), "Coolant"],
    "06": ["stft", 1, (b) => ((b[0] - 128) * 100) / 128, "Short fuel trim"],
    "07": ["ltft", 1, (b) => ((b[0] - 128) * 100) / 128, "Long fuel trim"],
    "0B": ["map", 1, (b) => b[0], "Manifold pressure (kPa)"],
    "0C": ["rpm", 2, (b) => (b[0] * 256 + b[1]) / 4, "RPM"],
    "0D": ["speed", 1, (b) => b[0] * KMH_TO_MPH, "Speed"],
    "0E": ["timing", 1, (b) => b[0] / 2 - 64, "Timing advance"],
    "0F": ["iat", 1, (b) => cToF(b[0] - 40), "Intake air"],
    "10": ["maf", 2, (b) => (b[0] * 256 + b[1]) / 100, "MAF"],
    "11": ["throttle", 1, (b) => (b[0] * 100) / 255, "Throttle"],
    // Downstream O2 (bank 1 sensor 2) voltage: a healthy catalyst keeps it steady
    "15": ["o2s2", 2, (b) => b[0] / 200, "O2 after the catalyst (V)"],
    // Upstream O2 (bank 1 sensor 1) as lambda. Wideband cars answer 34 (current type), others 24.
    "24": ["lambda", 4, (b) => ((b[0] * 256 + b[1]) * 2) / 65536, "Lambda (O2 S1)"],
    "2F": ["fuel", 1, (b) => (b[0] * 100) / 255, "Fuel level"],
    "33": ["baro", 1, (b) => b[0], "Barometric (kPa)"],
    "34": ["lambda", 4, (b) => ((b[0] * 256 + b[1]) * 2) / 65536, "Lambda (wideband S1)"],
    "42": ["voltage", 2, (b) => (b[0] * 256 + b[1]) / 1000, "Module voltage"],
    "44": ["lambda_cmd", 2, (b) => ((b[0] * 256 + b[1]) * 2) / 65536, "Commanded lambda"],
    "46": ["ambient", 1, (b) => cToF(b[0] - 40), "Ambient"],
    // Pedal is what your foot asks for; 11 is the throttle plate, which never closes below ~13 %
    "49": ["pedal", 1, (b) => (b[0] * 100) / 255, "Accelerator pedal"],
    "4C": ["cmd_throttle", 1, (b) => (b[0] * 100) / 255, "Commanded throttle"],
    "5E": ["fuel_rate", 2, (b) => (b[0] * 256 + b[1]) / 20, "Fuel rate (L/h)"],
    "5C": ["oil_temp", 1, (b) => cToF(b[0] - 40), "Oil temp"],
    // Multi-sensor temps. First byte says which sensors exist; keys whose sensor is missing stay null.
    // Hondas answer 67/68 (ECT and the intake sensors) where 05/0F can lag or average.
    "67": [["ect", "ect2"], 2, (b) => ({
      ect: b[0] & 1 ? cToF(b[1] - 40) : null,
      ect2: b[0] & 2 && b.length > 2 ? cToF(b[2] - 40) : null }), "Coolant temp sensors (ECT)"],
    "68": [["iat1", "iat2", "iat3"], 2, (b) => {
      const t = (i) => (b.length > i && b[i] !== 0 && b[i] !== 0xff ? cToF(b[i] - 40) : null);
      return { iat1: b[0] & 1 ? t(1) : null, iat2: b[0] & 2 ? t(2) : null, iat3: b[0] & 4 ? t(3) : null };
    }, "Intake air temp sensors"],
    "3C": ["cat", 2, (b) => cToF((b[0] * 256 + b[1]) / 10 - 40), "Catalyst temp (B1S1)"],
    "3E": ["cat2", 2, (b) => cToF((b[0] * 256 + b[1]) / 10 - 40), "Catalyst temp (B1S2)"],
    "77": ["cac", 2, (b) => (b[0] & 1 ? cToF(b[1] - 40) : null), "Charge air cooler temp"],
    "78": ["egt", 3, (b) => (b[0] & 1 ? cToF((b[1] * 256 + b[2]) / 10 - 40) : null), "Exhaust gas temp (B1S1)"],
    "A6": ["odometer", 4, (b) => (((b[0] << 24) >>> 0) + (b[1] << 16) + (b[2] << 8) + b[3]) / 10 * KMH_TO_MPH, "Odometer"],
  };

  // Readings worth asking for directly when the supported-PID bitmaps leave them out.
  const PROBE = ["0B", "33", "2F", "A6", "42", "0D", "0C", "34", "24", "44", "67", "68", "5C"];

  const ERRORS = ["NO DATA", "ERROR", "UNABLE TO CONNECT", "STOPPED", "CAN ERROR", "BUS INIT", "BUS BUSY",
    "FB ERROR", "DATA ERROR", "BUFFER FULL", "LV RESET", "ACT ALERT", "?"];

  function lines(raw) {
    return String(raw || "")
      .toUpperCase()
      .replace(/\r/g, "\n")
      .split("\n")
      .map((l) => l.replace(/>/g, "").trim())
      .filter((l) => l && !l.startsWith("SEARCHING"));
  }

  function isError(raw) {
    const ls = lines(raw);
    if (!ls.length) return true;
    return ls.every((l) => ERRORS.some((e) => l.includes(e)));
  }

  // Group a raw reply into logical messages (hex strings, no spaces).
  // Multi-frame CAN replies look like:  "014" / "0:4306010301..." / "1:...".
  function messages(raw) {
    const out = [];
    let multi = null;
    let count = null;
    for (let l of lines(raw)) {
      if (ERRORS.some((e) => l.includes(e)) || l === "OK") continue;
      l = l.replace(/\s+/g, "");
      const m = /^([0-9A-F]):([0-9A-F]+)$/.exec(l);
      if (m) {
        if (m[1] === "0" || multi === null) {
          multi = { parts: [], count };
          count = null;
          out.push(multi);
        }
        multi.parts.push(m[2]);
        continue;
      }
      if (/^[0-9A-F]{3}$/.test(l)) { count = parseInt(l, 16); continue; } // byte-count header of a multi-frame reply
      if (/^[0-9A-F]+$/.test(l)) {
        multi = null;
        out.push(l);
      }
    }
    // The last CAN frame is padded; the byte count says where the real data stops.
    return out.map((m) => (typeof m === "string" ? m : m.parts.join("").slice(0, m.count ? m.count * 2 : undefined)));
  }

  // Bytes after "41 <pid>" in a mode-01 reply, or null.
  function pidBytes(raw, pid) {
    const want = "41" + pid.toUpperCase();
    for (const msg of messages(raw)) {
      const i = msg.indexOf(want);
      if (i === -1 || i % 2) continue;
      const hex = msg.slice(i + want.length);
      const bytes = [];
      for (let j = 0; j + 1 < hex.length; j += 2) bytes.push(parseInt(hex.slice(j, j + 2), 16));
      return bytes;
    }
    return null;
  }

  function decodePid(raw, pid) {
    pid = pid.toUpperCase();
    const def = PIDS[pid];
    if (!def) return null;
    const b = pidBytes(raw, pid);
    if (!b || b.length < def[1]) return null;
    return def[2](b);
  }

  // Reply to a multi-PID request like "010C0D0B" (CAN allows up to 6 PIDs per request):
  // "41 0C xx xx 0D xx 0B xx". Each module that answers sends its own message with the PIDs it
  // has. Returns {pid: value}; when two modules give the same PID, the first one wins.
  const MULTI_MAX = 6;
  // Full reply length of PIDs whose table entry only lists the minimum they need to decode
  // (SAE J1979). Walking a multi-PID reply needs the real length or every PID after it shifts.
  const WIRE_LEN = { "67": 3, "68": 7, "77": 5, "78": 9 };
  function decodeMulti(raw, pids) {
    const want = new Set(pids.map((p) => p.toUpperCase()));
    const out = {};
    for (const msg of messages(raw)) {
      if (!msg.startsWith("41")) continue;
      let j = 2;
      while (j + 2 <= msg.length) {
        const pid = msg.slice(j, j + 2);
        const def = PIDS[pid];
        if (!def || !want.has(pid)) break; // padding, or a reply we can't size: stop walking
        const n = WIRE_LEN[pid] || def[1];
        const hex = msg.slice(j + 2, j + 2 + n * 2);
        if (hex.length < n * 2) break;
        const b = [];
        for (let k = 0; k < hex.length; k += 2) b.push(parseInt(hex.slice(k, k + 2), 16));
        if (!(pid in out)) out[pid] = def[2](b);
        j += 2 + n * 2;
      }
    }
    return out;
  }

  // Supported-PID bitmap from a 01 00/20/40… reply. Several modules answer that request at once
  // (on Hondas the engine ECU and the transmission both do), and with headers off we can't tell
  // which line is which, so take the union of every module's bitmap. Using only the first line
  // meant a transmission that answered first hid boost, fuel and the odometer from the engine.
  function supportedFrom(raw, base, sid = "41") {
    const want = sid + base.toUpperCase();
    const start = parseInt(base, 16);
    const out = new Set();
    for (const msg of messages(raw)) {
      const i = msg.indexOf(want);
      if (i === -1 || i % 2) continue;
      const hex = msg.slice(i + want.length, i + want.length + 8);
      if (hex.length < 8) continue;
      const b = [0, 2, 4, 6].map((j) => parseInt(hex.slice(j, j + 2), 16));
      for (let k = 0; k < 32; k++) {
        if (b[k >> 3] & (0x80 >> (k & 7))) out.add((start + k + 1).toString(16).toUpperCase().padStart(2, "0"));
      }
    }
    return [...out];
  }

  // Mode 06 (on-board monitor results), CAN format: 46 then repeating 9-byte records
  // [MID TID UASID value(2) min(2) max(2)]. Returns [{tid, unit, value, min, max}] for one MID.
  function mode06Records(raw, mid) {
    mid = mid.toUpperCase();
    const want = "46" + mid;
    for (const msg of messages(raw)) {
      const i = msg.indexOf(want);
      if (i === -1 || i % 2) continue;
      const hex = msg.slice(i + 2);
      const recs = [];
      for (let j = 0; j + 18 <= hex.length; j += 18) {
        if (hex.slice(j, j + 2) !== mid) break;
        const b = (n) => parseInt(hex.slice(j + n * 2, j + n * 2 + 2), 16);
        recs.push({ tid: b(1), unit: b(2), value: b(3) * 256 + b(4), min: b(5) * 256 + b(6), max: b(7) * 256 + b(8) });
      }
      if (recs.length) return recs;
    }
    return null;
  }

  // Per-cylinder misfire counts from mode 06 MIDs A2.. (cylinder 1..). TID 0C = this/last drive,
  // TID 0B = average over the last 10 drives (EWMA). Returns [{cyl, current, average}].
  function misfiresFrom(byMid) {
    const out = [];
    for (let n = 1; n <= 12; n++) {
      const recs = byMid[(0xa1 + n).toString(16).toUpperCase()];
      if (!recs) continue;
      const cur = recs.find((r) => r.tid === 0x0c);
      const avg = recs.find((r) => r.tid === 0x0b);
      const rec = cur || avg;
      out.push({ cyl: n, current: cur ? cur.value : null, average: avg ? avg.value : null, unit: rec ? rec.unit : null });
    }
    return out;
  }

  // How worried to be about misfire counts. A few per drive are normal on a healthy engine, so
  // this is a rate (misfires per 1,000 engine revs, revs counted from RPM samples) with levels:
  // "ok" while it's low or the drive is too short to judge, "warn" when it's clearly elevated or
  // one cylinder is far ahead of the others, "hot" only approaching where OBD misfire monitors
  // typically set P030x. Not Honda's numbers (not published): a 4-cylinder fires 2,000 times per
  // 1,000 revs, monitors usually act somewhere around 1-3 % of firings, and 1 % = 20 per 1,000
  // revs. Same defaults as the laptop app (crates/zerobidii/src/misfire.rs).
  // "units" = the car sent a unit/scaling ID other than 0x24 (counts), so don't show them as counts.
  const UASID_COUNTS = 0x24;
  const MISFIRE_THRESHOLDS = { minRevs: 2000, warnPer1k: 5, hotPer1k: 20, outlierMin: 10, outlierFactor: 4 };
  function misfireAssess(cyls, revs, th = MISFIRE_THRESHOLDS) {
    const total = cyls.reduce((a, c) => a + (c.current || 0), 0);
    const rate = revs > 0 ? Math.round((total * 1000 / revs) * 100) / 100 : null;
    const bad = cyls.filter((c) => c.unit != null && c.unit !== UASID_COUNTS);
    if (bad.length) {
      return { total, rate, level: "units", outlier: null, unitsOk: false,
        why: "Unexpected unit from the car (" + bad.map((c) => `cyl ${c.cyl} 0x${c.unit.toString(16).toUpperCase().padStart(2, "0")}`).join(", ") + "), not counts" };
    }
    let level = "ok", outlier = null, why = total ? `${total} sporadic misfire(s): normal` : "No misfires this drive";
    for (const c of cyls) {
      if (c.current == null) continue;
      const others = cyls.filter((o) => o.cyl !== c.cyl && o.current != null).map((o) => o.current);
      if (!others.length) continue;
      const avg = Math.max(1, others.reduce((a, b) => a + b, 0) / others.length);
      if (c.current >= th.outlierMin && c.current >= th.outlierFactor * avg) {
        level = "warn"; outlier = c.cyl; why = `Cylinder ${c.cyl} has ${c.current} vs ~${Math.round(avg)} on the others`;
        break;
      }
    }
    if (rate != null && revs >= th.minRevs) {
      if (rate >= th.hotPer1k) { level = "hot"; why = `${rate} per 1,000 revs: near where the ECU sets P030x`; }
      else if (rate >= th.warnPer1k) { level = "warn"; why = `${rate} per 1,000 revs is higher than a healthy engine shows`; }
    }
    return { total, rate, level, outlier, unitsOk: true, why };
  }

  // Engine revolutions from RPM samples (trapezoids; gaps over 5 s aren't bridged).
  function revsAdd(state, t, rpm) {
    if (rpm == null || !isFinite(rpm) || rpm < 0) return state;
    if (state.lastT != null) {
      const dt = (t - state.lastT) / 1000;
      if (dt > 0 && dt <= 5) state.revs += ((state.lastRpm + rpm) / 2 / 60) * dt;
    }
    state.lastT = t;
    state.lastRpm = rpm;
    return state;
  }

  // Honda manufacturer data: bytes after "62 <hi> <lo>" in a UDS 0x22 reply, or null.
  // Returns "pending" for 7F 22 78 (module busy) so the caller can ask again.
  function didBytes(raw, hex4) {
    hex4 = hex4.toUpperCase();
    for (const msg of messages(raw)) {
      const i = msg.indexOf("62" + hex4);
      if (i !== -1 && i % 2 === 0) {
        const hex = msg.slice(i + 6);
        const out = [];
        for (let j = 0; j + 1 < hex.length; j += 2) out.push(parseInt(hex.slice(j, j + 2), 16));
        return out;
      }
      if (msg.startsWith("7F2278")) return "pending";
    }
    return null;
  }

  // How the engine computer answered a "22 <id>" request, for the hunt's tally:
  // "ok" (data), "nrc:31" (7F 22 31 = no such ID, 11 = service not supported, 7F = not in this
  // session, 33 = security), "silent" (NO DATA / nothing), or null for a reply we can't read.
  function didOutcome(raw, hex4) {
    const v = didBytes(raw, hex4);
    if (Array.isArray(v)) return "ok";
    for (const msg of messages(raw)) if (msg.startsWith("7F22") && msg.length >= 6) return "nrc:" + msg.slice(4, 6);
    return isError(raw) ? "silent" : null;
  }

  function dtcCode(hex4) {
    const b1 = parseInt(hex4.slice(0, 2), 16);
    return "PCBU"[b1 >> 6] + ((b1 >> 4) & 3) + hex4.charAt(1) + hex4.slice(2, 4);
  }

  // Mode 03/07/0A reply -> ["P0420", ...]. isCan: protocol 6-9 (count byte present).
  function parseDtcs(raw, mode, isCan) {
    const resp = (0x40 + parseInt(mode, 16)).toString(16).toUpperCase();
    const codes = [];
    for (const msg of messages(raw)) {
      const i = msg.indexOf(resp);
      if (i !== 0 && !(i > 0 && i % 2 === 0)) continue;
      let hex = msg.slice(i + 2);
      let count = Infinity;
      if (isCan) {
        count = parseInt(hex.slice(0, 2), 16);
        hex = hex.slice(2);
      }
      for (let j = 0; j + 3 < hex.length && codes.length < 64 && count > 0; j += 4) {
        const h = hex.slice(j, j + 4);
        if (h === "0000") continue;
        codes.push(dtcCode(h));
        count--;
      }
    }
    return [...new Set(codes)];
  }

  // ------------------------------------------------------------ BLE link

  // Turn whatever a browser rejects with into something a human can act on.
  // Bluefy sometimes rejects with a bare string or an Error with no message, which used to
  // show up as a useless "Couldn't connect".
  function describeBleError(e) {
    const name = (e && e.name) || "";
    let msg = (e && e.message) || (typeof e === "string" ? e : "");
    if (!msg && e && typeof e === "object") { try { msg = JSON.stringify(e); } catch (_) { msg = ""; } if (msg === "{}") msg = ""; }
    if (!msg && e != null && typeof e !== "object" && e !== "") msg = String(e);
    if (!msg) msg = "The browser gave no error details";
    const raw = name && !msg.startsWith(name) ? `${name}: ${msg}` : msg;
    const m = raw.toLowerCase();
    let hint = "";
    if (name === "SecurityError" || m.includes("gesture") || m.includes("user activation"))
      hint = "The browser blocked the request. Tap the button again.";
    else if (m.includes("not available") || m.includes("unauthorized") || m.includes("permission") || m.includes("powered off") || m.includes("bluetooth is off"))
      hint = "Bluefy can't use Bluetooth. Check iOS Settings → Privacy & Security → Bluetooth → Bluefy, and that Bluetooth is on.";
    else if (name === "NetworkError" || m.includes("gatt") || m.includes("connection"))
      hint = "Found it but couldn't connect. Force-quit any other OBD app (it may be holding the adapter), then try again.";
    else if (name === "TypeError" || name === "NotSupportedError")
      hint = "This browser didn't like the search filter. Try \u201cShow all Bluetooth devices\u201d.";
    return { name, raw, hint, cancelled: name === "NotFoundError" && /cancel/.test(m) };
  }

  class ElmLink extends EventTarget {
    constructor() {
      super();
      this.buf = "";
      this.waiter = null;
      this.chain = Promise.resolve();
      this.device = null;
      this.rx = null;
      this.tx = null;
      this.isCan = true;
      this.supported = new Set();
      this.connected = false;
    }

    static available() {
      return typeof navigator !== "undefined" && !!navigator.bluetooth;
    }

    // Must be called straight from a tap (no awaits before it).
    async pick(showAll) {
      const opts = showAll
        ? { acceptAllDevices: true, optionalServices: SERVICES }
        : { filters: [...NAME_PREFIXES.map((namePrefix) => ({ namePrefix })), { services: [uuid16(0xfff0)] }, { services: [uuid16(0xffe0)] }],
            optionalServices: SERVICES };
      this.device = await navigator.bluetooth.requestDevice(opts);
      return this.device;
    }

    async open(log) {
      const say = (m) => log && log(m);
      const dev = this.device;
      dev.addEventListener("gattserverdisconnected", () => this._lost());
      say(`Connecting to ${dev.name || "adapter"}…`);
      const gatt = await dev.gatt.connect();
      let services = [];
      try {
        services = await gatt.getPrimaryServices();
      } catch (e) {
        for (const s of SERVICES) {
          try { services.push(await gatt.getPrimaryService(s)); } catch (_) { /* not on this adapter */ }
        }
      }
      let rx = null, tx = null;
      for (const svc of services) {
        let chars = [];
        try { chars = await svc.getCharacteristics(); } catch (_) { continue; }
        const n = chars.find((c) => c.properties.notify || c.properties.indicate);
        const w = chars.find((c) => c.properties.write || c.properties.writeWithoutResponse);
        if (n && w) { rx = n; tx = w; break; }
        rx = rx || n; tx = tx || w;
      }
      if (!rx || !tx) throw new Error("This adapter doesn't expose a serial (ELM327) service.");
      this.rx = rx;
      this.tx = tx;
      const dec = new TextDecoder();
      rx.addEventListener("characteristicvaluechanged", (e) => this._data(dec.decode(e.target.value)));
      await rx.startNotifications();
      this.connected = true;
      say("Waking the adapter…");
      await this.cmd("ATZ", 4000).catch(() => "");
      for (const c of ["ATE0", "ATL0", "ATS0", "ATH0", "ATAT2", "ATSP0"]) await this.cmd(c, 2000).catch(() => "");
      say("Talking to the car…");
      let r = await this.cmd("0100", 10000);
      if (isError(r)) r = await this.cmd("0100", 10000);
      if (isError(r)) throw new Error("Adapter is on, but the car didn't answer. Ignition on?");
      this.supported = new Set(supportedFrom(r, "00"));
      for (const base of ["20", "40", "60", "80", "A0"]) {
        if (!this.supported.has(base)) break;
        const more = await this.cmd("01" + base, 3000).catch(() => "");
        supportedFrom(more, base).forEach((p) => this.supported.add(p));
      }
      // Ask directly for the readings the dash is built around, even if no bitmap listed them.
      // Some cars under-report, and a reply is the only proof that counts.
      for (const pid of PROBE) {
        if (this.supported.has(pid)) continue;
        const v = decodePid(await this.cmd("01" + pid, 3000).catch(() => ""), pid);
        if (v != null) this.supported.add(pid);
      }
      const dp = await this.cmd("ATDPN", 2000).catch(() => "");
      const proto = (dp.match(/A?([0-9A-C])\s*$/m) || [])[1];
      this.isCan = !proto || "6789".includes(proto);
      // Several PIDs per request is roughly 3-5x faster than one at a time. Only CAN cars take it,
      // and some clone adapters choke on it, so prove it works before using it.
      this.multi = false;
      if (this.isCan) {
        const test = ["0C", "0D", "0B", "11"].filter((p) => this.supported.has(p));
        if (test.length >= 2) {
          const got = decodeMulti(await this.cmd("01" + test.join(""), 3000).catch(() => ""), test);
          this.multi = Object.keys(got).length === test.length;
        }
      }
      say("Live");
      return { name: dev.name, supported: [...this.supported], isCan: this.isCan, multi: this.multi };
    }

    _data(s) {
      this.buf += s;
      const i = this.buf.indexOf(">");
      if (i !== -1 && this.waiter) {
        const out = this.buf.slice(0, i);
        this.buf = this.buf.slice(i + 1);
        const w = this.waiter;
        this.waiter = null;
        w.resolve(out);
      }
    }

    _lost() {
      if (!this.connected) return;
      this.connected = false;
      if (this.waiter) { this.waiter.reject(new Error("Disconnected")); this.waiter = null; }
      this.dispatchEvent(new Event("disconnected"));
    }

    cmd(text, timeout = 2500) {
      const run = async () => {
        if (!this.connected) throw new Error("Not connected");
        this.buf = "";
        const p = new Promise((resolve, reject) => {
          const t = setTimeout(() => {
            if (this.waiter && this.waiter.resolve === res) this.waiter = null;
            reject(new Error(`Timeout on ${text}`));
          }, timeout);
          const res = (v) => { clearTimeout(t); resolve(v); };
          this.waiter = { resolve: res, reject: (e) => { clearTimeout(t); reject(e); } };
        });
        const data = new TextEncoder().encode(text + "\r");
        for (let i = 0; i < data.length; i += 20) {
          const chunk = data.slice(i, i + 20);
          if (this.tx.properties.writeWithoutResponse && this.tx.writeValueWithoutResponse) await this.tx.writeValueWithoutResponse(chunk);
          else await this.tx.writeValue(chunk);
        }
        return p;
      };
      const next = this.chain.then(run, run);
      this.chain = next.catch(() => {});
      return next;
    }

    async read(pid) {
      const r = await this.cmd("01" + pid, 2500);
      return decodePid(r, pid);
    }

    // Read a group of PIDs: one request when multi-PID works, one at a time otherwise.
    // Returns {pid: value} for the ones that answered. Throws only if the whole group failed.
    async readMany(pids) {
      if (this.multi && pids.length > 1) {
        // Long variable-format PIDs go last: if a car sizes one differently, only it is lost.
        pids = [...pids].sort((a, b) => (a in WIRE_LEN) - (b in WIRE_LEN));
        const out = {};
        for (let i = 0; i < pids.length; i += MULTI_MAX) {
          const chunk = pids.slice(i, i + MULTI_MAX);
          Object.assign(out, decodeMulti(await this.cmd("01" + chunk.join(""), 3000), chunk));
        }
        return out;
      }
      const out = {};
      let failed = 0, last = null;
      for (const pid of pids) {
        try {
          const v = await this.read(pid);
          if (v != null) out[pid] = v;
        } catch (e) {
          if (!this.connected) throw e;
          failed++; last = e;
        }
      }
      if (failed && failed === pids.length) throw last;
      return out;
    }

    async readCodes() {
      const st = this.supported.has("01") ? decodePid(await this.cmd("0101", 3000), "01") : null;
      const stored = parseDtcs(await this.cmd("03", 6000), "03", this.isCan);
      const pending = parseDtcs(await this.cmd("07", 6000).catch(() => ""), "07", this.isCan);
      return { mil: st ? st.mil : null, count: st ? st.dtc_count : stored.length, codes: stored, pending };
    }

    // Mode 06 misfire counters (CAN only). Null when the car doesn't offer them.
    async readMisfires() {
      if (!this.isCan) return null;
      if (!this.mids) this.mids = new Set(supportedFrom(await this.cmd("06A0", 3000).catch(() => ""), "A0", "46"));
      const byMid = {};
      for (let n = 1; n <= 12; n++) {
        const mid = (0xa1 + n).toString(16).toUpperCase();
        if (!this.mids.has(mid)) continue;
        const recs = mode06Records(await this.cmd("06" + mid, 3000).catch(() => ""), mid);
        if (recs) byMid[mid] = recs;
      }
      const cyls = misfiresFrom(byMid);
      return cyls.length ? cyls : null;
    }

    // Get a stalled adapter answering again. A command our side gave up on can leave the ELM
    // still busy (or a BLE adapter wedged), and every command after it then times out too.
    // Anything sent aborts a pending request; if even ATI gets no answer, warm-start it and
    // put back the settings open() made. Returns false if it still won't answer.
    async recover() {
      if (!this.connected) return false;
      const settle = async () => { await new Promise((r) => setTimeout(r, 300)); this.buf = ""; };
      try { await this.cmd("ATI", 2500); await settle(); return true; } catch (_) { /* try harder */ }
      try { await this.cmd("ATWS", 5000); } catch (_) { return false; }
      for (const c of ["ATE0", "ATL0", "ATS0", "ATH0", "ATAT2"]) await this.cmd(c, 2000).catch(() => "");
      await settle();
      return true;
    }

    async _header(h) {
      try { await this.cmd(h, 3000); }
      catch (e) {
        if (!(await this.recover())) throw new Error("The adapter stopped answering. Unplug it for 10 seconds (or reconnect), then tap Continue.");
        await this.cmd(h, 3000);
      }
    }

    // Read Honda data identifiers from the engine computer (11-bit 7E0). Read-only: the only
    // request built here is "22 <hi> <lo>" (UDS ReadDataByIdentifier). Header goes back to
    // the normal broadcast (7DF) afterwards. Returns { "2614": [bytes] | null, ... }.
    // `tally`, if given, counts how each request was answered (see didOutcome).
    async readDids(dids, tally) {
      if (!this.isCan) return null;
      const out = {};
      const count = (k) => { if (tally) tally[k] = (tally[k] || 0) + 1; };
      await this._header("ATSH7E0");
      try {
        for (const did of dids) {
          const h = (typeof did === "number" ? did.toString(16) : did).toUpperCase().padStart(4, "0");
          if (!/^[0-9A-F]{4}$/.test(h)) continue;
          let raw = await this.cmd("22" + h, 1500).catch(() => null);
          if (raw === null) {
            // Our side timed out, so the adapter may still be busy: get it back before going on.
            count("timeout");
            await this._header("ATSH7E0");
            out[h] = null;
            continue;
          }
          let v = didBytes(raw, h);
          if (v === "pending") {
            await new Promise((r) => setTimeout(r, 300));
            raw = await this.cmd("22" + h, 2500).catch(() => "");
            v = didBytes(raw, h);
          }
          count(didOutcome(raw, h) || "other");
          out[h] = Array.isArray(v) ? v : null;
        }
      } finally {
        await this.cmd("ATSH7DF", 1500).catch(() => {});
      }
      return out;
    }

    async clearCodes() {
      const r = await this.cmd("04", 8000);
      if (!lines(r).some((l) => l.replace(/\s/g, "").startsWith("44"))) throw new Error("The car didn't confirm the clear (" + (lines(r)[0] || "no reply") + ")");
      return true;
    }

    async close() {
      this.connected = false;
      try { if (this.device && this.device.gatt.connected) this.device.gatt.disconnect(); } catch (_) {}
    }
  }

  return { SERVICES, describeBleError, mode06Records, misfiresFrom, misfireAssess, revsAdd, MISFIRE_THRESHOLDS, UASID_COUNTS, didBytes, didOutcome, PIDS, lines, isError, messages, pidBytes, decodePid, decodeMulti, MULTI_MAX, supportedFrom, parseDtcs, dtcCode, ElmLink, KPA_TO_PSI };
});
