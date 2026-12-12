import assert from "node:assert/strict";
import test, { before, after, beforeEach, afterEach, describe, it, mock, suite } from "node:test";
import { tap, spec, dot, junit, lcov } from "node:test/reporters";
import { setTimeout } from "node:timers";

assert.equal(test, it);
assert.equal(suite, describe);
const order = [];
before(() => order.push("before"));
after(() => order.push("after"));
beforeEach(() => order.push("beforeEach"));
afterEach(() => order.push("afterEach"));
describe("suite", () => {
    before(() => order.push("suite before"));
    after(() => order.push("suite after"));
    it("callback", (context, done) => {
        assert.ok(context.signal instanceof AbortSignal);
        setTimeout(done, 1);
    });
    it.skip("skipped", () => assert.fail());
    it("skip at runtime", (context) => {
        context.skip("fixture unavailable");
        assert.fail("skip keeps this failure out of the exit status");
    });
    it.todo("todo", () => assert.fail());
});
await test("nested", { concurrency: 2 }, async (context) => {
    context.plan(2);
    context.assert.equal(typeof context.signal.aborted, "boolean");
    const sequence = [];
    await Promise.all([
        context.test("slow", async (child) => {
            await new Promise((resolve) => setTimeout(resolve, 8));
            sequence.push("slow");
            child.diagnostic("diagnostic");
        }),
        context.test("fast", () => { sequence.push("fast"); }),
    ]);
    context.assert.deepEqual(sequence, ["fast", "slow"]);
});
assert.equal(order[0], "before");
assert.ok(order.indexOf("suite before") < order.indexOf("suite after"));
assert.equal(order.at(-1), "after");
await test("next registration after await", (context) => {
    context.before(() => context.diagnostic("parent before subtest"));
    return context.test("child", (child) => child.assert.ok(true));
});

const original = { value: 2, get doubled() { return this.value * 2; }, method(x) { return x + 1; } };
const method = mock.method(original, "method", (x) => x * 2);
method.mock.mockImplementationOnce(() => 10);
assert.equal(original.method(3), 10);
assert.equal(original.method(3), 6);
assert.equal(method.mock.callCount(), 2);
assert.equal(method.mock.calls[1].this, original);
method.mock.resetCalls();
assert.equal(method.mock.callCount(), 0);
const getter = mock.getter(original, "doubled", () => 99);
assert.equal(original.doubled, 99);
getter.mock.restore();
assert.equal(original.doubled, 4);
mock.reset();
assert.equal(original.method(3), 4);

async function collect(reporter, events) {
    let result = "";
    for await (const chunk of reporter(events)) result += chunk;
    return result;
}
const events = [
    { type: "test:pass", data: { name: "pass &", testNumber: 1 } },
    { type: "test:fail", data: { name: "fail", testNumber: 2, details: { error: new Error("sample") } } },
    { type: "test:plan", data: { count: 2 } },
];
assert.match(await collect(tap, events), /^TAP version 13\nok 1 - pass &\nnot ok 2 - fail/);
assert.match(await collect(spec, events), /PASS pass &\nFAIL fail/);
assert.equal(await collect(dot, events), ".X\n");
assert.match(await collect(junit, events), /name="pass &amp;"/);
assert.match(await collect(lcov, [{ type: "test:coverage", data: {
    summary: { files: [{ path: "file.js", lines: [{ line: 1, count: 2 }] }] },
} }]), /SF:file.js\nDA:1,2\nend_of_record/);
