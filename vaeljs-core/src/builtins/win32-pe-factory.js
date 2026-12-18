// The portable `vael:win32/pe` built-in module factory, evaluated inside
// `vael.js` only when the `vael-win32-pe` Cargo feature is enabled
// without the full `vael-win32` host bindings (WIN32-14). In full
// builds the `win32.js` factory provides the same `pe` module object.
function createVaelWin32Pe(deps) {
    "use strict";

    const ops = deps.ops;
    const makeError = Error;
    const makeTypeError = TypeError;
    const makeRangeError = RangeError;
    const freeze = Object.freeze;
    const defineProperty = Object.defineProperty;
    const objectCreate = Object.create;
    const hasOwn = Object.hasOwn;

    function defineOwn(target, key, value, enumerable, writable) {
        defineProperty(target, key, {
            __proto__: null,
            value,
            writable,
            enumerable,
            configurable: true,
        });
    }

    function freezeNullMod(entries) {
        const mod = objectCreate(null);
        for (let i = 0; i < entries.length; i += 1) {
            const pair = entries[i];
            defineOwn(mod, pair[0], pair[1], true, false);
        }
        return freeze(mod);
    }

    function throwOutcome(outcome) {
        let error;
        if (outcome.name === "TypeError") {
            error = new makeTypeError(outcome.message);
        } else if (outcome.name === "RangeError") {
            error = new makeRangeError(outcome.message);
        } else {
            error = new makeError(outcome.message);
        }
        if (hasOwn(outcome, "code") && outcome.code !== undefined) {
            defineOwn(error, "code", outcome.code, true, true);
        }
        throw error;
    }

    function unwrap(outcome) {
        if (!outcome.ok) {
            throwOutcome(outcome);
        }
        return outcome.value;
    }

    function sync1(op, name) {
        return function (a) {
            if (arguments.length !== 1) {
                throw new makeTypeError(name + " takes 1 argument");
            }
            return unwrap(op(a));
        };
    }

    function async1(op, name) {
        return async function (a) {
            if (arguments.length !== 1) {
                throw new makeTypeError(name + " takes 1 argument");
            }
            return unwrap(await op(a));
        };
    }

    function syncOpt2(op, name) {
        return function (a, b) {
            if (arguments.length < 1 || arguments.length > 2) {
                throw new makeTypeError(name + " takes 1 or 2 arguments");
            }
            return unwrap(op(a, b));
        };
    }

    function asyncOpt2(op, name) {
        return async function (a, b) {
            if (arguments.length < 1 || arguments.length > 2) {
                throw new makeTypeError(name + " takes 1 or 2 arguments");
            }
            return unwrap(await op(a, b));
        };
    }

    const peMod = freezeNullMod([
        ["isAvailable", () => ops.op_vael_win32_pe_is_available()],
        ["canVerifySignature", () => ops.op_vael_win32_pe_can_verify_signature()],
        ["parseVersionInfo", sync1(ops.op_vael_win32_pe_parse, "parseVersionInfo")],
        ["readVersionInfo", async1(ops.op_vael_win32_pe_read, "readVersionInfo")],
        ["readVersionInfoSync", sync1(ops.op_vael_win32_pe_read_sync, "readVersionInfoSync")],
        ["verifySignature", asyncOpt2(ops.op_vael_win32_pe_verify, "verifySignature")],
        ["verifySignatureSync", syncOpt2(ops.op_vael_win32_pe_verify_sync, "verifySignatureSync")],
    ]);

    return freezeNullMod([["pe", peMod]]);
}
