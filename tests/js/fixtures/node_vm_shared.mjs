import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import { builtinModules, isBuiltin, createRequire } from "node:module";
import { getBuiltinModule } from "node:process";
import vm, { Script, createScript, compileFunction, constants, runInThisContext } from "node:vm";

assert.equal(vm, getBuiltinModule("vm"));
assert.equal(vm, getBuiltinModule("node:vm"));
assert.equal(Script, vm.Script);
assert.ok(isBuiltin("vm") && builtinModules.includes("vm"));
assert.notEqual(constants.DONT_CONTEXTIFY, constants.USE_MAIN_CONTEXT_DEFAULT_LOADER);
assert.equal(createRequire(import.meta.url)("node:vm"), vm);

const callerLocal = 42;
assert.equal(runInThisContext("typeof callerLocal"), "undefined");
assert.equal(runInThisContext("typeof Deno"), "undefined");
assert.throws(() => new Script("globalThis.vmCheckRan = true; const ="), SyntaxError);
assert.equal(globalThis.vmCheckRan, undefined);
const script = createScript("globalThis.vmCheckRan = true; 2 + 3", { cachedData: Buffer.alloc(2) });
assert.equal(globalThis.vmCheckRan, undefined);
assert.equal(script.cachedDataRejected, true);
assert.equal(script.runInThisContext(), 5);
assert.ok(Buffer.isBuffer(script.createCachedData()));
assert.equal(script.createCachedData().length, 0);
assert.notEqual(script.createCachedData(), script.createCachedData());
assert.throws(() => Script.prototype.runInThisContext.call({}), { code: "ERR_INVALID_ARG_TYPE" });
assert.throws(() => new Script("x".repeat(1048577)), { code: "ERR_OUT_OF_RANGE" });
assert.throws(() => new Script("é".repeat(524289)), { code: "ERR_OUT_OF_RANGE" });
assert.throws(() => new Script("", { filename: "x".repeat(4097) }), { code: "ERR_OUT_OF_RANGE" });
assert.throws(() => runInThisContext("", { timeout: 0 }), { code: "ERR_OUT_OF_RANGE" });
assert.throws(() => runInThisContext("", { timeout: 2 ** 32 }), { code: "ERR_OUT_OF_RANGE" });
assert.equal(runInThisContext("2", { breakOnSigint: true }), 2);
assert.equal(runInThisContext("2", Object.create({ breakOnSigint: true })), 2);
assert.throws(() => runInThisContext("2", { breakOnSigint: "yes" }), { code: "ERR_INVALID_ARG_TYPE" });
assert.equal(runInThisContext("2", Object.create({ get timeout() { throw new Error("inherited"); } })), 2);
assert.throws(() => runInThisContext("for (;;) {}", Object.create({ timeout: 30 })), { code: "ERR_SCRIPT_EXECUTION_TIMEOUT" });
assert.throws(() => vm.isContext(() => {}), { code: "ERR_INVALID_ARG_TYPE" });
assert.throws(() => new Script("1", () => {}), { code: "ERR_INVALID_ARG_TYPE" });
assert.throws(() => runInThisContext("1", () => {}), { code: "ERR_INVALID_ARG_TYPE" });
assert.throws(() => compileFunction("return 1", [], { contextExtensions: [function() {}] }), { code: "ERR_INVALID_ARG_TYPE" });
assert.equal(typeof vm.measureMemory, "function");
await assert.rejects(vm.measureMemory(), { code: "ERR_NOT_IMPLEMENTED" });
assert.equal(compileFunction("return x + y;", ["x", "y"])(2, 5), 7);
assert.equal(compileFunction("return λ;", ["λ"])(7), 7);
assert.throws(() => compileFunction("return 1", ["x, y"]), SyntaxError);
assert.throws(() => compileFunction("return 1", ["x\n"]), SyntaxError);
assert.throws(() => compileFunction("return 1", Array(257).fill("x")), { code: "ERR_OUT_OF_RANGE" });
assert.throws(() => new Script("", { importModuleDynamically() {} }), { code: "ERR_NOT_IMPLEMENTED" });
assert.throws(() => vm.isContext(1), { code: "ERR_INVALID_ARG_TYPE" });

// Verify immediate and escaped imports, including already-loaded builtins.
const blocked = { code: "ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING" };
await assert.rejects(runInThisContext("import('node:path')", { importModuleDynamically: constants.USE_MAIN_CONTEXT_DEFAULT_LOADER }), blocked);
await assert.rejects(runInThisContext("() => import('node:path')")(), blocked);
await assert.rejects(compileFunction("return import('node:path')")(), blocked);
await assert.rejects(runInThisContext("eval(\"import('node:path')\")"), blocked);
await assert.rejects(runInThisContext("Function(\"return import('node:path')\")")(), blocked);
function location(source, options) {
    try {
        runInThisContext(source, options);
    } catch (error) {
        if (source !== "const =") assert.match(error.stack, /vael-vm:\d+/);
        if (options.displayErrors !== false) assert.ok(error.vmLocation, `${source}: ${error.stack}`);
        return error.vmLocation;
    }
    assert.fail("expected diagnostic error");
}
const errorSource = "throw new Error('diagnostic')";
const plainLocation = location(errorSource, { filename: "display.mjs" });
const shifted = location(errorSource, { filename: "display.mjs", lineOffset: 10, columnOffset: 4 });
assert.equal(shifted.filename, "display.mjs");
assert.equal(shifted.line, 11);
assert.equal(shifted.column, plainLocation.column + 4);
assert.equal(location("\n" + errorSource, { lineOffset: 10, columnOffset: 4 }).line, 12);
assert.equal(location("\n" + errorSource, { lineOffset: 10, columnOffset: 4 }).column, plainLocation.column);
const extreme = location(errorSource, { lineOffset: 2147483647, columnOffset: -2147483648 });
assert.equal(extreme.line, 2147483648);
assert.equal(extreme.column, plainLocation.column - 2147483648);
assert.equal(location(errorSource, { displayErrors: false }), undefined);
assert.equal(location("const =", { filename: "syntax.mjs" }).filename, "syntax.mjs");

const wasmHeader = [0, 97, 115, 109, 1, 0, 0, 0];
assert.equal(typeof runInThisContext("new Error('vm-stack').stack"), "string");
assert.equal(await runInThisContext("Promise.reject(new Error('vm-reject'))").catch(err => err.message), "vm-reject");
globalThis.vmReenter = () => runInThisContext("for (;;) {}", { timeout: 500 });
assert.throws(() => runInThisContext("vmReenter()", { timeout: 15 }), { code: "ERR_SCRIPT_EXECUTION_TIMEOUT" });
globalThis.vmReenter = () => runInThisContext("for (;;) {}", { timeout: 15 });
assert.throws(() => runInThisContext("vmReenter()", { timeout: 500 }), { code: "ERR_SCRIPT_EXECUTION_TIMEOUT" });
assert.equal(runInThisContext("1+1"), 2);
globalThis.vmReenter = () => runInThisContext("vmReenter()");
assert.throws(() => vmReenter(), { code: "ERR_VM_RECURSION" });
delete globalThis.vmReenter;
