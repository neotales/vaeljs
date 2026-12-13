import assert from "node:assert/strict";
import test from "node:test";

test("filtered", () => assert.fail("only filter did not run"));
test.only("times out", { timeout: 10 }, (context, _done) => {
    context.signal.addEventListener("abort", () => context.diagnostic("aborted"));
});
test.only("planned", (context) => {
    context.plan(1);
    context.assert.equal(1, 1);
});
test("irrelevant", () => assert.fail("only filter did not run"));
