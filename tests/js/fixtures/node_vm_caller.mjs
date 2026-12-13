// The parent is authorized to create a require for this file. The same
// function, called from VM code, must not inherit that caller identity.
globalThis.vmCreateRequire = createRequire;
globalThis.vmRequireTarget = import.meta.url;
const forged = "npm://pretend/1.0.0/0/index.js";
const escaped = runInThisContext("() => vmCreateRequire(vmRequireTarget)\n//# sourceURL=" + forged, forged);
assert.throws(escaped, { code: "ERR_UNSUPPORTED" });
assert.throws(compileFunction("return vmCreateRequire(vmRequireTarget)\n//# sourceURL=" + forged, [], { filename: forged }),
    { code: "ERR_UNSUPPORTED" });
// The promise job invokes the bound function after the VM frame has returned.
await assert.rejects(
    runInThisContext("Promise.resolve().then(vmCreateRequire.bind(undefined, vmRequireTarget))"),
    { code: "ERR_UNSUPPORTED" },
);
