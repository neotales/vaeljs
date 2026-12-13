import test from "node:test";

test("double async done", (_t, done) => {
    queueMicrotask(() => {
        done();
        done();
    });
});
