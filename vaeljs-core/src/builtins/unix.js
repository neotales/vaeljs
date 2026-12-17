// The `vael:unix/*` built-in modules factory, evaluated inside `vael.js` only
// when the `vael-unix` Cargo feature is enabled.
function createVaelUnix(deps) {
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

    function avail(op) {
        return function isAvailable() {
            if (arguments.length !== 0) {
                throw new makeTypeError("isAvailable takes no arguments");
            }
            return op();
        };
    }

    function sync0(op, name) {
        return function () {
            if (arguments.length !== 0) {
                throw new makeTypeError(name + " takes no arguments");
            }
            return unwrap(op());
        };
    }

    function async0(op, name) {
        return async function () {
            if (arguments.length !== 0) {
                throw new makeTypeError(name + " takes no arguments");
            }
            return unwrap(await op());
        };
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

    function syncOpt1(op, name) {
        return function (a) {
            if (arguments.length > 1) {
                throw new makeTypeError(name + " takes at most 1 argument");
            }
            return unwrap(op(a));
        };
    }

    function syncOpt3(op, name) {
        return function (a, b, c) {
            if (arguments.length < 2 || arguments.length > 3) {
                throw new makeTypeError(name + " takes 2 or 3 arguments");
            }
            return unwrap(op(a, b, c));
        };
    }

    function sync3(op, name) {
        return function (a, b, c) {
            if (arguments.length !== 3) {
                throw new makeTypeError(name + " takes 3 arguments");
            }
            return unwrap(op(a, b, c));
        };
    }

    const userMod = freezeNullMod([
        ["isAvailable", avail(ops.op_vael_unix_user_is_available)],
        ["uid", sync0(ops.op_vael_unix_user_uid, "uid")],
        ["euid", sync0(ops.op_vael_unix_user_euid, "euid")],
        ["gid", sync0(ops.op_vael_unix_user_gid, "gid")],
        ["egid", sync0(ops.op_vael_unix_user_egid, "egid")],
        ["groups", async0(ops.op_vael_unix_user_groups, "groups")],
        ["groupsSync", sync0(ops.op_vael_unix_user_groups_sync, "groupsSync")],
        ["getPasswd", async1(ops.op_vael_unix_user_get_passwd, "getPasswd")],
        ["getPasswdSync", sync1(ops.op_vael_unix_user_get_passwd_sync, "getPasswdSync")],
        ["getGroup", async1(ops.op_vael_unix_user_get_group, "getGroup")],
        ["getGroupSync", sync1(ops.op_vael_unix_user_get_group_sync, "getGroupSync")],
        ["umask", syncOpt1(ops.op_vael_unix_user_umask, "umask")],
    ]);

    const arrayPush = Function.prototype.call.bind(Array.prototype.push);
    const signalNames = unwrap(ops.op_vael_unix_signals_list());
    const signalPairs = [];
    for (let i = 0; i < signalNames.length; i += 1) {
        const s = signalNames[i];
        arrayPush(signalPairs, [s, s]);
    }
    const unixSignalEnum = freezeNullMod(signalPairs);

    const signalsMod = freezeNullMod([
        ["UnixSignal", unixSignalEnum],
        ["isAvailable", avail(ops.op_vael_unix_signals_is_available)],
        ["listSignals", sync0(ops.op_vael_unix_signals_list, "listSignals")],
        ["signalNumber", sync1(ops.op_vael_unix_signals_number, "signalNumber")],
        ["signalName", sync1(ops.op_vael_unix_signals_name, "signalName")],
        ["kill", syncOpt3(ops.op_vael_unix_signals_kill, "kill")],
        ["raise", sync1(ops.op_vael_unix_signals_raise, "raise")],
    ]);

    const rlimitMod = freezeNullMod([
        ["isAvailable", avail(ops.op_vael_unix_rlimit_is_available)],
        ["get", sync1(ops.op_vael_unix_rlimit_get, "get")],
        ["set", sync3(ops.op_vael_unix_rlimit_set, "set")],
    ]);

    return freezeNullMod([
        ["user", userMod],
        ["signals", signalsMod],
        ["rlimit", rlimitMod],
    ]);
}
