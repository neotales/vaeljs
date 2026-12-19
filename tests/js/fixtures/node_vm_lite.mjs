let gets = 0;
const host = { x: 1, obsolete: 2, get accessor() { gets++; return this.x; } };
host.self = host;
Object.defineProperty(host, "locked", { value: 4 });
assert.equal(vm.createContext(host), host);
assert.equal(vm.createContext(host), host);
assert.equal(vm.isContext(host), true);
assert.equal(vm.isContext(Object.create(host)), false);
assert.equal(gets, 0);
assert.equal(vm.runInContext("self === globalThis", host), true);
assert.equal(vm.runInContext("accessor", host), 1);
assert.equal(gets, 1);
assert.equal(vm.runInContext("locked", host), 4);
assert.equal(vm.runInContext("x++; delete obsolete; var declared = 5; let lexical = 6; x", host), 2);
assert.equal(host.x, 2);
assert.equal(host.obsolete, undefined);
assert.equal(host.declared, 5);
assert.equal(vm.runInContext("lexical + declared", host), 11);
assert.equal(host.lexical, undefined);
host.newKey = 17;
assert.equal(vm.runInContext("newKey", host), 17);
vm.runInContext("Object.defineProperty(globalThis, 'custom', { value: 22, configurable: true })", host);
assert.deepEqual(Object.getOwnPropertyDescriptor(host, "custom"), {
    value: 22, writable: false, enumerable: false, configurable: true,
});
const marker = {};
host.marker = marker;
try {
    vm.runInContext("var changedBeforeThrow = true; throw marker", host);
    assert.fail("expected original exception");
} catch (err) {
    assert.equal(err, marker);
}
assert.equal(host.changedBeforeThrow, true);
vm.runInContext("x = 7; Object.defineProperty(globalThis, 'x', { enumerable: false })", host);
assert.deepEqual(Object.getOwnPropertyDescriptor(host, "x"), {
    value: 7, writable: true, enumerable: false, configurable: true,
});
host.x = 2;
assert.throws(() => vm.runInContext(
    "Object.defineProperty(globalThis, 'x', { enumerable: true }); throw marker", host),
    error => error === marker);
assert.deepEqual(Object.getOwnPropertyDescriptor(host, "x"), {
    value: 2, writable: true, enumerable: true, configurable: true,
});
host.lockedByGuest = 5;
vm.runInContext("Object.defineProperty(globalThis, 'lockedByGuest', { configurable: false })", host);
assert.deepEqual(Object.getOwnPropertyDescriptor(host, "lockedByGuest"), {
    value: 5, writable: true, enumerable: true, configurable: false,
});
host.lockedByGuest = 6;
assert.equal(vm.runInContext("++lockedByGuest", host), 7);
assert.equal(host.lockedByGuest, 7);
const guestArray = vm.runInContext("Array", host);
host.Array = 1;
assert.equal(vm.runInContext("Array", host), 1);
assert.equal(vm.runInContext("delete globalThis.Array", host), true);
assert.equal(Object.hasOwn(host, "Array"), false);
assert.equal(vm.runInContext("Array", host), guestArray);
host.Array = 2;
assert.equal(vm.runInContext("Array", host), 2);
delete host.Array;
assert.equal(vm.runInContext("Array", host), guestArray);
assert.equal(vm.runInContext("[]", host) instanceof Array, false);
assert.equal(vm.runInContext("[] instanceof Array", host), true);
assert.equal(vm.runInContext("Array", host) === Array, false);
assert.equal(vm.runInContext("() => ++x", host)(), 3);
const fn = compileFunction("return [x + z, Array, typeof require]", ["z"], { parsingContext: host });
const [sum, array, requireType] = fn(8);
assert.equal(sum, 11);
assert.equal(array, vm.runInContext("Array", host));
assert.equal(requireType, "undefined");
assert.throws(() => compileFunction("", [], { contextExtensions: [{}] }), { code: "ERR_NOT_IMPLEMENTED" });
for (const global of ["Deno", "Vael", "process", "require", "Buffer", "console", "setTimeout", "fetch", "atob", "WebAssembly"]) {
    assert.equal(vm.runInContext(`typeof ${global}`, host), "undefined", global);
}
assert.equal(typeof vm.runInContext("new Error('guest').stack", host), "string");
assert.equal(await vm.runInContext("Promise.reject(new Error('guest'))", host).catch(e => e.message), "guest");
await assert.rejects(vm.runInContext("() => import('node:path')", host)(), blocked);
await assert.rejects(vm.runInContext("Promise.resolve().then(() => import('vael:fs'))", host), blocked);
await assert.rejects(vm.runInContext("() => Function(\"return import('node:path')\")()", host)(), blocked);
await assert.rejects(compileFunction("return import('node:process')", [], { parsingContext: host })(), blocked);
assert.throws(() => vm.runInContext("for (;;) {}", host, { timeout: 15 }), { code: "ERR_SCRIPT_EXECUTION_TIMEOUT" });
assert.equal(vm.runInContext("1+1", host), 2);
const global = vm.createContext(constants.DONT_CONTEXTIFY);
assert.equal(vm.runInContext("this", global), global);
assert.equal(vm.isContext(global), true);
assert.notEqual(vm.runInContext("Array", global), vm.runInContext("Array", host));
assert.equal(new Script("typeof Vael").runInNewContext(), "undefined");
assert.equal(vm.runInNewContext("2 + 3", {}, { contextName: "guest", contextOrigin: "urn:guest" }), 5);
assert.throws(() => vm.createContext({}, { microtaskMode: "afterEvaluate" }), { code: "ERR_NOT_IMPLEMENTED" });
assert.throws(() => vm.createContext({}, { codeGeneration: { strings: false } }), { code: "ERR_NOT_IMPLEMENTED" });
const unsupportedOptions = { code: "ERR_NOT_IMPLEMENTED" };
const contextEffect = "globalThis.unexpectedContextEffect = true";
const contextScript = new Script(contextEffect);
for (const restriction of [{ strings: false }, { wasm: false }]) {
    assert.throws(() => vm.createContext(host, { codeGeneration: restriction }), unsupportedOptions);
    assert.throws(() => vm.runInNewContext(contextEffect, host, { contextCodeGeneration: restriction }), unsupportedOptions);
    assert.throws(() => contextScript.runInNewContext(host, { contextCodeGeneration: restriction }), unsupportedOptions);
}
const afterEvaluate = { microtaskMode: "afterEvaluate" };
assert.throws(() => vm.createContext(host, afterEvaluate), unsupportedOptions);
assert.throws(() => vm.runInNewContext(contextEffect, host, afterEvaluate), unsupportedOptions);
assert.throws(() => contextScript.runInNewContext(host, afterEvaluate), unsupportedOptions);
assert.equal(vm.runInContext("typeof unexpectedContextEffect", host), "undefined");
assert.equal(vm.createContext(host, { codeGeneration: { strings: true, wasm: true } }), host);
assert.throws(() => vm.createContext(Object.fromEntries(Array.from({ length: 4097 }, (_, i) => [i, i]))),
    { code: "ERR_OUT_OF_RANGE" });
host.createRequire = createRequire;
host.targetFile = import.meta.url;
assert.throws(vm.runInContext("() => createRequire(targetFile)\n//# sourceURL=npm://pretend/1.0.0/0/index.js", host),
    { code: "ERR_UNSUPPORTED" });
await assert.rejects(
    vm.runInContext("Promise.resolve().then(createRequire.bind(undefined, targetFile))", host),
    { code: "ERR_UNSUPPORTED" },
);
for (let i = 4; i < 128; i++) vm.createContext({});
assert.throws(() => vm.createContext({}), { code: "ERR_VM_CONTEXT_LIMIT" });
assert.equal(vm.createContext(host), host);
