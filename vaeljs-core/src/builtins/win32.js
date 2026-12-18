// The `vael:win32/*` built-in modules factory, evaluated inside `vael.js` only
// when the `vael-win32` Cargo feature is enabled.
function createVaelWin32(deps) {
    "use strict";

    const ops = deps.ops;
    const makeError = Error;
    const makeTypeError = TypeError;
    const makeRangeError = RangeError;
    const freeze = Object.freeze;
    const defineProperty = Object.defineProperty;
    const objectCreate = Object.create;
    const hasOwn = Object.hasOwn;
    const disposeSymbol = typeof Symbol.dispose === "symbol" ? Symbol.dispose : null;
    const regKeyToken = Symbol("RegistryKey");
    // Captured eagerly from bootstrap intrinsics (deps), never lazily
    // read from mutable globals/prototypes at call time.
    const FinalizationRegistryCtor = deps.FinalizationRegistry;
    const finalizationRegister =
        deps.registryRegister ??
        (typeof FinalizationRegistryCtor === "function"
            ? Function.prototype.call.bind(FinalizationRegistryCtor.prototype.register)
            : null);
    const finalizationUnregister =
        deps.registryUnregister ??
        (typeof FinalizationRegistryCtor === "function"
            ? Function.prototype.call.bind(FinalizationRegistryCtor.prototype.unregister)
            : null);
    const opRegKeyClose = ops.op_vael_win32_reg_key_close;
    const regKeyRegistry =
        typeof FinalizationRegistryCtor === "function"
            ? new FinalizationRegistryCtor((id) => {
                  try {
                      opRegKeyClose(id);
                  } catch {}
              })
            : null;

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

    // ---- vael:win32/cred ----
    const credMod = freezeNullMod([
        ["isAvailable", () => ops.op_vael_win32_cred_is_available()],
        ["getSecret", async1(ops.op_vael_win32_cred_get_secret, "getSecret")],
        ["getSecretSync", sync1(ops.op_vael_win32_cred_get_secret_sync, "getSecretSync")],
        ["getSecretString", async1(ops.op_vael_win32_cred_get_secret_string, "getSecretString")],
        ["getSecretStringSync", sync1(ops.op_vael_win32_cred_get_secret_string_sync, "getSecretStringSync")],
        ["saveSecret", async2(ops.op_vael_win32_cred_save_secret, "saveSecret")],
        ["saveSecretSync", sync2(ops.op_vael_win32_cred_save_secret_sync, "saveSecretSync")],
        ["removeSecret", async1(ops.op_vael_win32_cred_remove_secret, "removeSecret")],
        ["removeSecretSync", sync1(ops.op_vael_win32_cred_remove_secret_sync, "removeSecretSync")],
        ["listSecrets", asyncOpt1(ops.op_vael_win32_cred_list_secrets, "listSecrets")],
        ["listSecretsSync", syncOpt1(ops.op_vael_win32_cred_list_secrets_sync, "listSecretsSync")],
        ["listAccounts", async1(ops.op_vael_win32_cred_list_accounts, "listAccounts")],
        ["listAccountsSync", sync1(ops.op_vael_win32_cred_list_accounts_sync, "listAccountsSync")],
    ]);

    // ---- vael:win32/registry ----
    class RegistryKey {
        #id;
        #closed = false;
        #gcToken;

        constructor(id, token) {
            if (token !== regKeyToken) {
                throw new makeTypeError("RegistryKey cannot be constructed directly");
            }
            this.#id = id;
            this.#gcToken = objectCreate(null);
            // Shield against inherited `Object.prototype.then`
            // assimilation (async-returned keys are awaited):
            // own non-enumerable `then: undefined`, defined
            // before the freeze below.
            defineProperty(this, "then", {
                __proto__: null,
                value: undefined,
                writable: false,
                enumerable: false,
                configurable: false,
            });
            if (regKeyRegistry !== null && finalizationRegister !== null) {
                finalizationRegister(regKeyRegistry, this, id, this.#gcToken);
            }
            freeze(this);
        }

        get closed() {
            return this.#closed;
        }

        close() {
            if (arguments.length !== 0) {
                throw new makeTypeError("close takes no arguments");
            }
            if (!(#id in this)) {
                throw new makeTypeError("Invalid RegistryKey receiver");
            }
            if (this.#closed) {
                return;
            }
            this.#closed = true;
            if (regKeyRegistry !== null && finalizationUnregister !== null) {
                finalizationUnregister(regKeyRegistry, this.#gcToken);
            }
            opRegKeyClose(this.#id);
        }

        async getValue(name) {
            if (arguments.length > 1) {
                throw new makeTypeError("getValue takes at most 1 argument");
            }
            return unwrap(await ops.op_vael_win32_reg_key_get_value(this.#id, name));
        }

        getValueSync(name) {
            if (arguments.length > 1) {
                throw new makeTypeError("getValueSync takes at most 1 argument");
            }
            return unwrap(ops.op_vael_win32_reg_key_get_value_sync(this.#id, name));
        }

        async setValue(name, value) {
            if (arguments.length !== 2) {
                throw new makeTypeError("setValue takes 2 arguments");
            }
            return unwrap(await ops.op_vael_win32_reg_key_set_value(this.#id, name, value));
        }

        setValueSync(name, value) {
            if (arguments.length !== 2) {
                throw new makeTypeError("setValueSync takes 2 arguments");
            }
            return unwrap(ops.op_vael_win32_reg_key_set_value_sync(this.#id, name, value));
        }

        async deleteValue(name) {
            if (arguments.length > 1) {
                throw new makeTypeError("deleteValue takes at most 1 argument");
            }
            return unwrap(await ops.op_vael_win32_reg_key_delete_value(this.#id, name));
        }

        deleteValueSync(name) {
            if (arguments.length > 1) {
                throw new makeTypeError("deleteValueSync takes at most 1 argument");
            }
            return unwrap(ops.op_vael_win32_reg_key_delete_value_sync(this.#id, name));
        }

        async listKeys() {
            if (arguments.length !== 0) {
                throw new makeTypeError("listKeys takes no arguments");
            }
            return unwrap(await ops.op_vael_win32_reg_key_list_keys(this.#id));
        }

        listKeysSync() {
            if (arguments.length !== 0) {
                throw new makeTypeError("listKeysSync takes no arguments");
            }
            return unwrap(ops.op_vael_win32_reg_key_list_keys_sync(this.#id));
        }

        async listValues() {
            if (arguments.length !== 0) {
                throw new makeTypeError("listValues takes no arguments");
            }
            return unwrap(await ops.op_vael_win32_reg_key_list_values(this.#id));
        }

        listValuesSync() {
            if (arguments.length !== 0) {
                throw new makeTypeError("listValuesSync takes no arguments");
            }
            return unwrap(ops.op_vael_win32_reg_key_list_values_sync(this.#id));
        }

        async stat() {
            if (arguments.length !== 0) {
                throw new makeTypeError("stat takes no arguments");
            }
            return unwrap(await ops.op_vael_win32_reg_key_stat(this.#id));
        }

        statSync() {
            if (arguments.length !== 0) {
                throw new makeTypeError("statSync takes no arguments");
            }
            return unwrap(ops.op_vael_win32_reg_key_stat_sync(this.#id));
        }
    }
    if (disposeSymbol !== null) {
        defineProperty(RegistryKey.prototype, disposeSymbol, {
            __proto__: null,
            value: RegistryKey.prototype.close,
            writable: false,
            enumerable: false,
            configurable: false,
        });
    }
    freeze(RegistryKey.prototype);
    freeze(RegistryKey);

    // The native handle slot is guarded until wrapper construction
    // succeeds: if `new RegistryKey` (finalizer registration) or the
    // result freeze throws, the native handle is closed immediately
    // instead of leaking the slot.
    function makeRegistryKey(rid) {
        try {
            return new RegistryKey(rid, regKeyToken);
        } catch (e) {
            try {
                opRegKeyClose(rid);
            } catch {}
            throw e;
        }
    }

    function wrapCreateKeyResult(res) {
        const key = makeRegistryKey(res.rid);
        try {
            return freezeNullMod([
                ["key", key],
                ["created", res.created],
            ]);
        } catch (e) {
            try {
                key.close();
            } catch {}
            throw e;
        }
    }

    const registryMod = freezeNullMod([
        ["isAvailable", () => ops.op_vael_win32_reg_is_available()],
        ["parseRegistryPath", sync1(ops.op_vael_win32_reg_parse_path, "parseRegistryPath")],
        ["getValue", async function (root, subkey, name, options) {
            if (arguments.length < 2 || arguments.length > 4) {
                throw new makeTypeError("getValue takes 2 to 4 arguments");
            }
            return unwrap(await ops.op_vael_win32_reg_get_value(root, subkey, name, options));
        }],
        ["getValueSync", function (root, subkey, name, options) {
            if (arguments.length < 2 || arguments.length > 4) {
                throw new makeTypeError("getValueSync takes 2 to 4 arguments");
            }
            return unwrap(ops.op_vael_win32_reg_get_value_sync(root, subkey, name, options));
        }],
        ["setValue", async function (root, subkey, name, value, options) {
            if (arguments.length < 4 || arguments.length > 5) {
                throw new makeTypeError("setValue takes 4 or 5 arguments");
            }
            return unwrap(await ops.op_vael_win32_reg_set_value(root, subkey, name, value, options));
        }],
        ["setValueSync", function (root, subkey, name, value, options) {
            if (arguments.length < 4 || arguments.length > 5) {
                throw new makeTypeError("setValueSync takes 4 or 5 arguments");
            }
            return unwrap(ops.op_vael_win32_reg_set_value_sync(root, subkey, name, value, options));
        }],
        ["deleteValue", async function (root, subkey, name, options) {
            if (arguments.length < 2 || arguments.length > 4) {
                throw new makeTypeError("deleteValue takes 2 to 4 arguments");
            }
            return unwrap(await ops.op_vael_win32_reg_delete_value(root, subkey, name, options));
        }],
        ["deleteValueSync", function (root, subkey, name, options) {
            if (arguments.length < 2 || arguments.length > 4) {
                throw new makeTypeError("deleteValueSync takes 2 to 4 arguments");
            }
            return unwrap(ops.op_vael_win32_reg_delete_value_sync(root, subkey, name, options));
        }],
        ["deleteKey", asyncOpt3(ops.op_vael_win32_reg_delete_key, "deleteKey")],
        ["deleteKeySync", syncOpt3(ops.op_vael_win32_reg_delete_key_sync, "deleteKeySync")],
        ["deleteTree", asyncOpt3(ops.op_vael_win32_reg_delete_tree, "deleteTree")],
        ["deleteTreeSync", syncOpt3(ops.op_vael_win32_reg_delete_tree_sync, "deleteTreeSync")],
        ["listKeys", asyncOpt3(ops.op_vael_win32_reg_list_keys, "listKeys")],
        ["listKeysSync", syncOpt3(ops.op_vael_win32_reg_list_keys_sync, "listKeysSync")],
        ["listValues", asyncOpt3(ops.op_vael_win32_reg_list_values, "listValues")],
        ["listValuesSync", syncOpt3(ops.op_vael_win32_reg_list_values_sync, "listValuesSync")],
        ["statKey", asyncOpt3(ops.op_vael_win32_reg_stat_key, "statKey")],
        ["statKeySync", syncOpt3(ops.op_vael_win32_reg_stat_key_sync, "statKeySync")],
        ["openKey", async function (root, subkey, options) {
            if (arguments.length < 2 || arguments.length > 3) {
                throw new makeTypeError("openKey takes 2 or 3 arguments");
            }
            const rid = unwrap(await ops.op_vael_win32_reg_open_key(root, subkey, options));
            return makeRegistryKey(rid);
        }],
        ["openKeySync", function (root, subkey, options) {
            if (arguments.length < 2 || arguments.length > 3) {
                throw new makeTypeError("openKeySync takes 2 or 3 arguments");
            }
            const rid = unwrap(ops.op_vael_win32_reg_open_key_sync(root, subkey, options));
            return makeRegistryKey(rid);
        }],
        ["createKey", async function (root, subkey, options) {
            if (arguments.length < 2 || arguments.length > 3) {
                throw new makeTypeError("createKey takes 2 or 3 arguments");
            }
            return wrapCreateKeyResult(unwrap(await ops.op_vael_win32_reg_create_key(root, subkey, options)));
        }],
        ["createKeySync", function (root, subkey, options) {
            if (arguments.length < 2 || arguments.length > 3) {
                throw new makeTypeError("createKeySync takes 2 or 3 arguments");
            }
            return wrapCreateKeyResult(unwrap(ops.op_vael_win32_reg_create_key_sync(root, subkey, options)));
        }],
    ]);

    // ---- vael:win32/env ----
    const envMod = freezeNullMod([
        ["isAvailable", () => ops.op_vael_win32_env_is_available()],
        ["get", async2(ops.op_vael_win32_env_get, "get")],
        ["getSync", sync2(ops.op_vael_win32_env_get_sync, "getSync")],
        ["set", async function (scope, name, value) {
            if (arguments.length !== 3) {
                throw new makeTypeError("set takes 3 arguments");
            }
            return unwrap(await ops.op_vael_win32_env_set(scope, name, value));
        }],
        ["setSync", function (scope, name, value) {
            if (arguments.length !== 3) {
                throw new makeTypeError("setSync takes 3 arguments");
            }
            return unwrap(ops.op_vael_win32_env_set_sync(scope, name, value));
        }],
        ["setExpand", async function (scope, name, value) {
            if (arguments.length !== 3) {
                throw new makeTypeError("setExpand takes 3 arguments");
            }
            return unwrap(await ops.op_vael_win32_env_set_expand(scope, name, value));
        }],
        ["setExpandSync", function (scope, name, value) {
            if (arguments.length !== 3) {
                throw new makeTypeError("setExpandSync takes 3 arguments");
            }
            return unwrap(ops.op_vael_win32_env_set_expand_sync(scope, name, value));
        }],
        ["remove", async2(ops.op_vael_win32_env_remove, "remove")],
        ["removeSync", sync2(ops.op_vael_win32_env_remove_sync, "removeSync")],
        ["list", async1(ops.op_vael_win32_env_list, "list")],
        ["listSync", sync1(ops.op_vael_win32_env_list_sync, "listSync")],
        ["getPath", async1(ops.op_vael_win32_env_get_path, "getPath")],
        ["getPathSync", sync1(ops.op_vael_win32_env_get_path_sync, "getPathSync")],
        ["appendPath", async2(ops.op_vael_win32_env_append_path, "appendPath")],
        ["appendPathSync", sync2(ops.op_vael_win32_env_append_path_sync, "appendPathSync")],
        ["prependPath", async2(ops.op_vael_win32_env_prepend_path, "prependPath")],
        ["prependPathSync", sync2(ops.op_vael_win32_env_prepend_path_sync, "prependPathSync")],
        ["removePath", async2(ops.op_vael_win32_env_remove_path, "removePath")],
        ["removePathSync", sync2(ops.op_vael_win32_env_remove_path_sync, "removePathSync")],
        ["broadcastChange", asyncOpt1(ops.op_vael_win32_env_broadcast, "broadcastChange")],
        ["broadcastChangeSync", syncOpt1(ops.op_vael_win32_env_broadcast_sync, "broadcastChangeSync")],
    ]);

    // ---- vael:win32/pe ----
    const peMod = freezeNullMod([
        ["isAvailable", () => ops.op_vael_win32_pe_is_available()],
        ["canVerifySignature", () => ops.op_vael_win32_pe_can_verify_signature()],
        ["parseVersionInfo", sync1(ops.op_vael_win32_pe_parse, "parseVersionInfo")],
        ["readVersionInfo", async1(ops.op_vael_win32_pe_read, "readVersionInfo")],
        ["readVersionInfoSync", sync1(ops.op_vael_win32_pe_read_sync, "readVersionInfoSync")],
        ["verifySignature", asyncOpt2(ops.op_vael_win32_pe_verify, "verifySignature")],
        ["verifySignatureSync", syncOpt2(ops.op_vael_win32_pe_verify_sync, "verifySignatureSync")],
    ]);

    // ---- vael:win32/accounts ----
    const accountsMod = freezeNullMod([
        ["isAvailable", () => ops.op_vael_win32_acct_is_available()],
        ["listUsers", async0(ops.op_vael_win32_acct_list_users, "listUsers")],
        ["listUsersSync", sync0(ops.op_vael_win32_acct_list_users_sync, "listUsersSync")],
        ["getUser", async1(ops.op_vael_win32_acct_get_user, "getUser")],
        ["getUserSync", sync1(ops.op_vael_win32_acct_get_user_sync, "getUserSync")],
        ["createUser", async1(ops.op_vael_win32_acct_create_user, "createUser")],
        ["createUserSync", sync1(ops.op_vael_win32_acct_create_user_sync, "createUserSync")],
        ["updateUser", async2(ops.op_vael_win32_acct_update_user, "updateUser")],
        ["updateUserSync", sync2(ops.op_vael_win32_acct_update_user_sync, "updateUserSync")],
        ["deleteUser", async1(ops.op_vael_win32_acct_delete_user, "deleteUser")],
        ["deleteUserSync", sync1(ops.op_vael_win32_acct_delete_user_sync, "deleteUserSync")],
        ["listGroups", async0(ops.op_vael_win32_acct_list_groups, "listGroups")],
        ["listGroupsSync", sync0(ops.op_vael_win32_acct_list_groups_sync, "listGroupsSync")],
        ["getGroup", async1(ops.op_vael_win32_acct_get_group, "getGroup")],
        ["getGroupSync", sync1(ops.op_vael_win32_acct_get_group_sync, "getGroupSync")],
        ["createGroup", asyncOpt2(ops.op_vael_win32_acct_create_group, "createGroup")],
        ["createGroupSync", syncOpt2(ops.op_vael_win32_acct_create_group_sync, "createGroupSync")],
        ["deleteGroup", async1(ops.op_vael_win32_acct_delete_group, "deleteGroup")],
        ["deleteGroupSync", sync1(ops.op_vael_win32_acct_delete_group_sync, "deleteGroupSync")],
        ["listGroupMembers", async1(ops.op_vael_win32_acct_list_group_members, "listGroupMembers")],
        ["listGroupMembersSync", sync1(ops.op_vael_win32_acct_list_group_members_sync, "listGroupMembersSync")],
        ["addGroupMember", async2(ops.op_vael_win32_acct_add_group_member, "addGroupMember")],
        ["addGroupMemberSync", sync2(ops.op_vael_win32_acct_add_group_member_sync, "addGroupMemberSync")],
        ["removeGroupMember", async2(ops.op_vael_win32_acct_remove_group_member, "removeGroupMember")],
        ["removeGroupMemberSync", sync2(ops.op_vael_win32_acct_remove_group_member_sync, "removeGroupMemberSync")],
    ]);

    // ---- vael:win32/shortcut ----
    const shortcutMod = freezeNullMod([
        ["isAvailable", () => ops.op_vael_win32_shortcut_is_available()],
        ["create", async1(ops.op_vael_win32_shortcut_create, "create")],
        ["createSync", sync1(ops.op_vael_win32_shortcut_create_sync, "createSync")],
        ["read", async1(ops.op_vael_win32_shortcut_read, "read")],
        ["readSync", sync1(ops.op_vael_win32_shortcut_read_sync, "readSync")],
    ]);

    // ---- vael:win32/service ----
    const serviceMod = freezeNullMod([
        ["isAvailable", () => ops.op_vael_win32_svc_is_available()],
        ["list", async0(ops.op_vael_win32_svc_list, "list")],
        ["listSync", sync0(ops.op_vael_win32_svc_list_sync, "listSync")],
        ["status", async1(ops.op_vael_win32_svc_status, "status")],
        ["statusSync", sync1(ops.op_vael_win32_svc_status_sync, "statusSync")],
        ["config", async1(ops.op_vael_win32_svc_config, "config")],
        ["configSync", sync1(ops.op_vael_win32_svc_config_sync, "configSync")],
        ["start", asyncOpt2(ops.op_vael_win32_svc_start, "start")],
        ["startSync", syncOpt2(ops.op_vael_win32_svc_start_sync, "startSync")],
        ["stop", async1(ops.op_vael_win32_svc_stop, "stop")],
        ["stopSync", sync1(ops.op_vael_win32_svc_stop_sync, "stopSync")],
        ["restart", asyncOpt2(ops.op_vael_win32_svc_restart, "restart")],
        ["restartSync", syncOpt2(ops.op_vael_win32_svc_restart_sync, "restartSync")],
        ["create", async1(ops.op_vael_win32_svc_create, "create")],
        ["createSync", sync1(ops.op_vael_win32_svc_create_sync, "createSync")],
        ["deleteService", async1(ops.op_vael_win32_svc_delete, "deleteService")],
        ["deleteServiceSync", sync1(ops.op_vael_win32_svc_delete_sync, "deleteServiceSync")],
        ["setStartType", async2(ops.op_vael_win32_svc_set_start_type, "setStartType")],
        ["setStartTypeSync", sync2(ops.op_vael_win32_svc_set_start_type_sync, "setStartTypeSync")],
        ["waitForState", asyncOpt3(ops.op_vael_win32_svc_wait_for_state, "waitForState")],
        ["waitForStateSync", syncOpt3(ops.op_vael_win32_svc_wait_for_state_sync, "waitForStateSync")],
    ]);

    // ---- vael:win32/scheduler ----
    const schedulerMod = freezeNullMod([
        ["isAvailable", () => ops.op_vael_win32_sched_is_available()],
        ["buildTaskXml", sync1(ops.op_vael_win32_sched_build_xml, "buildTaskXml")],
        ["parseTaskXml", sync2(ops.op_vael_win32_sched_parse_xml, "parseTaskXml")],
        ["list", async0(ops.op_vael_win32_sched_list, "list")],
        ["listSync", sync0(ops.op_vael_win32_sched_list_sync, "listSync")],
        ["get", async1(ops.op_vael_win32_sched_get, "get")],
        ["getSync", sync1(ops.op_vael_win32_sched_get_sync, "getSync")],
        ["register", asyncOpt2(ops.op_vael_win32_sched_register, "register")],
        ["registerSync", syncOpt2(ops.op_vael_win32_sched_register_sync, "registerSync")],
        ["registerXml", asyncOpt3(ops.op_vael_win32_sched_register_xml, "registerXml")],
        ["registerXmlSync", syncOpt3(ops.op_vael_win32_sched_register_xml_sync, "registerXmlSync")],
        ["deleteTask", async1(ops.op_vael_win32_sched_delete, "deleteTask")],
        ["deleteTaskSync", sync1(ops.op_vael_win32_sched_delete_sync, "deleteTaskSync")],
        ["run", async1(ops.op_vael_win32_sched_run, "run")],
        ["runSync", sync1(ops.op_vael_win32_sched_run_sync, "runSync")],
        ["stop", async1(ops.op_vael_win32_sched_stop, "stop")],
        ["stopSync", sync1(ops.op_vael_win32_sched_stop_sync, "stopSync")],
        ["setEnabled", async2(ops.op_vael_win32_sched_set_enabled, "setEnabled")],
        ["setEnabledSync", sync2(ops.op_vael_win32_sched_set_enabled_sync, "setEnabledSync")],
    ]);

    return freezeNullMod([
        ["cred", credMod],
        ["registry", registryMod],
        ["env", envMod],
        ["pe", peMod],
        ["accounts", accountsMod],
        ["shortcut", shortcutMod],
        ["service", serviceMod],
        ["scheduler", schedulerMod],
    ]);
}
