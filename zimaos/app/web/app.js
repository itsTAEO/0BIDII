/* 0BIDII web app: Dash (live OBD), Link (car status), Log (maintenance), Trips, Setup. */
(() => {
  "use strict";

  // ------------------------------------------------------------ helpers
  const $ = (s, el = document) => el.querySelector(s);
  const $$ = (s, el = document) => [...el.querySelectorAll(s)];
  const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
  const int = (n) => (n == null || isNaN(n) ? "—" : Math.round(n).toLocaleString());
  const fix = (n, d = 1) => (n == null || isNaN(n) ? "—" : Number(n).toFixed(d));
  const money = (n) => "$" + Number(n || 0).toLocaleString(undefined, { minimumFractionDigits: 2, maximumFractionDigits: 2 });
  const today = () => new Date().toLocaleDateString("en-CA");
  const tzo = () => new Date().getTimezoneOffset();
  const LS = {
    get(k, d) { try { const v = localStorage.getItem("obidii." + k); return v == null ? d : JSON.parse(v); } catch (_) { return d; } },
    set(k, v) { try { localStorage.setItem("obidii." + k, JSON.stringify(v)); } catch (_) { /* storage full or blocked */ } },
  };
  function ago(iso) {
    if (!iso) return "never";
    const s = (Date.now() - new Date(iso).getTime()) / 1000;
    if (s < 60) return "just now";
    if (s < 3600) return Math.round(s / 60) + " min ago";
    if (s < 86400) return Math.round(s / 3600) + " h ago";
    const d = Math.round(s / 86400);
    return d === 1 ? "yesterday" : d + " days ago";
  }
  function fmtDate(iso) {
    const d = new Date(iso.length === 10 ? iso + "T12:00:00" : iso);
    return d.toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" });
  }
  function toast(msg, err) {
    const t = $("#toast");
    t.textContent = msg;
    t.className = "toast on" + (err ? " err" : "");
    clearTimeout(toast.t);
    toast.t = setTimeout(() => (t.className = "toast"), err ? 4200 : 2400);
  }
  const ICON = {
    plus: '<svg viewBox="0 0 24 24"><path d="M12 5v14M5 12h14"/></svg>',
    down: '<svg viewBox="0 0 24 24"><path d="M12 4v11M7 10l5 5 5-5M5 20h14"/></svg>',
    bt: '<svg viewBox="0 0 24 24"><path d="m7 7 10 10-5 5V2l5 5L7 17"/></svg>',
    cam: '<svg viewBox="0 0 24 24"><path d="M4 8h3l2-3h6l2 3h3v11H4z"/><circle cx="12" cy="13" r="3.5"/></svg>',
    engine: '<svg viewBox="0 0 24 24"><path d="M3 10v6M3 13h3M6 9h3V7h5v2h2l2 2h3v6h-3l-2 2H9l-3-3z"/></svg>',
    refresh: '<svg viewBox="0 0 24 24"><path d="M20 12a8 8 0 1 1-2.3-5.6M20 4v5h-5"/></svg>',
  };

  // ------------------------------------------------------------ state
  const S = {
    tab: "dash",
    status: null,
    settings: null,
    link: null,
    records: [],
    q: "",
    cat: "",
    trips: [],
    live: { state: "offline", msg: "", v: {}, at: {}, name: "", supported: [] },
  };

  // ------------------------------------------------------------ API
  async function api(path, opts = {}) {
    const init = { method: opts.method || "GET", credentials: "same-origin", headers: {} };
    if (opts.body !== undefined) {
      if (opts.body instanceof Blob) {
        init.body = opts.body;
        init.headers["Content-Type"] = opts.type || opts.body.type || "application/octet-stream";
      } else {
        init.body = JSON.stringify(opts.body);
        init.headers["Content-Type"] = "application/json";
      }
    }
    const res = await fetch("/api/" + path, init);
    if (res.status === 401 && path !== "login") {
      S.status = { ...(S.status || {}), authed: false };
      renderLogin();
      throw new Error("Login required");
    }
    const data = await res.json().catch(() => ({}));
    if (!res.ok) throw Object.assign(new Error(data.error || `HTTP ${res.status}`), { status: res.status });
    return data;
  }

  // ------------------------------------------------------------ theme
  function applyTheme() {
    const pref = LS.get("theme", "dark");
    const dark = pref === "auto" ? matchMedia("(prefers-color-scheme: dark)").matches : pref === "dark";
    document.documentElement.dataset.theme = dark ? "dark" : "light";
    $('meta[name="theme-color"]').content = dark ? "#0b0b0d" : "#f4f4f6";
  }
  matchMedia("(prefers-color-scheme: dark)").addEventListener?.("change", applyTheme);

  // ------------------------------------------------------------ sheet
  function openSheet(html, onMount) {
    const wrap = $("#sheetWrap");
    $("#sheet").innerHTML = '<div class="grab"></div>' + html;
    wrap.hidden = false;
    document.body.style.overflow = "hidden";
    onMount && onMount($("#sheet"));
  }
  function closeSheet() {
    $("#sheetWrap").hidden = true;
    $("#sheet").innerHTML = "";
    document.body.style.overflow = "";
  }
  $("#sheetWrap").addEventListener("click", (e) => { if (e.target.id === "sheetWrap") closeSheet(); });
  document.addEventListener("keydown", (e) => { if (e.key === "Escape" && !$("#sheetWrap").hidden) closeSheet(); });

  function confirmSheet({ title, body, ok = "Confirm", danger = false }) {
    return new Promise((resolve) => {
      openSheet(`<h3>${esc(title)}</h3><div class="stack">${body}</div>
        <div class="actions"><button class="btn ghost" data-a="no">Cancel</button>
        <button class="btn ${danger ? "danger" : "primary"}" data-a="yes">${esc(ok)}</button></div>`, (el) => {
        el.addEventListener("click", (e) => {
          const a = e.target.closest("[data-a]")?.dataset.a;
          if (!a) return;
          closeSheet();
          resolve(a === "yes");
        });
      });
    });
  }

  // ------------------------------------------------------------ live OBD
  const elm = window.OBD && OBD.ElmLink.available() ? new OBD.ElmLink() : null;
  let trip = null; // {key, started, samples: []}
  let lastSample = 0;
  let snapshot = {};
  let hiddenAt = 0;
  let fuelHist = [];
  let wakeLock = null;

  // Keep the screen on while recording. When the phone locks, iOS freezes the page and the log
  // gets a hole, so this is what stops the gaps. Browsers without Wake Lock get a warning instead.
  async function keepAwake(on) {
    if (!on) {
      try { if (wakeLock) await wakeLock.release(); } catch (_) {}
      wakeLock = null;
      return;
    }
    if (wakeLock || document.visibilityState !== "visible") return;
    if (!("wakeLock" in navigator)) { S.live.awake = false; return; }
    try {
      wakeLock = await navigator.wakeLock.request("screen");
      S.live.awake = true;
      wakeLock.addEventListener("release", () => { wakeLock = null; });
    } catch (_) {
      S.live.awake = false;
    }
  }

  // The page was frozen (screen locked, app switched). Everything on screen is old now: wipe it so
  // nothing stale lands in the log, and let the next sample carry a gap marker.
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden") {
      hiddenAt = Date.now();
      if (trip) flushTrip();
      return;
    }
    if (S.live.state !== "live") return;
    if (hiddenAt && Date.now() - hiddenAt > 2000) { S.live.v = {}; S.live.at = {}; }
    hiddenAt = 0;
    keepAwake(true);
  });

  // Fuel level straight from the tank sender swings with sloshing (high on the gas, low on the
  // brakes). Use the median of the last few minutes, and only readings taken while stopped
  // when there are enough of them, since those are the honest ones.
  const FUEL_WINDOW_MS = 180000;
  function smoothFuel(raw, t) {
    const v = S.live.v, at = S.live.at;
    const still = v.speed != null && v.speed < 2 && t - (at.speed || 0) < 5000;
    fuelHist.push({ t, v: raw, still });
    fuelHist = fuelHist.filter((x) => t - x.t <= FUEL_WINDOW_MS);
    const parked = fuelHist.filter((x) => x.still);
    const pool = (parked.length >= 3 ? parked : fuelHist).map((x) => x.v).sort((a, b) => a - b);
    const mid = pool.length >> 1;
    return pool.length % 2 ? pool[mid] : (pool[mid - 1] + pool[mid]) / 2;
  }

  function setLive(state, msg) {
    S.live.state = state;
    S.live.msg = msg || "";
    const pill = $("#linkPill");
    pill.dataset.state = state;
    $("span", pill).textContent = { live: "Live", busy: "Connecting", error: "Error", offline: "Offline" }[state] || state;
    if (S.tab === "dash") renderDash();
    else if (S.tab === "link") renderLink();
  }

  function connect(showAll) {
    if (!elm) return;
    if (elm.connected) return;
    // requestDevice must be the very first thing the tap does (Bluefy is strict about this),
    // so start it before touching the screen.
    let picking;
    try { picking = elm.pick(showAll); } catch (e) { picking = Promise.reject(e); }
    setLive("busy", "Pick your adapter…");
    picking
      .then(() => elm.open((m) => setLive("busy", m)))
      .then((info) => {
        S.live.name = info.name || "Adapter";
        S.live.supported = info.supported;
        S.live.v = {};
        S.live.at = {};
        S.live.multi = !!info.multi;
        S.live.misfires = null; S.live.misfireOk = null; S.live.misfireAt = 0;
        fuelHist = [];
        lastSample = 0;
        trip = { key: newKey(), started: new Date().toISOString(), samples: [] };
        setLive("live");
        toast("Connected to " + S.live.name);
        keepAwake(true).then(() => {
          if (S.live.awake === false) toast("This browser can't keep the screen on. Set Auto-Lock to Never while driving or the log gets holes.", true);
          if (S.tab === "dash") renderDash();
        });
        pollLoop();
      })
      .catch((e) => {
        elm.close();
        const d = OBD.describeBleError(e);
        try { console.warn("[0BIDII] connect failed", e); } catch (_) {}
        if (d.cancelled) { setLive("offline"); return; }
        S.live.hint = d.hint || (showAll ? "" : "Try \u201cShow all Bluetooth devices\u201d below.");
        setLive("error", d.raw);
      });
  }
  if (elm) elm.addEventListener("disconnected", () => { endTrip(); keepAwake(false); setLive("offline", "Adapter disconnected"); });

  async function disconnect() {
    await elm.close();
    endTrip();
    keepAwake(false);
    setLive("offline");
  }

  function newKey() {
    const a = new Uint8Array(9);
    crypto.getRandomValues(a);
    return "t" + Date.now().toString(36) + [...a].map((b) => b.toString(36)).join("").slice(0, 10);
  }

  const FAST = ["0C", "0D", "0B", "11", "04"];
  const SLOW = ["05", "0F", "34", "24", "2F", "42", "10", "5C", "06", "07", "44", "0E", "46", "A6", "01", "33"];
  const AFR_STOICH = 14.7; // gasoline; lambda is the honest number, AFR is lambda × 14.7
  const MISFIRE_EVERY_MS = 30000;
  const SNAP_KEYS = { fuel: "fuel", voltage: "voltage", coolant: "coolant", odometer: "odometer", oil_temp: "oil_temp", ambient: "ambient" };

  // Store one reading and when it arrived. The timestamp is what keeps the log honest: a value
  // only goes into a sample if it was actually read since the previous sample.
  function applyReading(pid, v, t) {
    const key = OBD.PIDS[pid][0];
    if (key === "status") {
      S.live.v.mil = v.mil;
      S.live.v.dtc_count = v.dtc_count;
      snapshot.mil = v.mil;
      snapshot.dtc_count = v.dtc_count;
      return;
    }
    if (key === "fuel") v = smoothFuel(v, t);
    S.live.v[key] = v;
    S.live.at[key] = t;
    if (SNAP_KEYS[key]) snapshot[key] = v;
  }

  async function pollLoop() {
    const sup = new Set(elm.supported);
    const fast = FAST.filter((p) => sup.has(p));
    const slow = SLOW.filter((p) => sup.has(p));
    let si = 0;
    let fails = 0;
    while (elm.connected) {
      // Every loop: all the fast PIDs, plus the next slice of slow ones (a full request's worth
      // when the adapter takes multi-PID requests, one otherwise).
      const take = Math.min(elm.multi ? OBD.MULTI_MAX : 1, slow.length);
      const slowBatch = [];
      for (let k = 0; k < take; k++) slowBatch.push(slow[si++ % slow.length]);
      for (const group of [fast, slowBatch]) {
        if (!group.length) continue;
        if (!elm.connected) return;
        try {
          const vals = await elm.readMany(group);
          fails = 0;
          const t = Date.now();
          for (const [pid, v] of Object.entries(vals)) applyReading(pid, v, t);
        } catch (e) {
          if (!elm.connected) return;
          if (++fails > 8) { toast("Lost the adapter", true); await disconnect(); return; }
        }
      }
      if (S.live.misfireOk !== false && Date.now() - (S.live.misfireAt || 0) > MISFIRE_EVERY_MS) {
        S.live.misfireAt = Date.now();
        try {
          const m = await elm.readMisfires();
          if (m) S.live.misfires = m;
          else if (S.live.misfireOk == null) S.live.misfireOk = false; // car doesn't offer them; stop asking
          if (m) S.live.misfireOk = true;
        } catch (_) {}
      }
      const v = S.live.v, at = S.live.at;
      if (v.map != null) { v.boost = (v.map - (v.baro || 101.3)) * OBD.KPA_TO_PSI; at.boost = at.map; }
      if (v.lambda != null) { v.afr = v.lambda * AFR_STOICH; at.afr = at.lambda; }
      if (S.tab === "dash") updateDash();
      recordSample();
      if (!sup.size) await new Promise((r) => setTimeout(r, 500));
    }
  }

  const REC_KEYS = ["rpm", "speed", "boost", "map", "baro", "throttle", "load", "coolant", "iat", "maf", "fuel", "voltage",
    "oil_temp", "ambient", "stft", "ltft", "timing", "lambda", "afr", "lambda_cmd"];
  const GAP_MS = 5000;
  function recordSample() {
    const now = Date.now();
    if (!trip || now - lastSample < 1000) return;
    const s = { ts: now };
    // A hole in the log is marked, not hidden: gap = seconds since the previous sample.
    if (lastSample && now - lastSample > GAP_MS) s.gap = Math.round((now - lastSample) / 100) / 10;
    for (const k of REC_KEYS) {
      const val = S.live.v[k];
      // Fresh or blank: carrying an old value forward makes the log lie about when it changed.
      if (val != null && isFinite(val) && (S.live.at[k] || 0) > lastSample) s[k] = Math.round(val * 100) / 100;
    }
    lastSample = now;
    trip.samples.push(s);
    if (trip.samples.length >= 15) flushTrip();
  }

  function flushTrip(ended) {
    if (!trip) return;
    const batch = { trip: trip.key, started: trip.started, source: deviceName(), samples: trip.samples.splice(0) };
    if (Object.keys(snapshot).length) { batch.snapshot = { ...snapshot, source: deviceName() }; snapshot = {}; }
    if (ended) batch.ended = new Date().toISOString();
    if (batch.samples.length || batch.snapshot || batch.ended) enqueue(batch);
  }

  function endTrip() {
    if (!trip) return;
    flushTrip(true);
    trip = null;
    syncQueue();
  }

  function deviceName() {
    const ua = navigator.userAgent;
    return /iPhone/.test(ua) ? "iPhone" : /iPad/.test(ua) ? "iPad" : /Android/.test(ua) ? "Android" : /Mac/.test(ua) ? "Mac" : /Windows/.test(ua) ? "Windows" : "Laptop";
  }

  // queue (survives no-signal stretches and app restarts)
  const MAX_QUEUED = 40000;
  function queue() { return LS.get("queue", []); }
  function enqueue(b) {
    const q = queue();
    q.push(b);
    let n = q.reduce((a, x) => a + x.samples.length, 0);
    while (n > MAX_QUEUED && q.length > 1) n -= q.shift().samples.length;
    LS.set("queue", q);
    syncQueue();
  }
  let syncing = false;
  async function syncQueue() {
    if (syncing || (S.status && S.status.auth && !S.status.authed)) return;
    syncing = true;
    try {
      let q = queue();
      while (q.length) {
        try {
          await api("telemetry", { method: "POST", body: q[0] });
        } catch (e) {
          if (!e.status || e.status === 401 || e.status === 429 || e.status >= 500) break; // try later
          // a 4xx means the batch itself is bad: drop it so it doesn't block the rest
        }
        q = queue();
        q.shift();
        LS.set("queue", q);
      }
    } finally {
      syncing = false;
    }
  }
  setInterval(syncQueue, 15000);
  addEventListener("online", syncQueue);
  addEventListener("pagehide", () => { if (trip) flushTrip(); });

  // ------------------------------------------------------------ DASH
  const RPM_MAX = 8000, REDLINE = 6500;
  function arcPath(cx, cy, r, a0, a1) {
    const p = (a) => [cx + r * Math.cos((a * Math.PI) / 180), cy + r * Math.sin((a * Math.PI) / 180)];
    const [x0, y0] = p(a0), [x1, y1] = p(a1);
    return `M${x0.toFixed(1)} ${y0.toFixed(1)} A${r} ${r} 0 ${a1 - a0 > 180 ? 1 : 0} 1 ${x1.toFixed(1)} ${y1.toFixed(1)}`;
  }
  function tachSvg() {
    const A0 = 145, A1 = 395, cx = 160, cy = 150, r = 128;
    const ang = (rpm) => A0 + ((A1 - A0) * rpm) / RPM_MAX;
    let labels = "";
    for (let k = 0; k <= 8; k++) {
      const a = (ang(k * 1000) * Math.PI) / 180;
      labels += `<text x="${(cx + (r - 26) * Math.cos(a)).toFixed(1)}" y="${(cy + (r - 26) * Math.sin(a) + 4).toFixed(1)}" text-anchor="middle"${k * 1000 >= REDLINE ? ' style="fill:var(--red)"' : ""}>${k}</text>`;
    }
    return `<svg class="tach" viewBox="0 0 320 250" aria-hidden="true">
      <path class="track" d="${arcPath(cx, cy, r, A0, A1)}" fill="none" stroke-width="12" stroke-linecap="round"/>
      <path class="red" d="${arcPath(cx, cy, r + 10, ang(REDLINE), A1)}" fill="none" stroke-width="3"/>
      <path class="val" id="tachVal" d="${arcPath(cx, cy, r, A0, A1)}" fill="none" stroke-width="12" stroke-linecap="round" pathLength="100" stroke-dasharray="0 1000" visibility="hidden"/>
      ${labels}
      <text x="${cx}" y="${cy + 70}" text-anchor="middle">×1000 r/min</text>
    </svg>`;
  }
  const TILES = [
    ["coolant", "Coolant", "°F", 0, (v) => (v > 230 ? "hot" : v < 150 ? "warn" : "")],
    ["iat", "Intake air", "°F", 0],
    ["throttle", "Throttle", "%", 0],
    ["load", "Load", "%", 0],
    ["voltage", "Battery", "V", 1, (v) => (v < 12.2 ? "warn" : v > 15 ? "hot" : "")],
    ["fuel", "Fuel", "%", 0, (v) => (v < 12 ? "warn" : "")],
    ["maf", "MAF", "g/s", 1],
    ["oil_temp", "Oil temp", "°F", 0, (v) => (v > 260 ? "hot" : "")],
    ["stft", "Short trim", "%", 1, (v) => (Math.abs(v) > 10 ? "warn" : "")],
    ["ltft", "Long trim", "%", 1, (v) => (Math.abs(v) > 10 ? "warn" : "")],
    ["lambda", "Lambda", "λ", 2],
    ["afr", "AFR", ":1", 1],
    ["lambda_cmd", "Target", "λ", 2],
    ["timing", "Timing", "°", 1],
    ["ambient", "Outside", "°F", 0],
  ];

  function renderDash() {
    const L = S.live;
    const live = L.state === "live";
    let top = "";
    if (!elm) {
      const ios = /iPhone|iPad/.test(navigator.userAgent);
      top = `<div class="card connect-card"><b>Live data needs a Bluetooth-capable browser</b>
        <p class="muted small">${ios
          ? "iPhone Safari can't talk to Bluetooth adapters. Open this same address in the free <b>Bluefy</b> browser to get the live dash. Link, Log and Trips work fine right here."
          : "Use Chrome or Edge on your laptop or an Android phone. Link, Log and Trips work in any browser."}</p>
        ${!isSecureContext ? '<div class="note warn">This page is on plain HTTP. Bluetooth also needs <b>HTTPS</b>. See Setup → Connection.</div>' : ""}</div>`;
    } else if (!live) {
      top = `<div class="card connect-card">
        <b style="font-size:17px">${L.state === "busy" ? esc(L.msg || "Connecting…") : "Plug in the Veepeak, ignition on"}</b>
        <p class="muted small">${L.state === "error" ? esc(L.msg) : "Trips record automatically and sync to XNAS2 when there's signal."}</p>
        ${L.state === "error" && L.hint ? `<div class="note warn small" style="margin:6px 0 10px">${esc(L.hint)}</div>` : ""}
        <button class="btn primary block" id="btnConnect" ${L.state === "busy" ? "disabled" : ""}>${ICON.bt} Connect adapter</button>
        <button class="btn ghost block small" id="btnConnectAll" style="margin-top:8px" ${L.state === "busy" ? "disabled" : ""}>Don't see it? Show all Bluetooth devices</button>
      </div>`;
    }
    let tiles = TILES.filter(([k]) => !live || L.supported.length === 0 || L.v[k] != null || pidFor(k))
      .map(([k, label, unit]) => `<div class="tile" id="t_${k}"><div class="k">${label}</div><div class="v num"><span>—</span><small>${unit}</small></div></div>`).join("");
    if (live && L.misfireOk !== false) tiles += `<div class="tile" id="t_misfire"><div class="k">Misfires</div><div class="v num"><span>…</span><small class="sub"></small></div></div>`;
    $("#view").innerHTML = `${top}
      <div class="dash ${live ? "fit" : ""}"><div class="dash-gauges">
      <div class="cluster" style="${live ? "" : "opacity:.45"}">${tachSvg()}
        <div class="center"><div class="speed num" id="dSpeed">0</div><div class="speed-u">MPH</div><div class="rpm-read num" id="dRpm">— rpm</div></div>
      </div>
      <div class="boost card">
        <div class="row spread small"><b>BOOST</b><span class="num" id="dBoost">— psi</span></div>
        <div class="bar red" style="margin-top:8px"><b id="dBoostBar" style="width:0"></b></div>
      </div>
      </div><div class="dash-data">
      <div class="grid g3 g3-wide tiles">${tiles}</div>
      ${live ? `<div class="row spread dash-rec"><span class="small muted"><i class="rec-dot" id="dRec">●</i> <span id="dRecTxt">Recording</span> · ${esc(L.name)}${L.awake === false ? ' · <b class="warn-txt">screen can lock</b>' : ""}${queue().length ? ` · ${queue().reduce((a, b) => a + b.samples.length, 0).toLocaleString()} to sync` : ""}</span>
        <button class="btn ghost small" id="btnDisconnect">Disconnect</button></div>` : ""}
      </div></div>
      ${!live && queue().length ? `<p class="small muted">${queue().reduce((a, b) => a + b.samples.length, 0).toLocaleString()} samples waiting to sync.</p>` : ""}`;
    $("#btnConnect")?.addEventListener("click", () => connect(false));
    $("#btnConnectAll")?.addEventListener("click", () => connect(true));
    $("#btnDisconnect")?.addEventListener("click", disconnect);
    if (live) { updateDash(); fitTiles(); }
  }
  // When the screen is short, switch tiles to one line each (label left, value right) so every
  // reading still fits without scrolling.
  function fitTiles() {
    const g = $(".dash.fit .tiles");
    if (!g) return;
    g.classList.remove("compact");
    const cols = getComputedStyle(g).gridTemplateColumns.split(" ").length || 3;
    const rows = Math.ceil(g.children.length / cols);
    const rowH = (g.clientHeight - (rows - 1) * 6) / rows;
    g.classList.toggle("compact", rowH < 50);
  }
  addEventListener("resize", () => requestAnimationFrame(fitTiles));
  function pidFor(key) {
    if (key === "afr") key = "lambda"; // worked out from lambda
    return Object.entries(OBD.PIDS).some(([pid, d]) => d[0] === key && S.live.supported.includes(pid));
  }
  function updateDash() {
    const v = S.live.v;
    const sp = $("#dSpeed");
    if (!sp) return;
    sp.textContent = v.speed != null ? Math.round(v.speed) : "0";
    $("#dRpm").textContent = v.rpm != null ? `${Math.round(v.rpm).toLocaleString()} rpm` : "— rpm";
    const tv = $("#tachVal");
    const pct = Math.max(0, Math.min(100, ((v.rpm || 0) / RPM_MAX) * 100));
    tv.setAttribute("stroke-dasharray", `${pct.toFixed(2)} 1000`);
    tv.setAttribute("visibility", pct < 0.5 ? "hidden" : "visible");
    tv.style.stroke = (v.rpm || 0) >= REDLINE ? "var(--red)" : "";
    if (v.boost != null) {
      $("#dBoost").textContent = v.boost >= 0 ? `${v.boost.toFixed(1)} psi` : `${(v.boost * 2.036).toFixed(1)} inHg`;
      $("#dBoostBar").style.width = Math.max(0, Math.min(100, (v.boost / 22) * 100)) + "%";
    } else if (S.live.state === "live" && S.live.supported.length && !pidFor("map")) {
      $("#dBoost").textContent = "car doesn't report it";
    }
    for (const [k, , , d, warn] of TILES) {
      const el = $("#t_" + k);
      if (!el || v[k] == null) continue;
      $("span", el).textContent = fix(v[k], d);
      el.className = "tile " + (warn ? warn(v[k]) : "");
    }
    renderMisfires();
    updateRec();
  }
  // Red dot only while samples are really landing; grey + "Paused" when they've stopped.
  function updateRec() {
    const rec = $("#dRec");
    if (!rec) return;
    const on = Date.now() - lastSample < 3000;
    rec.classList.toggle("on", on);
    $("#dRecTxt").textContent = on ? "Recording" : "Paused";
  }
  setInterval(updateRec, 1000);
  // Misfires live in one tile so the dash fits on one screen: total this drive, per-cylinder below.
  function renderMisfires() {
    const el = $("#t_misfire");
    if (!el) return;
    const m = S.live.misfires;
    if (S.live.misfireOk === false) { el.remove(); return; }
    if (!m) return;
    const total = m.reduce((a, c) => a + (c.current || 0), 0);
    $("span", el).textContent = total;
    el.className = "tile " + (total ? "hot" : "");
    $(".sub", el).innerHTML = m.map((c) => `<i class="${c.current ? "hot" : ""}">${c.cyl}·${c.current ?? "—"}</i>`).join(" ");
    el.title = "This drive, per cylinder. Rolling average: " + m.map((c) => `cyl ${c.cyl} ${c.average ?? "—"}`).join(", ");
  }

  // ------------------------------------------------------------ LINK
  async function loadLink() {
    try { S.link = await api("link"); } catch (e) { if (e.message !== "Login required") toast(e.message, true); }
  }
  function renderLink() {
    const L = S.link;
    if (!L) { $("#view").innerHTML = '<p class="muted">Loading…</p>'; loadLink().then(() => S.tab === "link" && renderLink()); return; }
    const snap = L.snapshot || {};
    const live = S.live.state === "live";
    const v = S.live.v;
    const fuel = live && v.fuel != null ? v.fuel : snap.fuel;
    const volt = live && v.voltage != null ? v.voltage : snap.voltage;
    const mil = live && v.mil != null ? v.mil : snap.mil;
    const codes = snap.codes || [];
    const pending = snap.pending || [];
    const oil = L.oil_life || {};
    const oilC = oil.percent == null ? "var(--faint)" : oil.percent <= 15 ? "var(--red)" : oil.percent <= 30 ? "var(--amber)" : "var(--green)";
    const rems = (L.reminders || []).map((r) => {
      const chip = { overdue: '<span class="chip red">Overdue</span>', soon: '<span class="chip amber">Soon</span>', ok: '<span class="chip green">OK</span>' }[r.status] || '<span class="chip">Not logged</span>';
      const due = [];
      if (r.miles_left != null) due.push(r.miles_left >= 0 ? `${int(r.miles_left)} mi left` : `${int(-r.miles_left)} mi over`);
      if (r.days_left != null) due.push(r.days_left >= 0 ? `${r.days_left} days left` : `${-r.days_left} days over`);
      return `<div class="rem"><div class="t"><b>${esc(r.category)}</b><span class="small muted">${r.last_date ? "Last " + fmtDate(r.last_date) + (r.last_odometer != null ? " · " + int(r.last_odometer) + " mi" : "") : "Every " + [r.miles ? int(r.miles) + " mi" : "", r.months ? r.months + " mo" : ""].filter(Boolean).join(" / ")}${due.length ? " · " + due.join(", ") : ""}</span></div>${chip}</div>`;
    }).join("");
    $("#view").innerHTML = `
      <div class="row spread"><h2 style="margin:4px 2px 10px">${live ? "Live from the car" : "Last known"}</h2>
        <button class="btn ghost small" id="lkRefresh" style="min-height:34px;padding:6px 10px">${ICON.refresh}</button></div>
      <div class="grid g2">
        <div class="card"><div class="small muted">Fuel</div><div class="big num">${fuel == null ? "—" : Math.round(fuel)}<small>%</small></div>
          <div class="bar ${fuel != null && fuel < 15 ? "red" : ""}" style="margin-top:10px"><b style="width:${fuel || 0}%"></b></div></div>
        <div class="card"><div class="small muted">Odometer</div><div class="big num">${int(L.odometer)}<small>mi</small></div>
          <div class="small faint" style="margin-top:6px">${{ car: "From the car", log: "From your log", manual: "Set by you" }[L.odometer_source] || "Set it in Setup"}</div></div>
      </div>
      <div class="card row" style="margin-top:10px;gap:16px">
        <div class="ring" style="--p:${oil.percent || 0};--c:${oilC}"><span class="num">${oil.percent == null ? "—" : oil.percent + "%"}</span></div>
        <div style="flex:1;min-width:0"><b>Oil life (estimate)</b><div class="small muted">${esc(oil.basis || "")}</div>
          <div class="small faint">Based on your log. The car's Maintenance Minder has the final say.</div>
          <button class="btn small" id="lkOil" style="margin-top:8px;min-height:36px;padding:6px 12px">${ICON.plus} Log oil change</button></div>
      </div>
      <div class="card" style="margin-top:10px">
        <div class="row"><div class="lamp ${mil ? "on" : ""}">${ICON.engine}</div>
          <div style="flex:1"><b>${mil ? "Check engine light is ON" : mil === false ? "No check engine light" : "Check engine: unknown"}</b>
          <div class="small muted">${codes.length ? codes.length + " stored code" + (codes.length > 1 ? "s" : "") : "No stored codes"}${pending.length ? ` · ${pending.length} pending` : ""}${L.last_dtc ? " · checked " + ago(L.last_dtc.ts) : ""}</div></div></div>
        ${codes.length || pending.length ? `<div class="codes">${codes.map((c) => `<span class="code">${esc(c)}</span>`).join("")}${pending.map((c) => `<span class="code" style="opacity:.6" title="pending">${esc(c)}*</span>`).join("")}</div>` : ""}
        ${live ? `<div class="grid g2" style="margin-top:12px"><button class="btn" id="lkRead">Read codes</button><button class="btn danger" id="lkClear">Clear codes</button></div>`
          : '<div class="small faint" style="margin-top:10px">Connect on the Dash tab to read or clear codes.</div>'}
      </div>
      <div class="grid g2" style="margin-top:10px">
        <div class="tile"><div class="k">Battery</div><div class="v num">${fix(volt, 1)}<small>V</small></div></div>
        <div class="tile"><div class="k">Coolant</div><div class="v num">${fix(live && v.coolant != null ? v.coolant : snap.coolant, 0)}<small>°F</small></div></div>
      </div>
      <h2>Service</h2>
      <div class="card">${rems || '<span class="muted small">Add reminders in Setup.</span>'}</div>
      <p class="small faint" style="margin-top:12px">${snap.updated_at ? `Car data updated ${ago(snap.updated_at)}${snap.source ? " from " + esc(snap.source) : ""}.` : "No car data yet. Connect once on the Dash tab."} ${L.records} log entries · ${money(L.spent_total)} spent.</p>`;
    $("#lkRefresh").onclick = async () => { await loadLink(); renderLink(); toast("Updated"); };
    $("#lkOil").onclick = () => recordForm({ category: "Oil change", title: "Oil + filter change" });
    $("#lkRead")?.addEventListener("click", readCodes);
    $("#lkClear")?.addEventListener("click", clearCodes);
  }

  async function readCodes() {
    try {
      toast("Reading codes…");
      const r = await elm.readCodes();
      await api("dtc", { method: "POST", body: { action: "read", codes: r.codes, pending: r.pending, mil: r.mil, odometer: S.link?.odometer, source: deviceName() } });
      await loadLink();
      renderLink();
      toast(r.codes.length ? `${r.codes.length} code(s) found` : "No stored codes");
    } catch (e) { toast(e.message, true); }
  }
  async function clearCodes() {
    const ok = await confirmSheet({
      title: "Clear trouble codes?", ok: "Clear codes", danger: true,
      body: `<div class="note warn"><b>Engine off, ignition ON</b> before you do this.</div>
        <p class="small muted">This wipes stored codes, freeze-frame data and the <b>readiness monitors</b>. NJ inspection checks those monitors, so the car can fail inspection until it's done enough mixed driving to set them again (often several days).</p>
        <p class="small muted">If the problem is still there, the light comes back. Codes are saved to your history first.</p>`,
    });
    if (!ok) return;
    try {
      const before = await elm.readCodes().catch(() => null);
      if (before) await api("dtc", { method: "POST", body: { action: "read", codes: before.codes, pending: before.pending, mil: before.mil, odometer: S.link?.odometer, source: deviceName() } });
      await elm.clearCodes();
      await api("dtc", { method: "POST", body: { action: "cleared", odometer: S.link?.odometer, source: deviceName() } });
      await loadLink();
      renderLink();
      toast("Codes cleared");
    } catch (e) { toast(e.message, true); }
  }

  // ------------------------------------------------------------ LOG
  async function loadRecords() {
    const qs = new URLSearchParams();
    if (S.q) qs.set("q", S.q);
    if (S.cat) qs.set("category", S.cat);
    S.records = await api("records?" + qs);
  }
  function renderLog() {
    const cats = S.status?.categories || [];
    const total = S.records.reduce((a, r) => a + (r.cost_total || 0), 0);
    const list = S.records.map((r) => `
      <button class="card rec" data-id="${r.id}">
        <div class="row spread"><span class="chip ${r.category === "Upgrade / Mod" ? "red" : ""}">${esc(r.category)}</span><span class="small muted">${fmtDate(r.date)}</span></div>
        <div class="t">${esc(r.title)}</div>
        <div class="meta">${r.odometer != null ? `<span class="num">${int(r.odometer)} mi</span>` : ""}${r.cost_total ? `<span class="num">${money(r.cost_total)}</span>` : ""}${r.diy ? "<span>DIY</span>" : r.shop ? `<span>${esc(r.shop)}</span>` : ""}${r.receipts.length ? `<span>📎 ${r.receipts.length}</span>` : ""}</div>
      </button>`).join("");
    $("#view").innerHTML = `
      <div class="grid g3" style="margin-bottom:12px">
        <div class="card stat"><div class="k">Entries</div><div class="v num">${S.records.length}</div></div>
        <div class="card stat"><div class="k">${S.q || S.cat ? "Shown" : "Spent"}</div><div class="v num">${money(total).replace(/\.\d\d$/, "")}</div></div>
        <div class="card stat"><div class="k">Odometer</div><div class="v num">${int(S.link?.odometer)}</div></div>
      </div>
      <div class="toolbar">
        <input class="inp" id="lgQ" type="search" placeholder="Search the log…" value="${esc(S.q)}" enterkeyhint="search">
        <select class="inp" id="lgCat"><option value="">All</option>${cats.map((c) => `<option ${c === S.cat ? "selected" : ""}>${esc(c)}</option>`).join("")}</select>
      </div>
      <div class="grid g2" style="margin-bottom:14px">
        <a class="btn" href="/api/export.md?tzo=${tzo()}" download>${ICON.down} Full log (.md)</a>
        <a class="btn" href="/api/export.zip?tzo=${tzo()}" download>${ICON.down} .md + receipts (.zip)</a>
      </div>
      ${list || `<div class="empty"><b>${S.q || S.cat ? "Nothing matches" : "No records yet"}</b>${S.q || S.cat ? "Try a different search." : "Tap + to log your first service. Snap the receipt while you're at it."}</div>`}
      <div style="height:70px"></div>
      <button class="fab" id="lgAdd" aria-label="Add record">+</button>`;
    let t;
    $("#lgQ").addEventListener("input", (e) => {
      clearTimeout(t);
      t = setTimeout(async () => { S.q = e.target.value.trim(); await loadRecords(); renderLogKeepFocus(); }, 250);
    });
    $("#lgCat").addEventListener("change", async (e) => { S.cat = e.target.value; await loadRecords(); renderLog(); });
    $("#lgAdd").onclick = () => recordForm();
    $$(".rec").forEach((b) => (b.onclick = () => recordDetail(+b.dataset.id)));
  }
  function renderLogKeepFocus() {
    const pos = $("#lgQ")?.selectionStart;
    renderLog();
    const q = $("#lgQ");
    q.focus();
    if (pos != null) q.setSelectionRange(pos, pos);
  }

  function recordDetail(id) {
    const r = S.records.find((x) => x.id === id);
    if (!r) return;
    const costs = [r.cost_parts ? `parts ${money(r.cost_parts)}` : "", r.cost_labor ? `labor ${money(r.cost_labor)}` : ""].filter(Boolean).join(" · ");
    openSheet(`
      <div class="row spread"><span class="chip">${esc(r.category)}</span><span class="small muted">${fmtDate(r.date)}</span></div>
      <h3 style="margin-top:10px">${esc(r.title)}</h3>
      <dl class="kv">
        ${r.odometer != null ? `<dt>Odometer</dt><dd class="num">${int(r.odometer)} mi</dd>` : ""}
        <dt>Cost</dt><dd class="num">${money(r.cost_total)}${costs ? ` <span class="muted small">(${costs})</span>` : ""}</dd>
        ${r.diy || r.shop ? `<dt>Done by</dt><dd>${r.diy ? "DIY" : ""}${r.diy && r.shop ? " · " : ""}${esc(r.shop)}</dd>` : ""}
        ${r.parts ? `<dt>Parts</dt><dd>${esc(r.parts)}</dd>` : ""}
      </dl>
      ${r.notes ? `<div class="quote" style="margin-top:14px">${esc(r.notes)}</div>` : ""}
      <h2>Receipts</h2>
      <div class="thumbs" id="rcList">${r.receipts.map((rc) => receiptThumb(rc)).join("")}
        <label class="thumb" style="cursor:pointer">${ICON.cam}<span>Add</span><input type="file" id="rcAdd" accept="image/*,application/pdf" multiple hidden></label></div>
      <div class="progress hide" id="rcProg"><b></b></div>
      <div class="actions"><button class="btn danger" id="rdDel">Delete</button><button class="btn primary" id="rdEdit">Edit</button></div>`, (el) => {
      $("#rdEdit", el).onclick = () => recordForm(r);
      $("#rdDel", el).onclick = async () => {
        const ok = await confirmSheet({ title: "Delete this record?", body: `<p class="muted">“${esc(r.title)}” and its ${r.receipts.length} receipt(s) will be gone for good. Export the log first if you want a copy.</p>`, ok: "Delete", danger: true });
        if (!ok) return recordDetail(id);
        await api("records/" + id, { method: "DELETE" });
        await refreshLog();
        toast("Deleted");
      };
      $("#rcAdd", el).onchange = async (e) => {
        await uploadReceipts(id, [...e.target.files], $("#rcProg", el));
        await refreshLog();
        recordDetail(id);
      };
      wireThumbs(el, id);
    });
  }
  function receiptThumb(rc) {
    const url = `/api/receipts/${rc.id}/${encodeURIComponent(rc.filename)}`;
    const img = rc.mime.startsWith("image/") ? `<img src="${url}" alt="" loading="lazy" onerror="this.remove()">` : "";
    return `<a class="thumb" href="${url}" target="_blank" rel="noopener">${img}<span>${esc(rc.filename)}</span>
      <button class="x" data-rc="${rc.id}" aria-label="Remove receipt">×</button></a>`;
  }
  function wireThumbs(el, recId) {
    $$(".x[data-rc]", el).forEach((b) => (b.onclick = async (e) => {
      e.preventDefault();
      e.stopPropagation();
      const ok = await confirmSheet({ title: "Remove this receipt?", body: '<p class="muted">The file is deleted from the server.</p>', ok: "Remove", danger: true });
      if (ok) { await api("receipts/" + b.dataset.rc, { method: "DELETE" }); await refreshLog(); toast("Receipt removed"); }
      recordDetail(recId);
    }));
  }

  // Phone photos: shrink big ones and turn HEIC into JPEG so every browser can show them.
  async function prepUpload(file) {
    const isImg = /^image\//.test(file.type) || /\.(heic|heif)$/i.test(file.name);
    const heic = /heic|heif/i.test(file.type) || /\.(heic|heif)$/i.test(file.name);
    if (!isImg || file.type === "image/gif" || (!heic && file.size < 2.5e6)) return { blob: file, name: file.name };
    try {
      const bmp = await createImageBitmap(file);
      const k = Math.min(1, 2400 / Math.max(bmp.width, bmp.height));
      const c = document.createElement("canvas");
      c.width = Math.round(bmp.width * k);
      c.height = Math.round(bmp.height * k);
      c.getContext("2d").drawImage(bmp, 0, 0, c.width, c.height);
      const blob = await new Promise((res) => c.toBlob(res, "image/jpeg", 0.85));
      if (!blob) throw new Error("encode failed");
      return { blob, name: file.name.replace(/\.[^.]+$/, "") + ".jpg" };
    } catch (_) {
      return { blob: file, name: file.name };
    }
  }
  async function uploadReceipts(recId, files, prog) {
    if (!files.length) return;
    prog && prog.classList.remove("hide");
    let done = 0, failed = 0;
    for (const f of files) {
      try {
        const { blob, name } = await prepUpload(f);
        await api(`records/${recId}/receipts?filename=${encodeURIComponent(name)}`, { method: "POST", body: blob, type: blob.type || "application/octet-stream" });
      } catch (e) {
        failed++;
        toast(`${f.name}: ${e.message}`, true);
      }
      done++;
      if (prog) $("b", prog).style.width = (done / files.length) * 100 + "%";
    }
    if (!failed) toast(files.length === 1 ? "Receipt saved" : `${files.length} receipts saved`);
  }

  function recordForm(r = {}) {
    const cats = S.status?.categories || [];
    const editing = !!r.id;
    const odo = r.odometer ?? (editing ? "" : S.link?.odometer ?? "");
    openSheet(`<h3>${editing ? "Edit record" : "New record"}</h3>
      <form id="rf" autocomplete="off">
        <div class="grid g2">
          <label class="f">Date<input type="date" name="date" required value="${esc(r.date || today())}"></label>
          <label class="f">Odometer (mi)<input name="odometer" inputmode="numeric" pattern="[0-9,]*" value="${esc(odo)}" placeholder="32,415"></label>
        </div>
        <label class="f">Category<select name="category">${cats.map((c) => `<option ${c === (r.category || "Oil change") ? "selected" : ""}>${esc(c)}</option>`).join("")}</select></label>
        <label class="f">What was done<input name="title" required maxlength="200" value="${esc(r.title || "")}" placeholder="Oil + filter, 0W-20 full synthetic"></label>
        <label class="f">Parts / part numbers<input name="parts" value="${esc(r.parts || "")}" placeholder="Honda 15400-PLM-A02, 4.4 qt 0W-20"></label>
        <label class="check"><input type="checkbox" name="diy" ${r.diy ? "checked" : ""}> I did it myself</label>
        <label class="f">Shop<input name="shop" value="${esc(r.shop || "")}" placeholder="Dealer, shop name…"></label>
        <div class="grid g3">
          <label class="f">Parts $<input name="cost_parts" inputmode="decimal" value="${r.cost_parts || ""}"></label>
          <label class="f">Labor $<input name="cost_labor" inputmode="decimal" value="${r.cost_labor || ""}"></label>
          <label class="f">Total $<input name="cost_total" inputmode="decimal" value="${r.cost_total || ""}" placeholder="auto"></label>
        </div>
        <label class="f">Notes<textarea name="notes" placeholder="Torque specs, what you noticed, next time…">${esc(r.notes || "")}</textarea></label>
        ${editing ? "" : `<label class="f">Receipts<input type="file" name="files" accept="image/*,application/pdf" multiple></label>`}
        <div class="progress hide" id="rfProg"><b></b></div>
        <div class="actions"><button type="button" class="btn ghost" id="rfCancel">Cancel</button><button class="btn primary" id="rfSave">${editing ? "Save" : "Add to log"}</button></div>
      </form>`, (el) => {
      const f = $("#rf", el);
      const total = f.cost_total;
      const auto = () => { if (!total.dataset.touched) { const s = (+f.cost_parts.value || 0) + (+f.cost_labor.value || 0); total.value = s ? s.toFixed(2) : ""; } };
      f.cost_parts.oninput = f.cost_labor.oninput = auto;
      total.oninput = () => (total.dataset.touched = total.value ? "1" : "");
      $("#rfCancel", el).onclick = () => (editing ? recordDetail(r.id) : closeSheet());
      f.onsubmit = async (e) => {
        e.preventDefault();
        const btn = $("#rfSave", el);
        btn.disabled = true;
        const fd = new FormData(f);
        const body = Object.fromEntries([...fd.entries()].filter(([k]) => k !== "files"));
        body.diy = f.diy.checked;
        body.odometer = String(body.odometer || "").replace(/,/g, "") || null;
        try {
          const saved = await api(editing ? "records/" + r.id : "records", { method: editing ? "PUT" : "POST", body });
          const files = f.files ? [...f.files.files] : [];
          if (files.length) await uploadReceipts(saved.id, files, $("#rfProg", el));
          await refreshLog();
          if (editing) recordDetail(saved.id);
          else { closeSheet(); toast("Logged"); }
        } catch (err) {
          toast(err.message, true);
          btn.disabled = false;
        }
      };
    });
  }
  async function refreshLog() {
    await Promise.all([loadRecords(), loadLink()]);
    if (S.tab === "log") renderLog();
    else if (S.tab === "link") renderLink();
  }

  // ------------------------------------------------------------ TRIPS
  async function renderTrips() {
    try { S.trips = await api("trips"); } catch (e) { return; }
    if (S.tab !== "trips") return;
    const q = queue();
    const waiting = q.reduce((a, b) => a + b.samples.length, 0);
    const dur = (t) => {
      if (!t.ended) return t === S.trips[0] && trip ? "in progress" : "";
      const m = Math.round((new Date(t.ended) - new Date(t.started)) / 60000);
      return m >= 60 ? `${Math.floor(m / 60)} h ${m % 60} min` : `${m} min`;
    };
    $("#view").innerHTML = `
      ${waiting ? `<div class="note row spread" style="margin-bottom:12px"><span>${waiting.toLocaleString()} samples on this device waiting to sync</span><button class="btn small" id="tpSync">Sync now</button></div>` : ""}
      ${S.trips.length ? "" : '<div class="empty"><b>No trips yet</b>Connect the adapter on the Dash tab and drive. Trips save here automatically.</div>'}
      ${S.trips.map((t) => `<div class="card" style="margin-bottom:8px" data-trip="${t.id}">
        <div class="row spread"><b>${new Date(t.started).toLocaleString(undefined, { weekday: "short", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" })}</b><span class="small muted">${esc(dur(t))}</span></div>
        <div class="meta row small muted" style="flex-wrap:wrap;gap:12px;margin-top:4px"><span class="num">${fix(t.distance_mi, 1)} mi</span><span class="num">top ${int(t.max_speed)} mph</span><span class="num">${int(t.max_rpm)} rpm</span>${t.max_boost ? `<span class="num">${fix(t.max_boost, 1)} psi</span>` : ""}<span>${esc(t.source)}</span></div>
        <canvas class="chart hide"></canvas>
        <div class="row" style="margin-top:10px;gap:8px"><button class="btn small" data-a="chart">Chart</button><a class="btn small" href="/api/trips/${t.id}/csv" download>CSV</a><span style="flex:1"></span><button class="btn ghost small" data-a="del">Delete</button></div>
      </div>`).join("")}`;
    $("#tpSync")?.addEventListener("click", async () => { await syncQueue(); renderTrips(); });
    $$("[data-trip]").forEach((card) => card.addEventListener("click", async (e) => {
      const a = e.target.closest("[data-a]")?.dataset.a;
      const id = card.dataset.trip;
      if (a === "del") {
        if (await confirmSheet({ title: "Delete this trip?", body: '<p class="muted">Its samples are removed from the server.</p>', ok: "Delete", danger: true })) {
          await api("trips/" + id, { method: "DELETE" });
          renderTrips();
        }
      } else if (a === "chart") {
        const cv = $("canvas", card);
        if (!cv.classList.contains("hide")) return cv.classList.add("hide");
        cv.classList.remove("hide");
        drawTrip(cv, await api("trips/" + id));
      }
    }));
  }
  function drawTrip(cv, samples) {
    const dpr = devicePixelRatio || 1;
    const w = cv.clientWidth, h = cv.clientHeight;
    cv.width = w * dpr;
    cv.height = h * dpr;
    const g = cv.getContext("2d");
    g.scale(dpr, dpr);
    if (samples.length < 2) { g.fillStyle = "#888"; g.fillText("Not enough data", 8, 20); return; }
    const t0 = samples[0].ts, t1 = samples[samples.length - 1].ts || t0 + 1;
    const css = getComputedStyle(document.documentElement);
    const line = (key, max, color) => {
      g.beginPath();
      g.strokeStyle = color;
      g.lineWidth = 1.6;
      let started = false;
      for (const s of samples) {
        if (s[key] == null) continue;
        const x = ((s.ts - t0) / (t1 - t0)) * w, y = h - 6 - (Math.min(s[key], max) / max) * (h - 12);
        started && !s.gap ? g.lineTo(x, y) : g.moveTo(x, y); // break the line where the log has a hole
        started = true;
      }
      g.stroke();
    };
    line("rpm", 8000, css.getPropertyValue("--red").trim());
    line("speed", Math.max(80, ...samples.map((s) => s.speed || 0)), css.getPropertyValue("--text").trim());
    g.font = "11px sans-serif";
    g.fillStyle = css.getPropertyValue("--dim").trim();
    g.fillText("speed", 6, 12);
    g.fillStyle = css.getPropertyValue("--red").trim();
    g.fillText("rpm", 46, 12);
  }

  // ------------------------------------------------------------ SETUP
  async function renderSettings() {
    try { S.settings = await api("settings"); } catch (e) { return; }
    if (S.tab !== "settings") return;
    const st = S.settings, v = st.vehicle;
    const theme = LS.get("theme", "dark");
    const remRows = (st.reminders || []).map((r, i) => remRow(r, i)).join("");
    $("#view").innerHTML = `
      <h2>Car</h2>
      <form class="card" id="sf">
        <div class="grid g3"><label class="f">Year<input name="year" inputmode="numeric" value="${esc(v.year || "")}"></label>
          <label class="f">Make<input name="make" value="${esc(v.make)}"></label><label class="f">Model<input name="model" value="${esc(v.model)}"></label></div>
        <div class="grid g2"><label class="f">Trim<input name="trim" value="${esc(v.trim)}"></label><label class="f">Nickname<input name="nickname" value="${esc(v.nickname)}"></label></div>
        <label class="f">VIN<input name="vin" value="${esc(v.vin)}" maxlength="17" autocapitalize="characters" spellcheck="false"></label>
        <label class="f">Current odometer (mi)<input name="odometer_manual" inputmode="numeric" value="${esc(st.odometer_manual ?? "")}" placeholder="Used when the car doesn't report it"></label>
        <h2>Oil life estimate</h2>
        <div class="grid g2"><label class="f">Every (miles)<input name="oil_interval_miles" inputmode="numeric" value="${esc(st.oil_interval_miles ?? "")}"></label>
          <label class="f">or every (months)<input name="oil_interval_months" inputmode="numeric" value="${esc(st.oil_interval_months ?? "")}"></label></div>
        <h2>Service reminders</h2>
        <p class="small muted" style="margin-top:-4px">Starting points. Set them to what your Maintenance Minder and your driving call for. 0 = don't track.</p>
        <div id="remRows">${remRows}</div>
        <button type="button" class="btn ghost small" id="remAdd">${ICON.plus} Add reminder</button>
        <div style="margin-top:14px"><button class="btn primary block">Save</button></div>
      </form>
      <h2>Look</h2>
      <div class="card grid g3">${["dark", "light", "auto"].map((t) => `<button class="btn ${t === theme ? "primary" : ""}" data-theme="${t}">${t[0].toUpperCase() + t.slice(1)}</button>`).join("")}</div>
      <h2>Connection</h2>
      <div class="card stack small">
        <div class="row spread"><span>This page over HTTPS</span>${isSecureContext ? '<span class="chip green">Yes</span>' : '<span class="chip amber">No</span>'}</div>
        <div class="row spread"><span>Bluetooth in this browser</span>${elm ? '<span class="chip green">Yes</span>' : '<span class="chip">No</span>'}</div>
        <div class="note">Live data needs <b>both</b>. On iPhone use the <b>Bluefy</b> browser; on a laptop use Chrome or Edge. For HTTPS, use the Tailscale address (see the README). The Log, Link and Trips tabs work anywhere.</div>
      </div>
      <h2>Data</h2>
      <div class="card grid g2">
        <a class="btn" href="/api/export.md?tzo=${tzo()}" download>${ICON.down} Log (.md)</a>
        <a class="btn" href="/api/export.zip?tzo=${tzo()}" download>${ICON.down} Log + receipts</a>
      </div>
      ${S.status?.auth ? '<div style="margin-top:14px"><button class="btn ghost block" id="logout">Log out</button></div>' : ""}
      <p class="small faint" style="text-align:center;margin-top:18px">0BIDII ${esc(S.status?.version || "")} · hosted on your server</p>`;
    const remAddRow = () => {
      const rows = $("#remRows");
      rows.insertAdjacentHTML("beforeend", remRow({ category: "", miles: 0, months: 0 }, rows.children.length));
    };
    $("#remAdd").onclick = remAddRow;
    $("#remRows").addEventListener("click", (e) => { if (e.target.closest("[data-rm]")) e.target.closest(".rem-row").remove(); });
    // button[...] only: <html data-theme> matches a bare [data-theme], which turned every tap on
    // this page into a theme change + full redraw and made the fields impossible to type into.
    $$("button[data-theme]").forEach((b) => (b.onclick = () => { LS.set("theme", b.dataset.theme); applyTheme(); renderSettings(); }));
    $("#logout")?.addEventListener("click", async () => { await api("logout", { method: "POST" }); location.reload(); });
    $("#sf").onsubmit = async (e) => {
      e.preventDefault();
      const f = e.target;
      const reminders = $$(".rem-row").map((row) => ({
        category: $("[name=rc]", row).value.trim(), miles: +$("[name=rmi]", row).value || 0, months: +$("[name=rmo]", row).value || 0,
      })).filter((r) => r.category);
      try {
        S.settings = await api("settings", { method: "PUT", body: {
          vehicle: { year: f.year.value, make: f.make.value, model: f.model.value, trim: f.trim.value, nickname: f.nickname.value, vin: f.vin.value.toUpperCase() },
          odometer_manual: f.odometer_manual.value.replace(/,/g, "") || null,
          oil_interval_miles: f.oil_interval_miles.value, oil_interval_months: f.oil_interval_months.value, reminders,
        } });
        setCarName();
        await loadLink();
        toast("Saved");
      } catch (err) { toast(err.message, true); }
    };
  }
  function remRow(r) {
    const cats = S.status?.categories || [];
    return `<div class="rem-row grid" style="grid-template-columns:1fr 1fr 48px;gap:8px;align-items:end;margin-bottom:14px">
      <label class="f" style="margin:0;grid-column:1/-1">Item<input name="rc" list="catList" value="${esc(r.category)}"></label>
      <label class="f" style="margin:0">Miles<input name="rmi" inputmode="numeric" value="${r.miles || ""}"></label>
      <label class="f" style="margin:0">Months<input name="rmo" inputmode="numeric" value="${r.months || ""}"></label>
      <button type="button" class="btn ghost" data-rm aria-label="Remove">×</button>
      <datalist id="catList">${cats.map((c) => `<option value="${esc(c)}">`).join("")}</datalist></div>`;
  }
  function setCarName() {
    const v = S.settings?.vehicle || S.link?.vehicle;
    if (!v) return;
    $("#carName").textContent = v.nickname || [v.year, v.model, v.trim].filter(Boolean).join(" ");
  }

  // ------------------------------------------------------------ LOGIN
  function renderLogin() {
    $("#tabs").classList.add("hide");
    $("#view").innerHTML = `<form class="login" id="lf"><img src="/icons/logo-mark.svg" alt="0BIDII">
      <label class="f" style="text-align:left">Password<input type="password" name="pw" autocomplete="current-password" autofocus></label>
      <button class="btn primary block">Unlock</button></form>`;
    $("#lf").onsubmit = async (e) => {
      e.preventDefault();
      try {
        await api("login", { method: "POST", body: { password: e.target.pw.value } });
        location.reload();
      } catch (err) { toast(err.message, true); }
    };
  }

  // ------------------------------------------------------------ router
  const RENDER = { dash: renderDash, link: renderLink, log: renderLog, trips: renderTrips, settings: renderSettings };
  async function show(tab) {
    if (!RENDER[tab]) tab = "dash";
    if (!$("#sheetWrap").hidden) closeSheet();
    S.tab = tab;
    document.body.classList.toggle("on-dash", tab === "dash");
    $$("#tabs button").forEach((b) => b.classList.toggle("on", b.dataset.tab === tab));
    if (tab === "log") { try { await Promise.all([loadRecords(), S.link ? null : loadLink()]); } catch (_) { return; } }
    if (tab === "link") await loadLink();
    if (S.tab !== tab) return; // a newer tap won while we were loading
    RENDER[tab]();
    scrollTo(0, 0);
  }
  $("#tabs").addEventListener("click", (e) => {
    const b = e.target.closest("[data-tab]");
    if (b) location.hash = b.dataset.tab;
  });
  addEventListener("hashchange", () => show(location.hash.slice(1)));
  $("#linkPill").onclick = () => (location.hash = "dash");

  // ------------------------------------------------------------ boot
  // Header height as a CSS variable, so the dash can size itself to exactly one screen.
  const setTopH = () => document.documentElement.style.setProperty("--top-h", $(".top").offsetHeight + "px");
  addEventListener("resize", setTopH);
  addEventListener("orientationchange", () => setTimeout(setTopH, 300));

  async function boot() {
    applyTheme();
    setTopH();
    try {
      S.status = await api("status");
    } catch (e) {
      $("#view").innerHTML = `<div class="empty"><b>Can't reach XNAS2</b>You're offline or away from home without Tailscale. The live dash still works and saves trips here until the server is back.</div>`;
      S.status = { categories: [] };
      if (elm) { S.tab = "dash"; renderDash(); }
      return;
    }
    if (S.status.auth && !S.status.authed) return renderLogin();
    await loadLink();
    setCarName();
    show(location.hash.slice(1) || "dash");
    syncQueue();
    if ("serviceWorker" in navigator && isSecureContext) navigator.serviceWorker.register("/sw.js").catch(() => {});
  }
  boot();
})();
