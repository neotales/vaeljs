// The `vael:darwin/*` built-in modules factory, evaluated inside `vael.js`
// only when the `vael-darwin` Cargo feature is enabled.
function createVaelDarwin(deps) {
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

    const keychainMod = freezeNullMod([
        ["isAvailable", avail(ops.op_vael_darwin_keychain_is_available)],
        ["getSecret", asyncOpt3(ops.op_vael_darwin_keychain_get_secret, "getSecret")],
        ["getSecretSync", syncOpt3(ops.op_vael_darwin_keychain_get_secret_sync, "getSecretSync")],
        ["getSecretString", asyncOpt3(ops.op_vael_darwin_keychain_get_secret_string, "getSecretString")],
        ["getSecretStringSync", syncOpt3(ops.op_vael_darwin_keychain_get_secret_string_sync, "getSecretStringSync")],
        ["saveSecret", asyncOpt4(ops.op_vael_darwin_keychain_save_secret, "saveSecret")],
        ["saveSecretSync", syncOpt4(ops.op_vael_darwin_keychain_save_secret_sync, "saveSecretSync")],
        ["removeSecret", asyncOpt3(ops.op_vael_darwin_keychain_remove_secret, "removeSecret")],
        ["removeSecretSync", syncOpt3(ops.op_vael_darwin_keychain_remove_secret_sync, "removeSecretSync")],
        ["listSecrets", asyncOpt12(ops.op_vael_darwin_keychain_list_secrets, "listSecrets")],
        ["listSecretsSync", syncOpt12(ops.op_vael_darwin_keychain_list_secrets_sync, "listSecretsSync")],
        ["listAccounts", asyncOpt2(ops.op_vael_darwin_keychain_list_accounts, "listAccounts")],
        ["listAccountsSync", syncOpt2(ops.op_vael_darwin_keychain_list_accounts_sync, "listAccountsSync")],
    ]);

    const plistMod = freezeNullMod([
        ["isAvailable", avail(ops.op_vael_darwin_plist_is_available)],
        ["parse", sync1(ops.op_vael_darwin_plist_parse, "parse")],
        ["parseXml", sync1(ops.op_vael_darwin_plist_parse_xml, "parseXml")],
        ["parseBinary", sync1(ops.op_vael_darwin_plist_parse_binary, "parseBinary")],
        ["stringifyXml", sync1(ops.op_vael_darwin_plist_stringify_xml, "stringifyXml")],
        ["encodeBinary", sync1(ops.op_vael_darwin_plist_encode_binary, "encodeBinary")],
        ["readFile", async1(ops.op_vael_darwin_plist_read_file, "readFile")],
        ["readFileSync", sync1(ops.op_vael_darwin_plist_read_file_sync, "readFileSync")],
        ["writeXmlFile", async2(ops.op_vael_darwin_plist_write_xml_file, "writeXmlFile")],
        ["writeXmlFileSync", sync2(ops.op_vael_darwin_plist_write_xml_file_sync, "writeXmlFileSync")],
        ["writeBinaryFile", async2(ops.op_vael_darwin_plist_write_binary_file, "writeBinaryFile")],
        ["writeBinaryFileSync", sync2(ops.op_vael_darwin_plist_write_binary_file_sync, "writeBinaryFileSync")],
    ]);

    const launchdMod = freezeNullMod([
        ["isAvailable", avail(ops.op_vael_darwin_launchd_is_available)],
        ["list", asyncOpt1(ops.op_vael_darwin_launchd_list, "list")],
        ["listSync", syncOpt1(ops.op_vael_darwin_launchd_list_sync, "listSync")],
        ["status", async2(ops.op_vael_darwin_launchd_status, "status")],
        ["statusSync", sync2(ops.op_vael_darwin_launchd_status_sync, "statusSync")],
        ["bootstrap", async2(ops.op_vael_darwin_launchd_bootstrap, "bootstrap")],
        ["bootstrapSync", sync2(ops.op_vael_darwin_launchd_bootstrap_sync, "bootstrapSync")],
        ["bootout", async2(ops.op_vael_darwin_launchd_bootout, "bootout")],
        ["bootoutSync", sync2(ops.op_vael_darwin_launchd_bootout_sync, "bootoutSync")],
        ["kickstart", asyncOpt3(ops.op_vael_darwin_launchd_kickstart, "kickstart")],
        ["kickstartSync", syncOpt3(ops.op_vael_darwin_launchd_kickstart_sync, "kickstartSync")],
        ["enable", async2(ops.op_vael_darwin_launchd_enable, "enable")],
        ["enableSync", sync2(ops.op_vael_darwin_launchd_enable_sync, "enableSync")],
        ["disable", async2(ops.op_vael_darwin_launchd_disable, "disable")],
        ["disableSync", sync2(ops.op_vael_darwin_launchd_disable_sync, "disableSync")],
        ["renderPlist", sync1(ops.op_vael_darwin_launchd_render_plist, "renderPlist")],
        ["parseLaunchctlList", sync1(ops.op_vael_darwin_launchd_parse_list, "parseLaunchctlList")],
        ["parseLaunchctlPrint", sync2(ops.op_vael_darwin_launchd_parse_print, "parseLaunchctlPrint")],
    ]);

    return freezeNullMod([
        ["keychain", keychainMod],
        ["plist", plistMod],
        ["launchd", launchdMod],
    ]);
}
