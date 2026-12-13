assert.throws(() => vm.createContext({}), { code: "ERR_NOT_IMPLEMENTED" });
assert.throws(() => vm.createContext(constants.DONT_CONTEXTIFY), { code: "ERR_NOT_IMPLEMENTED" });
assert.throws(() => vm.runInContext("1", {}), { code: "ERR_NOT_IMPLEMENTED" });
assert.throws(() => vm.runInNewContext("1"), { code: "ERR_NOT_IMPLEMENTED" });
assert.throws(() => compileFunction("return 1", [], { parsingContext: {} }), { code: "ERR_NOT_IMPLEMENTED" });
assert.equal(vm.isContext({}), false);
assert.equal(compileFunction("return x + y", [], { contextExtensions: [{ x: 1, y: 4 }, { x: 2 }] })(), 6);
assert.equal(runInThisContext(`new WebAssembly.Module(new Uint8Array(${JSON.stringify(wasmHeader)}))`) instanceof WebAssembly.Module, true);
const diagnostic = runInThisContext("new Error().stack", { filename: "display.mjs", lineOffset: 10, columnOffset: 4 });
assert.match(diagnostic, /vael-vm:\d+:11:5/);

const timedOut = { code: "ERR_SCRIPT_EXECUTION_TIMEOUT" };
let caughtInner = false;
globalThis.vmCatchInnerTimeout = () => {
    assert.throws(() => runInThisContext("for (;;) {}", { timeout: 15 }), timedOut);
    caughtInner = true;
};
assert.throws(() => runInThisContext("vmCatchInnerTimeout(); for (;;) {}", { timeout: 500 }), timedOut);
delete globalThis.vmCatchInnerTimeout;
assert.equal(caughtInner, true);
assert.equal(runInThisContext("1 + 1"), 2);
