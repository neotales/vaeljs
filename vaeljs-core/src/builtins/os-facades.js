// The `vael:os/keyring` and `vael:os/service` built-in modules factory,
// evaluated inside `vael.js` only when `vael-os-facades` is enabled.
function createVaelOsFacades(deps) {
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

    function syncOpt1(op, name) {
        return function (a) {
            if (arguments.length > 1) {
                throw new makeTypeError(name + " takes at most 1 argument");
            }
            return unwrap(op(a));
        };
    }

    function asyncOpt1(op, name) {
        return async function (a) {
            if (arguments.length > 1) {
                throw new makeTypeError(name + " takes at most 1 argument");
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

    function syncOpt12(op, name) {
        return function (a, b) {
            if (arguments.length > 2) {
                throw new makeTypeError(name + " takes at most 2 arguments");
            }
            return unwrap(op(a, b));
        };
    }

    function asyncOpt12(op, name) {
        return async function (a, b) {
            if (arguments.length > 2) {
                throw new makeTypeError(name + " takes at most 2 arguments");
            }
            return unwrap(await op(a, b));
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

    function asyncOpt3(op, name) {
        return async function (a, b, c) {
            if (arguments.length < 2 || arguments.length > 3) {
                throw new makeTypeError(name + " takes 2 or 3 arguments");
            }
            return unwrap(await op(a, b, c));
        };
    }

    function syncOpt4(op, name) {
        return function (a, b, c, d) {
            if (arguments.length < 3 || arguments.length > 4) {
                throw new makeTypeError(name + " takes 3 or 4 arguments");
            }
            return unwrap(op(a, b, c, d));
        };
    }

    function asyncOpt4(op, name) {
        return async function (a, b, c, d) {
            if (arguments.length < 3 || arguments.length > 4) {
                throw new makeTypeError(name + " takes 3 or 4 arguments");
            }
            return unwrap(await op(a, b, c, d));
        };
    }

    const keyringMod = freezeNullMod([
        ["isAvailable", avail(ops.op_vael_os_keyring_is_available)],
        ["isAvailableAsync", async function isAvailableAsync() {
            if (arguments.length !== 0) {
                throw new makeTypeError("isAvailableAsync takes no arguments");
            }
            return unwrap(await ops.op_vael_os_keyring_is_available_async());
        }],
        ["wipeSecret", function wipeSecret(bytes) {
            if (arguments.length !== 1) {
                throw new makeTypeError("wipeSecret takes exactly one argument");
            }
            unwrap(ops.op_vael_os_keyring_wipe_secret(bytes));
        }],
        ["getSecret", asyncOpt3(ops.op_vael_os_keyring_get_secret, "getSecret")],
        ["getSecretSync", syncOpt3(ops.op_vael_os_keyring_get_secret_sync, "getSecretSync")],
        ["getSecretString", asyncOpt3(ops.op_vael_os_keyring_get_secret_string, "getSecretString")],
        ["getSecretStringSync", syncOpt3(ops.op_vael_os_keyring_get_secret_string_sync, "getSecretStringSync")],
        ["saveSecret", asyncOpt4(ops.op_vael_os_keyring_save_secret, "saveSecret")],
        ["saveSecretSync", syncOpt4(ops.op_vael_os_keyring_save_secret_sync, "saveSecretSync")],
        ["removeSecret", asyncOpt3(ops.op_vael_os_keyring_remove_secret, "removeSecret")],
        ["removeSecretSync", syncOpt3(ops.op_vael_os_keyring_remove_secret_sync, "removeSecretSync")],
        ["listSecrets", asyncOpt12(ops.op_vael_os_keyring_list_secrets, "listSecrets")],
        ["listSecretsSync", syncOpt12(ops.op_vael_os_keyring_list_secrets_sync, "listSecretsSync")],
        ["listAccounts", asyncOpt2(ops.op_vael_os_keyring_list_accounts, "listAccounts")],
        ["listAccountsSync", syncOpt2(ops.op_vael_os_keyring_list_accounts_sync, "listAccountsSync")],
    ]);

    const serviceMod = freezeNullMod([
        ["isAvailable", avail(ops.op_vael_os_service_is_available)],
        ["list", asyncOpt1(ops.op_vael_os_service_list, "list")],
        ["listSync", syncOpt1(ops.op_vael_os_service_list_sync, "listSync")],
        ["status", async2(ops.op_vael_os_service_status, "status")],
        ["statusSync", sync2(ops.op_vael_os_service_status_sync, "statusSync")],
        ["isActive", async2(ops.op_vael_os_service_is_active, "isActive")],
        ["isActiveSync", sync2(ops.op_vael_os_service_is_active_sync, "isActiveSync")],
        ["isEnabled", async2(ops.op_vael_os_service_is_enabled, "isEnabled")],
        ["isEnabledSync", sync2(ops.op_vael_os_service_is_enabled_sync, "isEnabledSync")],
        ["start", async2(ops.op_vael_os_service_start, "start")],
        ["startSync", sync2(ops.op_vael_os_service_start_sync, "startSync")],
        ["stop", async2(ops.op_vael_os_service_stop, "stop")],
        ["stopSync", sync2(ops.op_vael_os_service_stop_sync, "stopSync")],
        ["restart", async2(ops.op_vael_os_service_restart, "restart")],
        ["restartSync", sync2(ops.op_vael_os_service_restart_sync, "restartSync")],
        ["reload", async2(ops.op_vael_os_service_reload, "reload")],
        ["reloadSync", sync2(ops.op_vael_os_service_reload_sync, "reloadSync")],
        ["enable", async2(ops.op_vael_os_service_enable, "enable")],
        ["enableSync", sync2(ops.op_vael_os_service_enable_sync, "enableSync")],
        ["disable", async2(ops.op_vael_os_service_disable, "disable")],
        ["disableSync", sync2(ops.op_vael_os_service_disable_sync, "disableSync")],
    ]);

    return freezeNullMod([
        ["keyring", keyringMod],
        ["service", serviceMod],
    ]);
}
