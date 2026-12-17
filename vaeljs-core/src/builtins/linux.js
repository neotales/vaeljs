// The `vael:linux/*` built-in modules factory, evaluated inside `vael.js` only
// when the `vael-linux` Cargo feature is enabled.
function createVaelLinux(deps) {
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

    function sync3(op, name) {
        return function (a, b, c) {
            if (arguments.length !== 3) {
                throw new makeTypeError(name + " takes 3 arguments");
            }
            return unwrap(op(a, b, c));
        };
    }

    function async3(op, name) {
        return async function (a, b, c) {
            if (arguments.length !== 3) {
                throw new makeTypeError(name + " takes 3 arguments");
            }
            return unwrap(await op(a, b, c));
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

    function sync4(op, name) {
        return function (a, b, c, d) {
            if (arguments.length !== 4) {
                throw new makeTypeError(name + " takes 4 arguments");
            }
            return unwrap(op(a, b, c, d));
        };
    }

    function async4(op, name) {
        return async function (a, b, c, d) {
            if (arguments.length !== 4) {
                throw new makeTypeError(name + " takes 4 arguments");
            }
            return unwrap(await op(a, b, c, d));
        };
    }

    const libsecretMod = freezeNullMod([
        ["isAvailable", avail(ops.op_vael_linux_libsecret_is_available)],
        ["isAvailableAsync", async0(ops.op_vael_linux_libsecret_probe_async, "isAvailableAsync")],
        ["probe", avail(ops.op_vael_linux_libsecret_probe)],
        ["getSecret", asyncOpt3(ops.op_vael_linux_libsecret_get_secret, "getSecret")],
        ["getSecretSync", syncOpt3(ops.op_vael_linux_libsecret_get_secret_sync, "getSecretSync")],
        ["getSecretString", asyncOpt3(ops.op_vael_linux_libsecret_get_secret_string, "getSecretString")],
        ["getSecretStringSync", syncOpt3(ops.op_vael_linux_libsecret_get_secret_string_sync, "getSecretStringSync")],
        ["saveSecret", asyncOpt4(ops.op_vael_linux_libsecret_save_secret, "saveSecret")],
        ["saveSecretSync", syncOpt4(ops.op_vael_linux_libsecret_save_secret_sync, "saveSecretSync")],
        ["removeSecret", asyncOpt3(ops.op_vael_linux_libsecret_remove_secret, "removeSecret")],
        ["removeSecretSync", syncOpt3(ops.op_vael_linux_libsecret_remove_secret_sync, "removeSecretSync")],
        ["listSecrets", asyncOpt12(ops.op_vael_linux_libsecret_list_secrets, "listSecrets")],
        ["listSecretsSync", syncOpt12(ops.op_vael_linux_libsecret_list_secrets_sync, "listSecretsSync")],
        ["listAccounts", asyncOpt2(ops.op_vael_linux_libsecret_list_accounts, "listAccounts")],
        ["listAccountsSync", syncOpt2(ops.op_vael_linux_libsecret_list_accounts_sync, "listAccountsSync")],
    ]);

    const keyringMod = freezeNullMod([
        ["isAvailable", avail(ops.op_vael_linux_keyring_is_available)],
        ["getSecret", async3(ops.op_vael_linux_keyring_get_secret, "getSecret")],
        ["getSecretSync", sync3(ops.op_vael_linux_keyring_get_secret_sync, "getSecretSync")],
        ["getSecretString", async3(ops.op_vael_linux_keyring_get_secret_string, "getSecretString")],
        ["getSecretStringSync", sync3(ops.op_vael_linux_keyring_get_secret_string_sync, "getSecretStringSync")],
        ["saveSecret", async4(ops.op_vael_linux_keyring_save_secret, "saveSecret")],
        ["saveSecretSync", sync4(ops.op_vael_linux_keyring_save_secret_sync, "saveSecretSync")],
        ["removeSecret", async3(ops.op_vael_linux_keyring_remove_secret, "removeSecret")],
        ["removeSecretSync", sync3(ops.op_vael_linux_keyring_remove_secret_sync, "removeSecretSync")],
        ["listKeys", async1(ops.op_vael_linux_keyring_list_keys, "listKeys")],
        ["listKeysSync", sync1(ops.op_vael_linux_keyring_list_keys_sync, "listKeysSync")],
        ["setKeyTimeout", async4(ops.op_vael_linux_keyring_set_timeout, "setKeyTimeout")],
        ["setKeyTimeoutSync", sync4(ops.op_vael_linux_keyring_set_timeout_sync, "setKeyTimeoutSync")],
    ]);

    const mountsMod = freezeNullMod([
        ["isAvailable", avail(ops.op_vael_linux_mounts_is_available)],
        ["list", async0(ops.op_vael_linux_mounts_list, "list")],
        ["listSync", sync0(ops.op_vael_linux_mounts_list_sync, "listSync")],
        ["findMount", async1(ops.op_vael_linux_mounts_find_mount, "findMount")],
        ["findMountSync", sync1(ops.op_vael_linux_mounts_find_mount_sync, "findMountSync")],
        ["parseMountinfo", sync1(ops.op_vael_linux_mounts_parse, "parseMountinfo")],
    ]);

    const systemdMod = freezeNullMod([
        ["isAvailable", avail(ops.op_vael_linux_systemd_is_available)],
        ["notify", async1(ops.op_vael_linux_systemd_notify, "notify")],
        ["notifySync", sync1(ops.op_vael_linux_systemd_notify_sync, "notifySync")],
        ["ready", async0(ops.op_vael_linux_systemd_ready, "ready")],
        ["readySync", sync0(ops.op_vael_linux_systemd_ready_sync, "readySync")],
        ["reloading", async0(ops.op_vael_linux_systemd_reloading, "reloading")],
        ["reloadingSync", sync0(ops.op_vael_linux_systemd_reloading_sync, "reloadingSync")],
        ["stopping", async0(ops.op_vael_linux_systemd_stopping, "stopping")],
        ["stoppingSync", sync0(ops.op_vael_linux_systemd_stopping_sync, "stoppingSync")],
        ["notifyStatus", async1(ops.op_vael_linux_systemd_notify_status, "notifyStatus")],
        ["notifyStatusSync", sync1(ops.op_vael_linux_systemd_notify_status_sync, "notifyStatusSync")],
        ["notifyRaw", async1(ops.op_vael_linux_systemd_notify_raw, "notifyRaw")],
        ["notifyRawSync", sync1(ops.op_vael_linux_systemd_notify_raw_sync, "notifyRawSync")],
        ["watchdog", async0(ops.op_vael_linux_systemd_watchdog, "watchdog")],
        ["watchdogSync", sync0(ops.op_vael_linux_systemd_watchdog_sync, "watchdogSync")],
        ["watchdogUsec", sync0(ops.op_vael_linux_systemd_watchdog_usec, "watchdogUsec")],
        ["list", asyncOpt2(ops.op_vael_linux_systemd_list, "list")],
        ["listSync", syncOpt2(ops.op_vael_linux_systemd_list_sync, "listSync")],
        ["unitStatus", asyncOpt3(ops.op_vael_linux_systemd_unit_status, "unitStatus")],
        ["unitStatusSync", syncOpt3(ops.op_vael_linux_systemd_unit_status_sync, "unitStatusSync")],
        ["isActive", asyncOpt3(ops.op_vael_linux_systemd_is_active, "isActive")],
        ["isActiveSync", syncOpt3(ops.op_vael_linux_systemd_is_active_sync, "isActiveSync")],
        ["isEnabled", asyncOpt3(ops.op_vael_linux_systemd_is_enabled, "isEnabled")],
        ["isEnabledSync", syncOpt3(ops.op_vael_linux_systemd_is_enabled_sync, "isEnabledSync")],
        ["start", asyncOpt3(ops.op_vael_linux_systemd_start, "start")],
        ["startSync", syncOpt3(ops.op_vael_linux_systemd_start_sync, "startSync")],
        ["stop", asyncOpt3(ops.op_vael_linux_systemd_stop, "stop")],
        ["stopSync", syncOpt3(ops.op_vael_linux_systemd_stop_sync, "stopSync")],
        ["restart", asyncOpt3(ops.op_vael_linux_systemd_restart, "restart")],
        ["restartSync", syncOpt3(ops.op_vael_linux_systemd_restart_sync, "restartSync")],
        ["reload", asyncOpt3(ops.op_vael_linux_systemd_reload, "reload")],
        ["reloadSync", syncOpt3(ops.op_vael_linux_systemd_reload_sync, "reloadSync")],
        ["enable", asyncOpt3(ops.op_vael_linux_systemd_enable, "enable")],
        ["enableSync", syncOpt3(ops.op_vael_linux_systemd_enable_sync, "enableSync")],
        ["disable", asyncOpt3(ops.op_vael_linux_systemd_disable, "disable")],
        ["disableSync", syncOpt3(ops.op_vael_linux_systemd_disable_sync, "disableSync")],
        ["daemonReload", asyncOpt2(ops.op_vael_linux_systemd_daemon_reload, "daemonReload")],
        ["daemonReloadSync", syncOpt2(ops.op_vael_linux_systemd_daemon_reload_sync, "daemonReloadSync")],
        ["parseSystemctlShow", sync1(ops.op_vael_linux_systemd_parse_show, "parseSystemctlShow")],
        ["parseSystemctlList", sync1(ops.op_vael_linux_systemd_parse_list, "parseSystemctlList")],
    ]);

    return freezeNullMod([
        ["libsecret", libsecretMod],
        ["keyring", keyringMod],
        ["mounts", mountsMod],
        ["systemd", systemdMod],
    ]);
}
