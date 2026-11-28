// node --test tests/test_obd.js
const test = require("node:test");
const assert = require("node:assert/strict");
const OBD = require("../web/obd.js");

test("decodes common PIDs (headers off, spaces off)", () => {
  assert.equal(OBD.decodePid("410C1AF8\r\r>", "0C"), 1726);
  assert.equal(Math.round(OBD.decodePid("410D64\r", "0D")), 62); // 100 km/h
  assert.equal(OBD.decodePid("41057B\r", "05"), (0x7b - 40) * 9 / 5 + 32);
  assert.equal(Math.round(OBD.decodePid("412FA0", "2F")), 63);
  assert.equal(OBD.decodePid("4142 3A 98", "42"), 15);
  assert.equal(OBD.decodePid("NO DATA\r", "0C"), null);
  assert.equal(OBD.decodePid("SEARCHING...\r410C0FA0\r", "0C"), 1000);
});

test("picks first ECU when two answer", () => {
  assert.equal(OBD.decodePid("410C0FA0\r410C0FA4\r", "0C"), 1000);
});

test("monitor status gives MIL + count", () => {
  assert.deepEqual(OBD.decodePid("410182076504", "01"), { mil: true, dtc_count: 2 });
  assert.deepEqual(OBD.decodePid("410100076504", "01"), { mil: false, dtc_count: 0 });
});

test("supported PID bitmap", () => {
  const s = OBD.supportedFrom("4100BE3FA813", "00");
  for (const p of ["01", "03", "04", "05", "06", "07", "0B", "0C", "0D", "0E", "0F", "10", "11", "13", "15", "1C", "1F", "20"]) {
    assert.ok(s.includes(p), p);
  }
  assert.ok(!s.includes("02"));
});

test("DTCs: CAN single frame, none, multi-frame, legacy", () => {
  assert.deepEqual(OBD.parseDtcs("43010133\r", "03", true), ["P0133"]);
  assert.deepEqual(OBD.parseDtcs("4300\r", "03", true), []);
  assert.deepEqual(OBD.parseDtcs("00A\r0:43040133042001\r1:01C10300000000\r", "03", true), ["P0133", "P0420", "P0101", "U0103"]);
  assert.deepEqual(OBD.parseDtcs("43 01 33 04 20 00 00\r", "03", false), ["P0133", "P0420"]);
  assert.deepEqual(OBD.parseDtcs("470190040000\r", "07", true), ["B1004"]);
  assert.deepEqual(OBD.parseDtcs("NO DATA", "03", true), []);
});

test("odometer PID A6", () => {
  // 0x0004E200 = 320000 -> 32000.0 km -> ~19884 mi
  assert.equal(Math.round(OBD.decodePid("41A60004E200", "A6")), 19884);
});

test("BLE options use full 128-bit UUIDs only (Bluefy-safe)", async () => {
  let got;
  const prev = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  Object.defineProperty(globalThis, "navigator", { configurable: true, value: { bluetooth: { requestDevice: async (o) => { got = o; return { name: "VEEPEAK" }; } } } });
  const link = new OBD.ElmLink();
  for (const all of [false, true]) {
    await link.pick(all);
    const uuids = [...(got.optionalServices || []), ...((got.filters || []).flatMap((f) => f.services || []))];
    assert.ok(uuids.length > 0);
    for (const u of uuids) assert.match(u, /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/);
  }
  if (prev) Object.defineProperty(globalThis, "navigator", prev); else delete globalThis.navigator;
});

test("connect errors are never blank", () => {
  const d = OBD.describeBleError;
  assert.ok(d(undefined).raw.length > 0);
  assert.ok(d("").raw.length > 0);
  assert.equal(d("Bluetooth unauthorized").raw, "Bluetooth unauthorized");
  assert.match(d("Bluetooth unauthorized").hint, /Settings/);
  const ex = Object.assign(new Error(""), { name: "SecurityError" });
  assert.match(d(ex).raw, /SecurityError/);
  assert.equal(d(Object.assign(new Error("User cancelled the requestDevice() chooser."), { name: "NotFoundError" })).cancelled, true);
  const na = d(Object.assign(new Error("Bluetooth adapter not available."), { name: "NotFoundError" }));
  assert.equal(na.cancelled, false);
  assert.match(na.hint, /Bluefy/);
  assert.match(d(Object.assign(new Error("GATT Server is disconnected."), { name: "NetworkError" })).hint, /other OBD app/);
});

test("supported PIDs are the union of every module that answers", () => {
  // Transmission (few PIDs, no 0B/2F) answers before the engine ECU. Headers off, like the app.
  const tcm = "4100" + "88180000";   // 01 05 0C 0D
  const ecm = "4100" + "BE3FA813";   // engine: includes 0B (MAP)
  const s = OBD.supportedFrom(`${tcm}\r${ecm}\r\r>`, "00");
  assert.ok(s.includes("0B"), "MAP from the engine ECU must survive");
  assert.ok(s.includes("0C") && s.includes("0D"));
  const s2 = OBD.supportedFrom("4120 00 00 00 01\r4120 00 02 00 01\r", "20");
  assert.ok(s2.includes("2F"), "fuel level from the second module");
  assert.ok(s2.includes("40"));
});

test("lambda PIDs decode (wideband 34, narrow 24, commanded 44)", () => {
  assert.equal(Math.round(OBD.decodePid("4134 80 00 80 00", "34") * 1000) / 1000, 1);
  assert.equal(Math.round(OBD.decodePid("4124 66 66 00 00", "24") * 100) / 100, 0.8);
  assert.equal(Math.round(OBD.decodePid("4144 80 00", "44") * 1000) / 1000, 1);
});

test("mode 06 misfire counters per cylinder", () => {
  // Cyl 1: this drive 3, average 1. Multi-frame like the ELM prints it.
  const raw = "013\r0:46A20B240001\r1:0000FFFFA20C24\r2:00030000FFFF00\r>";
  const recs = OBD.mode06Records(raw, "A2");
  assert.equal(recs.length, 2);
  assert.deepEqual([recs[0].tid, recs[0].value, recs[1].tid, recs[1].value], [0x0b, 1, 0x0c, 3]);
  const m = OBD.misfiresFrom({ A2: recs, A3: OBD.mode06Records("46A30B2400000000FFFFA30C2400000000FFFF", "A3") });
  assert.deepEqual(m, [{ cyl: 1, current: 3, average: 1, unit: 0x24 }, { cyl: 2, current: 0, average: 0, unit: 0x24 }]);
  const sup = OBD.supportedFrom("46A0 7F 80 00 01", "A0", "46");
  assert.ok(["A2", "A3", "A4", "A5"].every((x) => sup.includes(x)));
});

test("Honda multi-sensor temps: ECT (67) and intake sensors (68)", () => {
  const ect = OBD.decodePid("4167 01 7B 00", "67");
  assert.equal(ect.ect, 181.4);          // 0x7B = 123 -> 83 C
  assert.equal(ect.ect2, null);           // sensor 2 not present
  const iat = OBD.decodePid("4168 03 3C 46 00 00 00 00", "68");
  assert.equal(iat.iat1, 68);             // 20 C
  assert.equal(iat.iat2, 86);             // 30 C
  assert.equal(iat.iat3, null);
  assert.equal(OBD.decodePid("413C 11 94", "3C"), 770); // 4500/10 - 40 = 410 C = 770 F
});

test("UDS 22 replies: data, refusal, busy", () => {
  assert.deepEqual(OBD.didBytes("62 26 14 5A 01\r>", "2614"), [0x5a, 0x01]);
  assert.equal(OBD.didBytes("7F 22 31\r>", "2614"), null);
  assert.equal(OBD.didBytes("7F 22 78\r>", "2614"), "pending");
  assert.deepEqual(OBD.didBytes("00A\r0:62F190314847\r1:46453145\r>", "F190"), [0x31, 0x48, 0x47, 0x46, 0x45, 0x31, 0x45]);
});

test("multi-PID reply: one module, single frame", () => {
  const v = OBD.decodeMulti("410C1AF80D3C0B1E\r", ["0C", "0D", "0B"]);
  assert.equal(v["0C"], 1726);
  assert.equal(Math.round(v["0D"]), 37); // 60 km/h
  assert.equal(v["0B"], 30);
});

test("multi-PID reply: multi-frame with padding, two modules", () => {
  // engine: 0C 0D 0B 11 04 (12 bytes, two frames, last one padded with zeros);
  // transmission answers only 0C and 0D, and must not override the engine's numbers.
  const raw = "00C\r0:410C1AF80D3C\r1:0B1E115A046600\r410C1AFC0D3D\r";
  const v = OBD.decodeMulti(raw, ["0C", "0D", "0B", "11", "04"]);
  assert.equal(v["0C"], 1726);
  assert.equal(v["0B"], 30);
  assert.equal(Math.round(v["11"]), 35);
  assert.equal(Math.round(v["04"]), 40);
  assert.equal(Object.keys(v).length, 5);
});

test("multi-PID reply: padding that looks like a PID is ignored", () => {
  // count says 5 bytes; the trailing "0C" in the padding must not be read as rpm
  assert.deepEqual(Object.keys(OBD.decodeMulti("005\r0:41113304660C\r1:00000000000000\r", ["11", "04", "0C"])).sort(), ["04", "11"]);
  assert.deepEqual(OBD.decodeMulti("NO DATA\r", ["0C"]), {});
});

test("readMany falls back to one PID at a time and survives a bad PID", async () => {
  const elm = new OBD.ElmLink();
  elm.connected = true;
  elm.multi = false;
  elm.cmd = async (t) => { if (t === "0111") throw new Error("Timeout"); return { "010C": "410C0FA0", "010D": "410D00" }[t] || "NO DATA"; };
  assert.deepEqual(await elm.readMany(["0C", "0D", "11"]), { "0C": 1000, "0D": 0 });
  elm.multi = true;
  const sent = [];
  elm.cmd = async (t) => { sent.push(t); return "410C0FA00D00"; };
  const v = await elm.readMany(["0C", "0D", "0B", "11", "04", "05", "0F"]);
  assert.deepEqual(sent, ["010C0D0B110405", "010F"]); // max 6 per request
  assert.equal(v["0C"], 1000);
});

test("multi-PID reply with a multi-sensor PID: real reply lengths keep the walk aligned", () => {
  // 0C (2 bytes), 67 (3 bytes on the wire), 0B (1 byte), 68 (7 bytes on the wire)
  // 18 bytes: 41 | 0C 0FA0 | 67 01 81 00 | 0B 1E | 68 03 3C 46 00 00 00 00
  const raw = "012\r0:410C0FA06701\r1:81000B1E68033C\r2:46000000000000\r";
  const v = OBD.decodeMulti(raw, ["0C", "67", "0B", "68"]);
  assert.equal(v["0C"], 1000);
  assert.equal(Math.round(v["67"].ect), 192); // 0x81 = 129 -> 89 C = 192 F
  assert.equal(v["67"].ect2, null);
  assert.equal(v["0B"], 30);
  assert.equal(v["68"].iat1, 68);
  assert.equal(v["68"].iat2, 86);
});

test("readMany puts long variable-format PIDs last in a multi request", async () => {
  const elm = new OBD.ElmLink();
  elm.connected = true; elm.multi = true;
  const sent = [];
  elm.cmd = async (t) => { sent.push(t); return ""; };
  await elm.readMany(["67", "0C", "68", "0D"]);
  assert.deepEqual(sent, ["010C0D6768"]);
});

test("mode 06 keeps the unit/scaling ID", () => {
  const recs = OBD.mode06Records("46A20B2400010000FFFFA20C2400030000FFFF", "A2");
  const m = OBD.misfiresFrom({ A2: recs });
  assert.deepEqual(m, [{ cyl: 1, current: 3, average: 1, unit: 0x24 }]);
});

const cyls = (counts, unit = 0x24) => counts.map((n, i) => ({ cyl: i + 1, current: n, average: 0, unit }));

test("misfire rate per 1,000 revs and levels", () => {
  // healthy 37-minute drive: a few sporadic misfires over ~66k revs stay neutral
  let a = OBD.misfireAssess(cyls([0, 2, 0, 1]), 66600);
  assert.equal(a.level, "ok");
  assert.equal(a.total, 3);
  assert.ok(a.rate < 0.1);
  // too early in the drive to judge
  assert.equal(OBD.misfireAssess(cyls([2, 2, 1, 0]), 500).level, "ok");
  assert.equal(OBD.misfireAssess(cyls([20, 20, 20, 20]), 10000).level, "warn"); // 8 / 1k
  assert.equal(OBD.misfireAssess(cyls([60, 50, 55, 60]), 10000).level, "hot"); // 22.5 / 1k
  assert.equal(OBD.misfireAssess(cyls([1, 1]), 0).rate, null);
});

test("one bad cylinder is amber even when the overall rate is low", () => {
  const a = OBD.misfireAssess(cyls([1, 14, 0, 1]), 100000);
  assert.equal(a.level, "warn");
  assert.equal(a.outlier, 2);
  assert.equal(OBD.misfireAssess(cyls([0, 6, 0, 0]), 100000).level, "ok"); // under the floor
  assert.equal(OBD.misfireAssess(cyls([12, 14, 11, 13]), 100000).outlier, null);
});

test("unexpected misfire units are flagged, not shown as counts", () => {
  const c = cyls([0, 1, 0, 0]);
  c[2].unit = 0x01;
  const a = OBD.misfireAssess(c, 50000);
  assert.equal(a.level, "units");
  assert.equal(a.unitsOk, false);
  assert.match(a.why, /0x01/);
});

test("revolutions counted from RPM samples", () => {
  const st = { revs: 0, lastT: null, lastRpm: null };
  OBD.revsAdd(st, 0, 600);
  OBD.revsAdd(st, 60000, 600); // gap > 5 s: not bridged
  OBD.revsAdd(st, 61000, 1200);
  OBD.revsAdd(st, 62000, 1200);
  assert.ok(Math.abs(st.revs - 35) < 1e-9, String(st.revs));
});

test("fast multi-PID request carries lambda with its target and timing with MAP/RPM", () => {
  // 41 0C 0BB8 0D 3C 0B 64 0E 9C 24 8000 8000 44 8000
  const raw = "012\r0:410C0BB80D3C0B\r1:640E9C24800080\r2:00448000000000\r";
  const got = OBD.decodeMulti(raw, ["0C", "0D", "0B", "0E", "24", "44"]);
  assert.equal(got["0C"], 750);
  assert.equal(got["0B"], 100);
  assert.equal(got["0E"], 14);
  assert.equal(got["24"], 1);
  assert.equal(got["44"], 1);
  assert.equal(Math.round(OBD.decodeMulti("41491A4C2D", ["49", "4C"])["49"]), 10);
});

test("DID reply outcomes for the hunt tally", () => {
  assert.equal(OBD.didOutcome("62 26 14 5A 01\r>", "2614"), "ok");
  assert.equal(OBD.didOutcome("7F 22 31\r>", "2614"), "nrc:31");
  assert.equal(OBD.didOutcome("7F2211\r", "2614"), "nrc:11");
  assert.equal(OBD.didOutcome("NO DATA\r", "2614"), "silent");
  assert.equal(OBD.didOutcome("", "2614"), "silent");
});

// A fake BLE ELM327: answers each command through link._data, except the ones `stall` swallows.
function fakeLink(reply, stall) {
  const link = new OBD.ElmLink();
  const sent = [];
  let pending = "";
  link.connected = true;
  link.tx = {
    properties: { writeWithoutResponse: true },
    writeValueWithoutResponse: async (chunk) => {
      pending += new TextDecoder().decode(chunk);
      if (!pending.endsWith("\r")) return;
      const c = pending.trim();
      pending = "";
      sent.push(c);
      if (stall(c, sent)) return; // adapter wedged: never sends ">"
      setTimeout(() => link._data(reply(c) + "\r\r>"), 5);
    },
  };
  return { link, sent };
}

test("hunt recovers when the adapter stalls on ATSH7E0", async () => {
  let stalls = 1;
  const { link, sent } = fakeLink(
    (c) => (c.startsWith("22") ? "7F2231" : c === "ATI" ? "ELM327 v1.5" : "OK"),
    (c) => c === "ATSH7E0" && stalls-- > 0,
  );
  const tally = {};
  const out = await link.readDids([0x1000, 0x1001], tally);
  assert.deepEqual(out, { 1000: null, 1001: null });
  assert.equal(tally["nrc:31"], 2);
  assert.deepEqual(sent.slice(0, 3), ["ATSH7E0", "ATI", "ATSH7E0"]);
  assert.equal(sent.at(-1), "ATSH7DF");
});

test("hunt gives a clear error when the adapter won't answer at all", async () => {
  const { link } = fakeLink(() => "OK", () => true);
  await assert.rejects(link.readDids([0x1000]), /stopped answering/);
});
