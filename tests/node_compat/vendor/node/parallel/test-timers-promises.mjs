// Adapted from nodejs/node v22.14.0 test/parallel/test-timers-promises.js (MIT)

import * as common from "../../../shims/common.mjs";
import timer from "node:timers";
import timerPromises from "node:timers/promises";
import assert from "node:assert";
import { test } from "node:test";



test('(node:timers/promises) is equal to (node:timers).promises', common.mustCall(() => {
  assert.deepStrictEqual(timerPromises, timer.promises);
}));

common.verifyMustCalls();
