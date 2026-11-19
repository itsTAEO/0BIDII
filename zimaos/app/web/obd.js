/* 0BIDII OBD layer: ELM327 over Web Bluetooth + pure response parsers.
 * Works in the browser (window.OBD) and in Node (module.exports) for tests. */
(function (root, factory) {
  const api = factory();
  if (typeof module === "object" && module.exports) module.exports = api;
  else root.OBD = api;
})(typeof self !== "undefined" ? self : this, function () {
  "use strict";

  // GATT services used by ELM327 BLE adapters (Veepeak OBDCheck BLE/BLE+, vLinker, OBDLink CX, clones)
  const SERVICES = [
    0xfff0, 0xffe0, 0x18f0,
    "e7810a71-73ae-499d-8c15-faa9aef0c3f2",
    "0000fff0-0000-1000-8000-00805f9b34fb",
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
    "2F": ["fuel", 1, (b) => (b[0] * 100) / 255, "Fuel level"],
    "33": ["baro", 1, (b) => b[0], "Barometric (kPa)"],
    "42": ["voltage", 2, (b) => (b[0] * 256 + b[1]) / 1000, "Module voltage"],
    "46": ["ambient", 1, (b) => cToF(b[0] - 40), "Ambient"],
    "5C": ["oil_temp", 1, (b) => cToF(b[0] - 40), "Oil temp"],
    "A6": ["odometer", 4, (b) => (((b[0] << 24) >>> 0) + (b[1] << 16) + (b[2] << 8) + b[3]) / 10 * KMH_TO_MPH, "Odometer"],
  };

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
    for (let l of lines(raw)) {
      if (ERRORS.some((e) => l.includes(e)) || l === "OK") continue;
      l = l.replace(/\s+/g, "");
      const m = /^([0-9A-F]):([0-9A-F]+)$/.exec(l);
      if (m) {
        if (m[1] === "0" || multi === null) {
          multi = { parts: [] };
          out.push(multi);
        }
        multi.parts.push(m[2]);
        continue;
      }
      if (/^[0-9A-F]{3}$/.test(l)) continue; // byte-count header of a multi-frame reply
      if (/^[0-9A-F]+$/.test(l)) {
        multi = null;
        out.push(l);
      }
    }
    return out.map((m) => (typeof m === "string" ? m : m.parts.join("")));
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

  // Supported-PID bitmap from 0100/0120/...; returns list of hex pids.
  function supportedFrom(raw, base) {
    const b = pidBytes(raw, base);
    if (!b || b.length < 4) return [];
    const start = parseInt(base, 16);
    const out = [];
    for (let i = 0; i < 32; i++) {
      if (b[i >> 3] & (0x80 >> (i & 7))) out.push((start + i + 1).toString(16).toUpperCase().padStart(2, "0"));
    }
    return out;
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
        : { filters: [...NAME_PREFIXES.map((namePrefix) => ({ namePrefix })), { services: [0xfff0] }, { services: [0xffe0] }],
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
      for (const c of ["ATE0", "ATL0", "ATS0", "ATH0", "ATAT1", "ATSP0"]) await this.cmd(c, 2000).catch(() => "");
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
      const dp = await this.cmd("ATDPN", 2000).catch(() => "");
      const proto = (dp.match(/A?([0-9A-C])\s*$/m) || [])[1];
      this.isCan = !proto || "6789".includes(proto);
      say("Live");
      return { name: dev.name, supported: [...this.supported], isCan: this.isCan };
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

    async readCodes() {
      const st = this.supported.has("01") ? decodePid(await this.cmd("0101", 3000), "01") : null;
      const stored = parseDtcs(await this.cmd("03", 6000), "03", this.isCan);
      const pending = parseDtcs(await this.cmd("07", 6000).catch(() => ""), "07", this.isCan);
      return { mil: st ? st.mil : null, count: st ? st.dtc_count : stored.length, codes: stored, pending };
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

  return { SERVICES, PIDS, lines, isError, messages, pidBytes, decodePid, supportedFrom, parseDtcs, dtcCode, ElmLink, KPA_TO_PSI };
});
