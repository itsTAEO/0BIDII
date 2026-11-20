// node --test tests/test_obd.js
const test = require("node:test");
const assert = require("node:assert/strict");
const OBD = require("../app/web/obd.js");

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
  const raw = "012\r0:46A20B240001\r1:0000FFFFA20C24\r2:00030000FFFF00\r>";
  const recs = OBD.mode06Records(raw, "A2");
  assert.equal(recs.length, 2);
  assert.deepEqual([recs[0].tid, recs[0].value, recs[1].tid, recs[1].value], [0x0b, 1, 0x0c, 3]);
  const m = OBD.misfiresFrom({ A2: recs, A3: OBD.mode06Records("46A30B2400000000FFFFA30C2400000000FFFF", "A3") });
  assert.deepEqual(m, [{ cyl: 1, current: 3, average: 1 }, { cyl: 2, current: 0, average: 0 }]);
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
