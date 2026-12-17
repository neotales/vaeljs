// The `vael:freebsd/*` built-in modules factory, evaluated inside `vael.js`
// only when the `vael-freebsd` Cargo feature is enabled.
function createVaelFreeBsd(deps) {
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

    function sync2(op, name) {
        return function (a, b) {
            if (arguments.length !== 2) {
                throw new makeTypeError(name + " takes 2 arguments");
            }
            return unwrap(op(a, b));
        };
    }

    function async2(op, name) {
        return async function (a, b) {
            if (arguments.length !== 2) {
                throw new makeTypeError(name + " takes 2 arguments");
            }
            return unwrap(await op(a, b));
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

    function sync4(op, name) {
        return function (a, b, c, d) {
            if (arguments.length !== 4) {
                throw new makeTypeError(name + " takes 4 arguments");
            }
            return unwrap(op(a, b, c, d));
        };
    }

    const jailsMod = freezeNullMod([
        ["isAvailable", avail(ops.op_vael_freebsd_jails_is_available)],
        ["isJailed", sync0(ops.op_vael_freebsd_jails_is_jailed, "isJailed")],
        ["currentJid", sync0(ops.op_vael_freebsd_jails_current_jid, "currentJid")],
        ["list", async0(ops.op_vael_freebsd_jails_list, "list")],
        ["listSync", sync0(ops.op_vael_freebsd_jails_list_sync, "listSync")],
        ["get", async1(ops.op_vael_freebsd_jails_get, "get")],
        ["getSync", sync1(ops.op_vael_freebsd_jails_get_sync, "getSync")],
        ["parseJlsJson", sync1(ops.op_vael_freebsd_jails_parse, "parseJlsJson")],
    ]);

    const rcMod = freezeNullMod([
        ["isAvailable", avail(ops.op_vael_freebsd_rc_is_available)],
        ["list", async0(ops.op_vael_freebsd_rc_list, "list")],
        ["listSync", sync0(ops.op_vael_freebsd_rc_list_sync, "listSync")],
        ["status", async1(ops.op_vael_freebsd_rc_status, "status")],
        ["statusSync", sync1(ops.op_vael_freebsd_rc_status_sync, "statusSync")],
        ["isActive", async1(ops.op_vael_freebsd_rc_is_active, "isActive")],
        ["isActiveSync", sync1(ops.op_vael_freebsd_rc_is_active_sync, "isActiveSync")],
        ["isEnabled", async1(ops.op_vael_freebsd_rc_is_enabled, "isEnabled")],
        ["isEnabledSync", sync1(ops.op_vael_freebsd_rc_is_enabled_sync, "isEnabledSync")],
        ["start", asyncOpt2(ops.op_vael_freebsd_rc_start, "start")],
        ["startSync", syncOpt2(ops.op_vael_freebsd_rc_start_sync, "startSync")],
        ["stop", asyncOpt2(ops.op_vael_freebsd_rc_stop, "stop")],
        ["stopSync", syncOpt2(ops.op_vael_freebsd_rc_stop_sync, "stopSync")],
        ["restart", asyncOpt2(ops.op_vael_freebsd_rc_restart, "restart")],
        ["restartSync", syncOpt2(ops.op_vael_freebsd_rc_restart_sync, "restartSync")],
        ["reload", asyncOpt2(ops.op_vael_freebsd_rc_reload, "reload")],
        ["reloadSync", syncOpt2(ops.op_vael_freebsd_rc_reload_sync, "reloadSync")],
        ["enable", asyncOpt2(ops.op_vael_freebsd_rc_enable, "enable")],
        ["enableSync", syncOpt2(ops.op_vael_freebsd_rc_enable_sync, "enableSync")],
        ["disable", asyncOpt2(ops.op_vael_freebsd_rc_disable, "disable")],
        ["disableSync", syncOpt2(ops.op_vael_freebsd_rc_disable_sync, "disableSync")],
        ["rcvar", async1(ops.op_vael_freebsd_rc_rcvar, "rcvar")],
        ["rcvarSync", sync1(ops.op_vael_freebsd_rc_rcvar_sync, "rcvarSync")],
        ["getSysrc", async1(ops.op_vael_freebsd_rc_get_sysrc, "getSysrc")],
        ["getSysrcSync", sync1(ops.op_vael_freebsd_rc_get_sysrc_sync, "getSysrcSync")],
        ["setSysrc", async2(ops.op_vael_freebsd_rc_set_sysrc, "setSysrc")],
        ["setSysrcSync", sync2(ops.op_vael_freebsd_rc_set_sysrc_sync, "setSysrcSync")],
        ["parseServiceList", sync1(ops.op_vael_freebsd_rc_parse_list, "parseServiceList")],
        ["parseServiceStatus", sync4(ops.op_vael_freebsd_rc_parse_status, "parseServiceStatus")],
        ["parseRcvar", sync1(ops.op_vael_freebsd_rc_parse_rcvar, "parseRcvar")],
    ]);

    return freezeNullMod([
        ["jails", jailsMod],
        ["rc", rcMod],
    ]);
}
