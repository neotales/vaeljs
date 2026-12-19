import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import { createRequire, Module } from "node:module";
import process from "node:process";

const require = createRequire(import.meta.url);
const mod = require("./direct.node");
assert.strictEqual(require("./direct.node"), mod);
assert.equal(process.versions.napi, "1");
assert.deepEqual(mod.sync(40), { number: 42, array: ["native café", "☃🙂"] });
globalThis.keepCounter = new mod.Counter();
assert.equal(keepCounter.inc(), 42);
globalThis.keepBuffer = mod.buffer();
assert.equal(Buffer.isBuffer(keepBuffer), true);
assert.deepEqual([...keepBuffer], [7, 8, 9]);
keepBuffer[1] = 19;
assert.equal(mod.byte(), 19);
assert.throws(() => mod.fail(), { code: "fixture", message: "native throw" });
assert.equal(mod.catchCallback(() => mod.fail()).message, "native throw");
assert.equal(await mod.resolve(), "native café");
assert.equal(await mod.reject().catch((error) => error), "native café");
assert.equal(await mod.work(), 73);
mod.saturate();
assert.equal(await new Promise(mod.threadsafe), 99);
assert.equal(mod.counts()[4] > 0, true);
assert.equal(mod.cbInfo(1, 2, 3), 6);
assert.equal(mod.lastError(), 6);
// NMOD-01: strict number getters reject non-numbers (status 6) without
// touching the out-parameter or running guest valueOf.
let valueOfCalls = 0;
const coercible = { valueOf() { valueOfCalls++; return 7; } };
assert.equal(mod.probeInt32("123"), 600000);
assert.equal(mod.probeInt32(coercible), 600000);
assert.equal(mod.probeInt32(true), 600000);
assert.equal(mod.probeUint32("123"), 600999);
assert.equal(mod.probeUint32(coercible), 600999);
assert.equal(valueOfCalls, 0);
// NMOD-03: ordinary call reports a NULL new target.
assert.equal(mod.probeNewTarget(), 0);
// NMOD-11: non-string symbol description / error code -> status 3.
assert.equal(mod.probeSymbol(123), 30);
assert.equal(mod.probeSymbol({}), 30);
assert.equal(mod.probeSymbol("desc"), 1);
assert.equal(mod.probeErrorCode(123, "msg"), 30);
assert.equal(mod.probeErrorCode("E_X", "msg"), 1);
// NMOD-10: array lengths above i32::MAX are accepted.
assert.equal(mod.probeArrayLen(3).length, 3);
assert.equal(mod.probeArrayLen(2150000000).length, 2150000000);
// NMOD-08 churn: dropped functions/externals stay reclaimable and
// live ones keep working.
for (let i = 0; i < 200; i++) {
  assert.equal(mod.makeFn()(), 19);
  mod.makeExternal();
}
const ctor = require("./constructor.node");
assert.equal(ctor.constructorValue, 17);
const viaExtension = { exports: {} };
Module._extensions[".node"](viaExtension, require.resolve("./constructor.node"));
assert.equal(viaExtension.exports.constructorValue, 17);
console.log("sync=42 strings=native café,☃🙂 class=42 buffer=7,19,9");
console.log("exception=native throw resolve/reject=ok async=73 tsfn=99 constructor=17");
