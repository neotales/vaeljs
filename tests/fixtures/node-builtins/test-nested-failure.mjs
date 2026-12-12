import test from "node:test";

Object.prototype.skip = true;
const options = Object.create({ skip: true, todo: true, only: true, concurrency: -1, timeout: -1, signal: null });
Object.defineProperty(options, "ignored", {
    enumerable: true,
    get() { throw new Error("unrelated option was read"); },
});
await test("outer", options, async (t) => {
    await t.test("inner", options, () => {
        throw new Error("original nested failure");
    });
});
