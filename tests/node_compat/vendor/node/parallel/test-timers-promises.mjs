// Adapted from nodejs/node v22.14.0 test/parallel/test-timers-promises.js (MIT)
// Rewritten against `node:assert` (no `node:test` dependency) so it runs
// on both `vjs` and `vjs-lite`; `node:timers/promises` is served by both.
import * as common from "../../../shims/common.mjs";
import timer from "node:timers";
import timerPromises from "node:timers/promises";
import assert from "node:assert";

common.mustCall(() => {
  assert.deepStrictEqual(timerPromises, timer.promises);
})();

common.verifyMustCalls();
