// The `vael:os/env` built-in module factory, evaluated inside `vael.js` only when
// the `vael-env` Cargo feature is enabled.
function createVaelEnv(deps) {
    "use strict";

    const ops = deps.ops;
    const opGet = ops.op_vael_env_get;
    const opSet = ops.op_vael_env_set;
    const opHas = ops.op_vael_env_has;
    const opRemove = ops.op_vael_env_remove;
    const opToObject = ops.op_vael_env_to_object;
    const opMerge = ops.op_vael_env_merge;
    const opUnion = ops.op_vael_env_union;
    const opHome = ops.op_vael_env_home;
    const opHostname = ops.op_vael_env_hostname;
    const opShell = ops.op_vael_env_shell;
    const opOs = ops.op_vael_env_os;
    const opUser = ops.op_vael_env_user;
    const opPath = ops.op_vael_env_path;
    const opSetPath = ops.op_vael_env_set_path;
    const opSplitPath = ops.op_vael_env_split_path;
    const opJoinPath = ops.op_vael_env_join_path;
    const opPrependPath = ops.op_vael_env_prepend_path;
    const opAppendPath = ops.op_vael_env_append_path;
    const opHasPath = ops.op_vael_env_has_path;
    const opRemovePath = ops.op_vael_env_remove_path;
    const opReplacePath = ops.op_vael_env_replace_path;
    const opParseTemplate = ops.op_vael_env_parse_template;
    const opExecCommandSync = ops.op_vael_env_exec_command_sync;
    const opExecCommandAsync = ops.op_vael_env_exec_command_async;
    const opDiffCreate = ops.op_vael_env_diff_create;
    const opDiffSet = ops.op_vael_env_diff_set;
    const opDiffUnset = ops.op_vael_env_diff_unset;
    const opDiffPathPrepend = ops.op_vael_env_diff_path_prepend;
    const opDiffPathAppend = ops.op_vael_env_diff_path_append;
    const opDiffRender = ops.op_vael_env_diff_render;
    const opDiffRelease = ops.op_vael_env_diff_release;

    const makeError = Error;
    const makeTypeError = TypeError;
    const makeRangeError = RangeError;
    const makeProxy = deps.Proxy;
    const makeRegExp = deps.RegExp;
    const freeze = Object.freeze;
    const defineProperty = Object.defineProperty;
    const objectCreate = Object.create;
    const objectKeys = Object.keys;
    const hasOwn = Object.hasOwn;
    const arrayIsArray = deps.arrayIsArray;
    const numberIsSafeInteger = deps.numberIsSafeInteger;
    const jsonParse = JSON.parse;
    const jsonStringify = JSON.stringify;
    const FinalizationRegistryCtor = deps.FinalizationRegistry;
    const finalizationRegister = Function.prototype.call.bind(
        FinalizationRegistryCtor.prototype.register,
    );
    const diffRegistry = new FinalizationRegistryCtor((id) => {
        opDiffRelease(id);
    });
    const MAX_COMMAND_TIMEOUT_MS = 86400000;
    const MAX_COMMAND_MAX_SIZE = 67108864;
    const DEFAULT_EXPAND_MAX_OUTPUT = 16 * 1024 * 1024;
    const MAX_EXPAND_MAX_OUTPUT = 64 * 1024 * 1024;
    const SYNC_COMMAND_TIMEOUT_MS = 1000;
    const MAX_SYNC_COMMAND_TIMEOUT_MS = 5000;
    const URL_LIKE_RE = makeRegExp("^[a-zA-Z][a-zA-Z0-9+.-]*://");

    function defineOwn(target, key, value, enumerable, writable) {
        defineProperty(target, key, {
            __proto__: null,
            value,
            writable,
            enumerable,
            configurable: true,
        });
    }

    function neutralizeToJson(arr) {
        defineOwn(arr, "toJSON", undefined, false, true);
        return arr;
    }

    const stringCharCodeAt = Function.prototype.call.bind(String.prototype.charCodeAt);

    function utf8ByteLength(text) {
        let bytes = 0;
        for (let index = 0; index < text.length; index += 1) {
            const code = stringCharCodeAt(text, index);
            if (code < 0x80) bytes += 1;
            else if (code < 0x800) bytes += 2;
            else if (code >= 0xd800 && code <= 0xdbff) {
                const next = index + 1 < text.length ? stringCharCodeAt(text, index + 1) : 0;
                if (next >= 0xdc00 && next <= 0xdfff) {
                    bytes += 4;
                    index += 1;
                } else bytes += 3;
            } else bytes += 3;
        }
        return bytes;
    }

    const markExpandLimitError = deps.markExpandLimitError;

    function expandLimitError() {
        const err = new makeRangeError("dotenv expansion output exceeds the maximum size");
        defineOwn(err, "code", "VAEL_ENV_EXPAND_LIMIT", true, true);
        if (typeof markExpandLimitError === "function") markExpandLimitError(err);
        return err;
    }

    function isHighSurrogate(code) {
        return code >= 0xd800 && code <= 0xdbff;
    }

    function isLowSurrogate(code) {
        return code >= 0xdc00 && code <= 0xdfff;
    }

    function utf8ByteLengthFrom(text, start) {
        let bytes = 0;
        for (let index = start; index < text.length; index += 1) {
            const code = stringCharCodeAt(text, index);
            if (code < 0x80) bytes += 1;
            else if (code < 0x800) bytes += 2;
            else if (code >= 0xd800 && code <= 0xdbff) {
                const next = index + 1 < text.length ? stringCharCodeAt(text, index + 1) : 0;
                if (next >= 0xdc00 && next <= 0xdfff) {
                    bytes += 4;
                    index += 1;
                } else bytes += 3;
            } else bytes += 3;
        }
        return bytes;
    }

    function chargeAppend(ctx, bytes) {
        const next = ctx.usedUtf8Bytes + bytes;
        if (
            ctx.byteBudget !== null &&
            ctx.byteBudget !== undefined &&
            next > ctx.byteBudget
        ) {
            throw ctx.outputCapCode === "VAEL_ENV_EXPAND_LIMIT" ? expandLimitError() : outputTooLarge();
        }
        ctx.usedUtf8Bytes = next < 0 ? 0 : next;
    }

    function appendFresh(acc, ctx, chunk) {
        const text = typeof chunk === "string" ? chunk : "";
        if (text.length === 0) return;
        // A high surrogate already charged as 3 plus a leading low surrogate (3)
        // is one UTF-8 scalar (4). Count the remainder from index 1 and add 1.
        const bytes =
            acc.lastWasHighSurrogate && isLowSurrogate(stringCharCodeAt(text, 0))
                ? utf8ByteLengthFrom(text, 1) + 1
                : utf8ByteLength(text);
        chargeAppend(ctx, bytes);
        acc.text += text;
        acc.lastWasHighSurrogate = isHighSurrogate(stringCharCodeAt(text, text.length - 1));
    }

    function defineOwnIndex(arr, idx, val) {
        defineProperty(arr, idx, {
            __proto__: null,
            value: val,
            writable: true,
            enumerable: true,
            configurable: true,
        });
        defineProperty(arr, "length", {
            __proto__: null,
            value: idx + 1,
            writable: true,
            enumerable: false,
            configurable: false,
        });
    }

    function adoptNested(acc, nested) {
        acc.text += nested.text;
        acc.lastWasHighSurrogate = nested.lastWasHighSurrogate;
    }

    function nestedUtf8Charge(inheritHigh, text) {
        if (text.length === 0) return 0;
        const bytes = utf8ByteLength(text);
        if (inheritHigh && isLowSurrogate(stringCharCodeAt(text, 0))) {
            return bytes >= 2 ? bytes - 2 : 0;
        }
        return bytes;
    }

    function unchargeNested(ctx, inheritHigh, text) {
        ctx.usedUtf8Bytes -= nestedUtf8Charge(inheritHigh, text);
        if (ctx.usedUtf8Bytes < 0) ctx.usedUtf8Bytes = 0;
    }

    /**
     * Error thrown when command substitution inside `expand` / `expandAsync`
     * fails the `commands.allowed` policy check.
     */
    class UnpermittedCommandError extends makeError {
        constructor(command, message) {
            super(message || "Command substitution is not permitted.");
            defineOwn(this, "name", "UnpermittedCommandError", false, true);
            defineOwn(this, "code", "VAEL_ENV_UNPERMITTED_COMMAND", true, false);
            defineOwn(this, "command", command, true, false);
        }
    }
    freeze(UnpermittedCommandError.prototype);
    freeze(UnpermittedCommandError);

    function throwOutcome(outcome) {
        if (outcome.name === "UnpermittedCommandError") {
            throw new UnpermittedCommandError(outcome.command, outcome.message);
        }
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

    function unwrapValue(outcome) {
        if (!outcome.ok) throwOutcome(outcome);
        return outcome.value;
    }

    function unwrapUnit(outcome) {
        if (!outcome.ok) throwOutcome(outcome);
    }

    function requireObject(val, msg) {
        if (typeof val !== "object" || val === null || arrayIsArray(val)) {
            throw new makeTypeError(msg);
        }
    }

    function collectEntries(values, fnName) {
        requireObject(values, `${fnName} expects an object`);
        const keys = objectKeys(values);
        const out = neutralizeToJson([]);
        for (let i = 0; i < keys.length; i += 1) {
            const k = keys[i];
            const v = values[k];
            if (v === undefined) {
                defineOwn(out, out.length, neutralizeToJson([k, null]), true, true);
            } else if (typeof v === "string") {
                defineOwn(out, out.length, neutralizeToJson([k, v]), true, true);
            } else {
                throw new makeTypeError(`${fnName} values must be string or undefined`);
            }
        }
        return out;
    }

    function parseAllowedList(rawAllowed) {
        if (!arrayIsArray(rawAllowed)) {
            throw new makeTypeError("commands.allowed must be an array");
        }
        const out = neutralizeToJson([]);
        let count = 0;
        for (let i = 0; i < rawAllowed.length; i += 1) {
            if (!hasOwn(rawAllowed, i)) {
                throw new makeTypeError("commands.allowed entries must be strings or string arrays");
            }
            const entry = rawAllowed[i];
            if (typeof entry === "string") {
                defineOwnIndex(out, count, entry);
                count += 1;
            } else if (arrayIsArray(entry)) {
                const prefix = neutralizeToJson([]);
                let prefixCount = 0;
                for (let j = 0; j < entry.length; j += 1) {
                    if (!hasOwn(entry, j) || typeof entry[j] !== "string") {
                        throw new makeTypeError("commands.allowed entries must be strings or string arrays");
                    }
                    defineOwnIndex(prefix, prefixCount, entry[j]);
                    prefixCount += 1;
                }
                defineOwnIndex(out, count, prefix);
                count += 1;
            } else {
                throw new makeTypeError("commands.allowed entries must be strings or string arrays");
            }
        }
        return out;
    }

    function parseCommandsOption(rawCommands) {
        if (rawCommands === undefined || rawCommands === false) {
            return {
                __proto__: null,
                enabled: false,
                allowed: null,
                shell: false,
                timeoutMs: 30000,
                timeoutExplicit: false,
                maxSize: 1048576,
            };
        }
        if (rawCommands === true) {
            return {
                __proto__: null,
                enabled: true,
                allowed: null,
                shell: false,
                timeoutMs: 30000,
                timeoutExplicit: false,
                maxSize: 1048576,
            };
        }
        if (typeof rawCommands !== "object" || rawCommands === null || arrayIsArray(rawCommands)) {
            throw new makeTypeError("options.commands must be a boolean or object");
        }
        let enabled = false;
        if (hasOwn(rawCommands, "enabled") && rawCommands.enabled !== undefined) {
            if (typeof rawCommands.enabled !== "boolean") {
                throw new makeTypeError("commands.enabled must be a boolean");
            }
            enabled = rawCommands.enabled;
        }
        let shell = false;
        if (hasOwn(rawCommands, "shell") && rawCommands.shell !== undefined) {
            if (typeof rawCommands.shell !== "boolean") {
                throw new makeTypeError("commands.shell must be a boolean");
            }
            shell = rawCommands.shell;
        }
        let allowed = null;
        if (hasOwn(rawCommands, "allowed") && rawCommands.allowed !== undefined) {
            allowed = parseAllowedList(rawCommands.allowed);
        }
        if (allowed !== null && shell) {
            throw new makeTypeError("command substitution cannot combine allowed with shell: true");
        }
        let timeoutMs = 30000;
        let timeoutExplicit = false;
        if (hasOwn(rawCommands, "timeout") && rawCommands.timeout !== undefined) {
            if (
                !numberIsSafeInteger(rawCommands.timeout) ||
                rawCommands.timeout <= 0 ||
                rawCommands.timeout > MAX_COMMAND_TIMEOUT_MS
            ) {
                throw new makeRangeError(
                    `commands.timeout must be an integer between 1 and ${MAX_COMMAND_TIMEOUT_MS}`,
                );
            }
            timeoutMs = rawCommands.timeout;
            timeoutExplicit = true;
        }
        let maxSize = 1048576;
        if (hasOwn(rawCommands, "maxSize") && rawCommands.maxSize !== undefined) {
            if (
                !numberIsSafeInteger(rawCommands.maxSize) ||
                rawCommands.maxSize <= 0 ||
                rawCommands.maxSize > MAX_COMMAND_MAX_SIZE
            ) {
                throw new makeRangeError(
                    `commands.maxSize must be an integer between 1 and ${MAX_COMMAND_MAX_SIZE}`,
                );
            }
            maxSize = rawCommands.maxSize;
        }
        return {
            __proto__: null,
            enabled,
            allowed,
            shell,
            timeoutMs,
            timeoutExplicit,
            maxSize,
        };
    }

    function syncCommandTimeout(commands) {
        if (!commands.timeoutExplicit) return SYNC_COMMAND_TIMEOUT_MS;
        return commands.timeoutMs > MAX_SYNC_COMMAND_TIMEOUT_MS
            ? MAX_SYNC_COMMAND_TIMEOUT_MS
            : commands.timeoutMs;
    }

    function outputTooLarge() {
        const err = new makeRangeError("expansion output exceeded maximum size");
        defineOwn(err, "code", "VAEL_ENV_OUTPUT_TOO_LARGE", true, true);
        return err;
    }

    function parseExpandOptions(options, allowProtocolHandler) {
        let userGet = null;
        let userSet = null;
        let windowsVariables = false;
        let unixAssignment = true;
        let protocolHandler = null;
        let rawCommands;
        let byteBudget = DEFAULT_EXPAND_MAX_OUTPUT;
        let outputCapCode = "VAEL_ENV_OUTPUT_TOO_LARGE";
        let timeoutExplicit = false;

        if (options !== undefined) {
            requireObject(options, "options must be an object");
            if (hasOwn(options, "get") && options.get !== undefined) {
                if (typeof options.get !== "function") {
                    throw new makeTypeError("options.get must be a function");
                }
                userGet = options.get;
            }
            if (hasOwn(options, "set") && options.set !== undefined) {
                if (typeof options.set !== "function") {
                    throw new makeTypeError("options.set must be a function");
                }
                userSet = options.set;
            }
            if (hasOwn(options, "windowsVariables") && options.windowsVariables !== undefined) {
                if (typeof options.windowsVariables !== "boolean") {
                    throw new makeTypeError("options.windowsVariables must be a boolean");
                }
                windowsVariables = options.windowsVariables;
            }
            if (hasOwn(options, "unixAssignment") && options.unixAssignment !== undefined) {
                if (typeof options.unixAssignment !== "boolean") {
                    throw new makeTypeError("options.unixAssignment must be a boolean");
                }
                unixAssignment = options.unixAssignment;
            }
            if (hasOwn(options, "commands")) {
                rawCommands = options.commands;
            }
            if (hasOwn(options, "maxOutputSize") && options.maxOutputSize !== undefined) {
                const budget = options.maxOutputSize;
                if (
                    typeof budget !== "number" ||
                    !numberIsSafeInteger(budget) ||
                    budget < 1 ||
                    budget > MAX_EXPAND_MAX_OUTPUT
                ) {
                    throw new makeRangeError(
                        "options.maxOutputSize must be a safe integer from 1 to 67108864",
                    );
                }
                byteBudget = budget;
                outputCapCode = "VAEL_ENV_OUTPUT_TOO_LARGE";
            } else if (hasOwn(options, "byteBudget") && options.byteBudget !== undefined) {
                const budget = options.byteBudget;
                if (
                    typeof budget !== "number" ||
                    !numberIsSafeInteger(budget) ||
                    budget < 1 ||
                    budget > MAX_EXPAND_MAX_OUTPUT
                ) {
                    throw new makeRangeError(
                        "options.byteBudget must be a safe integer from 1 to 67108864",
                    );
                }
                byteBudget = budget;
                outputCapCode = "VAEL_ENV_EXPAND_LIMIT";
            }
            if (allowProtocolHandler && hasOwn(options, "protocolHandler") && options.protocolHandler !== undefined) {
                if (typeof options.protocolHandler !== "function") {
                    throw new makeTypeError("options.protocolHandler must be a function");
                }
                protocolHandler = options.protocolHandler;
            }
        }

        const commands = parseCommandsOption(rawCommands);
        return {
            __proto__: null,
            userGet,
            userSet,
            windowsVariables,
            unixAssignment,
            commands,
            protocolHandler,
            byteBudget,
            outputCapCode,
            timeoutExplicit,
        };
    }

    // Nested operands inherit the parent's trailing high surrogate so a split
    // pair is credited before the shared budget check. The nested flag is
    // adopted afterwards; that boundary is not credited again.
    function evalNodesSync(nodes, ctx, trailingHighSurrogate) {
        const acc = { text: "", lastWasHighSurrogate: trailingHighSurrogate === true };
        for (let i = 0; i < nodes.length; i += 1) {
            const node = nodes[i];
            if (node.kind === "literal") {
                appendFresh(acc, ctx, node.text);
            } else if (node.kind === "winVar") {
                const v = ctx.readVar(node.name);
                if (v !== undefined) appendFresh(acc, ctx, v);
            } else if (node.kind === "var") {
                const val = ctx.readVar(node.name);
                const op = node.op;
                if (op === "plain") {
                    if (val !== undefined) appendFresh(acc, ctx, val);
                } else if (op === "defaultIfEmpty") {
                    if (val !== undefined && val !== "") {
                        appendFresh(acc, ctx, val);
                    } else {
                        adoptNested(acc, evalNodesSync(node.operand, ctx, acc.lastWasHighSurrogate));
                    }
                } else if (op === "defaultIfUnset") {
                    if (val !== undefined) {
                        appendFresh(acc, ctx, val);
                    } else {
                        adoptNested(acc, evalNodesSync(node.operand, ctx, acc.lastWasHighSurrogate));
                    }
                } else if (op === "assignIfEmpty") {
                    if (val !== undefined && val !== "") {
                        appendFresh(acc, ctx, val);
                    } else {
                        const nested = evalNodesSync(node.operand, ctx, acc.lastWasHighSurrogate);
                        if (ctx.unixAssignment) {
                            ctx.writeVar(node.name, nested.text);
                            ctx.extraEnv[node.name] = nested.text;
                        }
                        adoptNested(acc, nested);
                    }
                } else if (op === "assignIfUnset") {
                    if (val !== undefined) {
                        appendFresh(acc, ctx, val);
                    } else {
                        const nested = evalNodesSync(node.operand, ctx, acc.lastWasHighSurrogate);
                        if (ctx.unixAssignment) {
                            ctx.writeVar(node.name, nested.text);
                            ctx.extraEnv[node.name] = nested.text;
                        }
                        adoptNested(acc, nested);
                    }
                } else if (op === "errorIfEmpty") {
                    if (val !== undefined && val !== "") {
                        appendFresh(acc, ctx, val);
                    } else {
                        const msg = evalNodesSync(node.operand, ctx, false).text;
                        const err = new makeError(
                            msg === "" ? `${node.name}: parameter null or not set` : msg,
                        );
                        defineOwn(err, "code", "VAEL_ENV_REQUIRED", true, true);
                        throw err;
                    }
                } else if (op === "errorIfUnset") {
                    if (val !== undefined) {
                        appendFresh(acc, ctx, val);
                    } else {
                        const msg = evalNodesSync(node.operand, ctx, false).text;
                        const err = new makeError(
                            msg === "" ? `${node.name}: parameter not set` : msg,
                        );
                        defineOwn(err, "code", "VAEL_ENV_REQUIRED", true, true);
                        throw err;
                    }
                } else if (op === "altIfNonEmpty") {
                    if (val !== undefined && val !== "") {
                        adoptNested(acc, evalNodesSync(node.operand, ctx, acc.lastWasHighSurrogate));
                    }
                } else if (op === "altIfSet") {
                    if (val !== undefined) {
                        adoptNested(acc, evalNodesSync(node.operand, ctx, acc.lastWasHighSurrogate));
                    }
                }
            } else if (node.kind === "command") {
                const argv = neutralizeToJson([]);
                if (!ctx.commands.shell) {
                    for (let w = 0; w < node.words.length; w += 1) {
                        const segs = node.words[w];
                        let text = "";
                        for (let s = 0; s < segs.length; s += 1) {
                            const seg = segs[s];
                            if (seg.kind === "literal") {
                                chargeAppend(ctx, utf8ByteLength(seg.text));
                                text += seg.text;
                            } else {
                                text += evalNodesSync(seg.nodes, ctx, false).text;
                            }
                        }
                        defineOwnIndex(argv, argv.length, text);
                    }
                }
                const payload = jsonStringify({
                    __proto__: null,
                    argv,
                    raw: node.raw,
                    enabled: ctx.commands.enabled,
                    allowed: ctx.commands.allowed,
                    shell: ctx.commands.shell,
                    timeoutMs: syncCommandTimeout(ctx.commands),
                    maxSize: ctx.commands.maxSize,
                    extraEnv: ctx.extraEnv,
                });
                appendFresh(acc, ctx, unwrapValue(opExecCommandSync(payload)));
            }
        }
        return acc;
    }

    async function maybeResolveProtocol(val, key, protocolHandler) {
        if (val !== undefined && val !== "" && protocolHandler !== null && URL_LIKE_RE.test(val)) {
            const resolved = await protocolHandler(val, key);
            if (typeof resolved !== "string") {
                throw new makeTypeError("options.protocolHandler must return a string");
            }
            return resolved;
        }
        return val;
    }

    async function appendNestedAsync(acc, ctx, nodes, key) {
        const inheritHigh = acc.lastWasHighSurrogate;
        const nested = await evalNodesAsync(nodes, ctx, inheritHigh);
        const resolved = await maybeResolveProtocol(nested.text, key, ctx.protocolHandler);
        if (resolved !== nested.text) {
            unchargeNested(ctx, inheritHigh, nested.text);
            appendFresh(acc, ctx, resolved);
        } else {
            adoptNested(acc, nested);
        }
        return resolved;
    }

    async function evalNodesAsync(nodes, ctx, trailingHighSurrogate) {
        const acc = { text: "", lastWasHighSurrogate: trailingHighSurrogate === true };
        for (let i = 0; i < nodes.length; i += 1) {
            const node = nodes[i];
            if (node.kind === "literal") {
                appendFresh(acc, ctx, node.text);
            } else if (node.kind === "winVar") {
                const rawVal = await ctx.readVar(node.name);
                const v = await maybeResolveProtocol(rawVal, node.name, ctx.protocolHandler);
                if (v !== undefined) appendFresh(acc, ctx, v);
            } else if (node.kind === "var") {
                const rawVal = await ctx.readVar(node.name);
                const val = await maybeResolveProtocol(rawVal, node.name, ctx.protocolHandler);
                const op = node.op;
                if (op === "plain") {
                    if (val !== undefined) appendFresh(acc, ctx, val);
                } else if (op === "defaultIfEmpty") {
                    if (val !== undefined && val !== "") {
                        appendFresh(acc, ctx, val);
                    } else {
                        await appendNestedAsync(acc, ctx, node.operand, node.name);
                    }
                } else if (op === "defaultIfUnset") {
                    if (val !== undefined) {
                        appendFresh(acc, ctx, val);
                    } else {
                        await appendNestedAsync(acc, ctx, node.operand, node.name);
                    }
                } else if (op === "assignIfEmpty") {
                    if (val !== undefined && val !== "") {
                        appendFresh(acc, ctx, val);
                    } else {
                        const resolved = await appendNestedAsync(acc, ctx, node.operand, node.name);
                        if (ctx.unixAssignment) {
                            await ctx.writeVar(node.name, resolved);
                            ctx.extraEnv[node.name] = resolved;
                        }
                    }
                } else if (op === "assignIfUnset") {
                    if (val !== undefined) {
                        appendFresh(acc, ctx, val);
                    } else {
                        const resolved = await appendNestedAsync(acc, ctx, node.operand, node.name);
                        if (ctx.unixAssignment) {
                            await ctx.writeVar(node.name, resolved);
                            ctx.extraEnv[node.name] = resolved;
                        }
                    }
                } else if (op === "errorIfEmpty") {
                    if (val !== undefined && val !== "") {
                        appendFresh(acc, ctx, val);
                    } else {
                        const msg = (await evalNodesAsync(node.operand, ctx, false)).text;
                        const err = new makeError(
                            msg === "" ? `${node.name}: parameter null or not set` : msg,
                        );
                        defineOwn(err, "code", "VAEL_ENV_REQUIRED", true, true);
                        throw err;
                    }
                } else if (op === "errorIfUnset") {
                    if (val !== undefined) {
                        appendFresh(acc, ctx, val);
                    } else {
                        const msg = (await evalNodesAsync(node.operand, ctx, false)).text;
                        const err = new makeError(
                            msg === "" ? `${node.name}: parameter not set` : msg,
                        );
                        defineOwn(err, "code", "VAEL_ENV_REQUIRED", true, true);
                        throw err;
                    }
                } else if (op === "altIfNonEmpty") {
                    if (val !== undefined && val !== "") {
                        await appendNestedAsync(acc, ctx, node.operand, node.name);
                    }
                } else if (op === "altIfSet") {
                    if (val !== undefined) {
                        await appendNestedAsync(acc, ctx, node.operand, node.name);
                    }
                }
            } else if (node.kind === "command") {
                const argv = neutralizeToJson([]);
                if (!ctx.commands.shell) {
                    for (let w = 0; w < node.words.length; w += 1) {
                        const segs = node.words[w];
                        let text = "";
                        for (let s = 0; s < segs.length; s += 1) {
                            const seg = segs[s];
                            if (seg.kind === "literal") {
                                chargeAppend(ctx, utf8ByteLength(seg.text));
                                text += seg.text;
                            } else {
                                text += (await evalNodesAsync(seg.nodes, ctx, false)).text;
                            }
                        }
                        defineOwnIndex(argv, argv.length, text);
                    }
                }
                const payload = jsonStringify({
                    __proto__: null,
                    argv,
                    raw: node.raw,
                    enabled: ctx.commands.enabled,
                    allowed: ctx.commands.allowed,
                    shell: ctx.commands.shell,
                    timeoutMs: ctx.commands.timeoutMs,
                    maxSize: ctx.commands.maxSize,
                    extraEnv: ctx.extraEnv,
                });
                const outcome = jsonParse(await opExecCommandAsync(payload));
                appendFresh(acc, ctx, unwrapValue(outcome));
            }
        }
        return acc;
    }

    function get(key) {
        return unwrapValue(opGet(key));
    }

    function set(key, value) {
        unwrapUnit(opSet(key, value));
    }

    function has(key) {
        return unwrapValue(opHas(key));
    }

    function remove(key) {
        unwrapUnit(opRemove(key));
    }

    function toObject() {
        return unwrapValue(opToObject());
    }

    function merge(values) {
        const entries = collectEntries(values, "merge");
        unwrapUnit(opMerge(jsonStringify(entries)));
    }

    function union(values) {
        const entries = collectEntries(values, "union");
        unwrapUnit(opUnion(jsonStringify(entries)));
    }

    const proxy = new makeProxy(objectCreate(null), {
        get(_target, prop) {
            if (typeof prop === "symbol") return undefined;
            return get(prop);
        },
        set(_target, prop, value) {
            if (typeof prop === "symbol") return false;
            if (value === undefined) {
                remove(prop);
                return true;
            }
            set(prop, value);
            return true;
        },
        deleteProperty(_target, prop) {
            if (typeof prop === "symbol") return false;
            remove(prop);
            return true;
        },
        has(_target, prop) {
            if (typeof prop === "symbol") return false;
            return has(prop);
        },
        ownKeys() {
            return objectKeys(toObject());
        },
        getOwnPropertyDescriptor(_target, prop) {
            if (typeof prop === "symbol") return undefined;
            const value = get(prop);
            if (value === undefined) return undefined;
            return {
                __proto__: null,
                value,
                writable: true,
                enumerable: true,
                configurable: true,
            };
        },
    });

    function home() {
        return unwrapValue(opHome());
    }

    function hostname() {
        return unwrapValue(opHostname());
    }

    function shell() {
        return unwrapValue(opShell());
    }

    function os() {
        return unwrapValue(opOs());
    }

    function user() {
        return unwrapValue(opUser());
    }

    function path() {
        return unwrapValue(opPath());
    }

    function getPath() {
        return unwrapValue(opPath());
    }

    function setPath(value) {
        unwrapUnit(opSetPath(value));
    }

    function splitPath(value) {
        return unwrapValue(opSplitPath(value));
    }

    function joinPath(entries) {
        return unwrapValue(opJoinPath(entries));
    }

    function prependPath(entry) {
        unwrapUnit(opPrependPath(entry));
    }

    function appendPath(entry) {
        unwrapUnit(opAppendPath(entry));
    }

    function hasPath(entry) {
        return unwrapValue(opHasPath(entry));
    }

    function removePath(entry) {
        unwrapUnit(opRemovePath(entry));
    }

    function replacePath(oldEntry, newEntry) {
        unwrapUnit(opReplacePath(oldEntry, newEntry));
    }

    function expand(template, options) {
        if (typeof template !== "string") {
            throw new makeTypeError("template must be a string");
        }
        const opts = parseExpandOptions(options, false);
        const astJson = unwrapValue(
            opParseTemplate(template, opts.windowsVariables, opts.commands.enabled),
        );
        const ast = jsonParse(astJson);
        const extraEnv = objectCreate(null);
        const memo = objectCreate(null);
        const readVar = (name) => {
            if (opts.userGet !== null) {
                const v = opts.userGet(name);
                if (v !== undefined && typeof v !== "string") {
                    throw new makeTypeError("options.get must return string or undefined");
                }
                return v;
            }
            if (hasOwn(memo, name)) return memo[name];
            const value = get(name);
            memo[name] = value;
            return value;
        };
        const writeVar = (name, value) => {
            if (opts.userSet !== null) {
                opts.userSet(name, value);
                return;
            }
            set(name, value);
            memo[name] = value;
        };
        return evalNodesSync(ast, {
            __proto__: null,
            readVar,
            writeVar,
            unixAssignment: opts.unixAssignment,
            commands: opts.commands,
            extraEnv,
            byteBudget: opts.byteBudget,
            outputCapCode: opts.outputCapCode,
            usedUtf8Bytes: 0,
            produced: 0,
        }, false).text;
    }

    async function expandAsync(template, options) {
        if (typeof template !== "string") {
            throw new makeTypeError("template must be a string");
        }
        const opts = parseExpandOptions(options, true);
        const astJson = unwrapValue(
            opParseTemplate(template, opts.windowsVariables, opts.commands.enabled),
        );
        const ast = jsonParse(astJson);
        const extraEnv = objectCreate(null);
        const memo = objectCreate(null);
        const readVar = async (name) => {
            if (opts.userGet !== null) {
                const v = await opts.userGet(name);
                if (v !== undefined && typeof v !== "string") {
                    throw new makeTypeError("options.get must return string or undefined");
                }
                return v;
            }
            if (hasOwn(memo, name)) return memo[name];
            const value = get(name);
            memo[name] = value;
            return value;
        };
        const writeVar = async (name, value) => {
            if (opts.userSet !== null) {
                await opts.userSet(name, value);
                return;
            }
            set(name, value);
            memo[name] = value;
        };
        return (await evalNodesAsync(ast, {
            __proto__: null,
            readVar,
            writeVar,
            unixAssignment: opts.unixAssignment,
            commands: opts.commands,
            protocolHandler: opts.protocolHandler,
            extraEnv,
            byteBudget: opts.byteBudget,
            outputCapCode: opts.outputCapCode,
            usedUtf8Bytes: 0,
        }, false)).text;
    }

    /**
     * Reversible environment change builder rendering shell-escaped commands.
     */
    class EnvDiff {
        #id;

        constructor() {
            if (arguments.length !== 0) {
                throw new makeTypeError("EnvDiff constructor takes no arguments");
            }
            const id = unwrapValue(opDiffCreate());
            this.#id = id;
            finalizationRegister(diffRegistry, this, id);
            freeze(this);
        }

        set(key, value) {
            unwrapUnit(opDiffSet(this.#id, key, value));
            return this;
        }

        unset(key) {
            unwrapUnit(opDiffUnset(this.#id, key));
            return this;
        }

        pathPrepend(key, entry) {
            unwrapUnit(opDiffPathPrepend(this.#id, key, entry));
            return this;
        }

        pathAppend(key, entry) {
            unwrapUnit(opDiffPathAppend(this.#id, key, entry));
            return this;
        }

        render(shellName) {
            return unwrapValue(opDiffRender(this.#id, shellName));
        }
    }
    freeze(EnvDiff.prototype);
    freeze(EnvDiff);

    return freeze({
        get,
        set,
        has,
        remove,
        toObject,
        merge,
        union,
        proxy,
        home,
        hostname,
        shell,
        os,
        user,
        path,
        getPath,
        setPath,
        splitPath,
        joinPath,
        prependPath,
        appendPath,
        hasPath,
        removePath,
        replacePath,
        expand,
        expandAsync,
        EnvDiff,
        UnpermittedCommandError,
    });
}
