import assert from "node:assert/strict";
import test, { before, after, beforeEach, afterEach, describe, it, mock, suite } from "node:test";
import { tap, spec, dot, junit, lcov } from "node:test/reporters";
import { setTimeout } from "node:timers";

assert.equal(test, it);
assert.equal(suite, describe);
const order = [];
before(() => order.push("before"));
after((context) => {
    assert.equal(context.signal.aborted, false);
    assert.ok(order.includes("late registration"));
    order.push("after");
});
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
    context.plan(4);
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
assert.ok(!order.includes("after"));
await test("next registration after await", (context) => {
    context.before(() => context.diagnostic("parent before subtest"));
    return context.test("child", (child) => child.assert.ok(true));
});
await new Promise((resolve) => setTimeout(resolve, 10));
await test("later registration after a timer", () => {
    assert.ok(!order.includes("after"));
    order.push("late registration");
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
} }]), /SF:file\.js\nDA:1,2\nFNF:0\nFNH:0\nLF:1\nLH:1\nBRF:0\nBRH:0\nend_of_record/);
assert.equal(await collect(tap, [{ type: "test:diagnostic", data: { message: "a\0b\r\nc\u2028d\x1be" } }]),
    "TAP version 13\n# a b \n# c d e\n");
assert.match(await collect(junit, [{ type: "test:fail", data: {
    name: "💩bad\0\x0b\x0c\x1f\ud800", details: { error: "a\x01<&" },
} }]), /name="💩bad" time="0"><failure message="a&lt;&amp;"\/>/);
for (const count of ["1\nnot ok", -1, 1.5, Infinity, NaN]) {
    await assert.rejects(collect(tap, [{ type: "test:plan", data: { count } }]), RangeError);
    await assert.rejects(collect(tap, [{ type: "test:pass", data: { testNumber: count } }]), RangeError);
    for (const fields of [
        { functions: [{ line: count, count: 1, name: "fn" }] },
        { lines: [{ line: 1, count }] },
        { branches: [{ line: 1, branch: count, count: 0 }] },
    ]) {
        await assert.rejects(collect(lcov, [{ type: "test:coverage", data: {
            summary: { files: [{ path: "file.js", ...fields }] },
        } }]), RangeError);
    }
}
