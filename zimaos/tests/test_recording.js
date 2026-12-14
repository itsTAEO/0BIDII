const test = require("node:test");
const assert = require("node:assert/strict");
const source = require("node:fs").readFileSync(require.resolve("../web/app.js"), "utf8");

function recording(api) {
  const H = { buf: [1] };
  const S = { hunt: H };
  const actions = require("node:vm").runInNewContext(`
    let huntFlushedAt;
    ${source.slice(source.indexOf("  let huntQueue"), source.indexOf("  function pearson"))}
    ${source.slice(source.indexOf("  async function huntAnalyze"), source.indexOf("  async function huntPin"))}
    ({ huntFlush, huntAnalyze, huntClear })
  `, { S, api, renderHunt() {}, huntRank: rows => rows });
  return { H, ...actions };
}

test("analysis waits for pending uploads and retries failed batches", async () => {
  const calls = [];
  const r = recording(async (_, opts) => {
    calls.push(opts ? JSON.stringify(opts.body.samples) : "GET");
    await new Promise(resolve => setImmediate(resolve));
    if (calls.length === 1) throw Error("offline");
    return [];
  });
  await r.huntAnalyze();
  assert.deepEqual(calls, ["[1]"]);
  r.H.buf.push(2);
  await Promise.all([r.huntFlush(), r.huntAnalyze()]);
  assert.deepEqual(calls, ["[1]", "[1,2]", "GET"]);
});

test("clear waits for uploads and preserves new samples", async () => {
  const calls = [];
  const r = recording(async (_, opts) => {
    await new Promise(resolve => setImmediate(resolve));
    calls.push(opts.body ? JSON.stringify(opts.body.samples) : opts.method);
  });
  const saved = r.huntFlush();
  r.H.buf.push(2);
  const cleared = r.huntClear();
  r.H.buf.push(3);
  await Promise.all([saved, cleared, r.huntFlush()]);
  assert.deepEqual(calls, ["[1]", "DELETE", "[3]"]);
});

test("failed clear keeps samples and reports failure", async () => {
  let saved;
  const r = recording(async (_, opts) => {
    if (opts.method === "DELETE") throw Error("offline");
    saved = JSON.stringify(opts.body.samples);
  });
  await r.huntClear();
  assert.match(r.H.msg, /Could not clear/);
  await r.huntFlush();
  assert.equal(saved, "[1]");
});
