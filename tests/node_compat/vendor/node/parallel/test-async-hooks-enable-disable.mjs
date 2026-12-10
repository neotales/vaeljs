// Adapted from nodejs/node v22.14.0 (5d2feb257bcee090e57900eb51720171a6aa92f3); MIT. Generated — do not edit.
import * as common from "../../../shims/common.mjs";
import * as fixtures from "../../../shims/fixtures.mjs";
import assert from "node:assert";
import async_hooks from "node:async_hooks";
'use strict';




const hook = async_hooks.createHook({
  init: common.mustCall(1),
  before: common.mustNotCall(),
  after: common.mustNotCall(),
  destroy: common.mustNotCall()
});

assert.strictEqual(hook.enable(), hook);
assert.strictEqual(hook.enable(), hook);

setImmediate(common.mustCall());

assert.strictEqual(hook.disable(), hook);
assert.strictEqual(hook.disable(), hook);
assert.strictEqual(hook.disable(), hook);
