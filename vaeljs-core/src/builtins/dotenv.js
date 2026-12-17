// The `vael:dotenv` built-in module factory, evaluated inside `vael.js` only
// when the `vael-dotenv` Cargo feature is enabled.
function createVaelDotenv(deps) {
    "use strict";

    const ops = deps.ops;
    const envMod = deps.env;
    const isBrandedExpandLimitError = deps.isExpandLimitError;
    const opParse = ops.op_vael_dotenv_parse;
    const opParseDocument = ops.op_vael_dotenv_parse_document;
    const opStringifyPairs = ops.op_vael_dotenv_stringify_pairs;
    const opDocCreate = ops.op_vael_dotenv_doc_create;
    const opDocLength = ops.op_vael_dotenv_doc_length;
    const opDocSource = ops.op_vael_dotenv_doc_source;
    const opDocAt = ops.op_vael_dotenv_doc_at;
    const opDocNodes = ops.op_vael_dotenv_doc_nodes;
    const opDocGet = ops.op_vael_dotenv_doc_get;
    const opDocHas = ops.op_vael_dotenv_doc_has;
    const opDocSet = ops.op_vael_dotenv_doc_set;
    const opDocRemove = ops.op_vael_dotenv_doc_remove;
    const opDocKeys = ops.op_vael_dotenv_doc_keys;
    const opDocComments = ops.op_vael_dotenv_doc_comments;
    const opDocAddBlank = ops.op_vael_dotenv_doc_add_blank;
    const opDocAddComment = ops.op_vael_dotenv_doc_add_comment;
    const opDocAddInlineComment = ops.op_vael_dotenv_doc_add_inline_comment;
    const opDocAddVariable = ops.op_vael_dotenv_doc_add_variable;
    const opDocAddExportedVariable = ops.op_vael_dotenv_doc_add_exported_variable;
    const opDocMerge = ops.op_vael_dotenv_doc_merge;
    const opDocFirstInvalid = ops.op_vael_dotenv_doc_first_invalid;
    const opDocToPairs = ops.op_vael_dotenv_doc_to_pairs;
    const opDocToString = ops.op_vael_dotenv_doc_to_string;
    const opDocToExports = ops.op_vael_dotenv_doc_to_exports;
    const opDocRelease = ops.op_vael_dotenv_doc_release;

    const makeError = Error;
    const makeTypeError = TypeError;
    const makeRangeError = RangeError;
    const makeMap = Map;
    const mapGet = Function.prototype.call.bind(Map.prototype.get);
    const mapSet = Function.prototype.call.bind(Map.prototype.set);
    const mapHas = Function.prototype.call.bind(Map.prototype.has);
    const freeze = Object.freeze;
    const defineProperty = Object.defineProperty;
    const objectCreate = Object.create;
    const objectKeys = Object.keys;
    const getOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
    const hostIsProxy =
        typeof ops.op_vael_console_is_proxy === "function"
            ? ops.op_vael_console_is_proxy
            : () => false;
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
    function chargeExpansion(totalState, text) {
        const bytes = utf8ByteLength(text);
        if (
            bytes > MAX_EXPANSION_VALUE_BYTES ||
            totalState.bytes + bytes > MAX_EXPANSION_TOTAL_BYTES
        ) {
            throw dotenvError(
                "VAEL_DOTENV_LIMIT",
                "dotenv expansion output exceeds the maximum size",
            );
        }
        totalState.bytes += bytes;
        return bytes;
    }
    const getPrototypeOf = Object.getPrototypeOf;
    const objectPrototype = Object.prototype;
    const hasOwn = Object.hasOwn;
    const arrayIsArray = Array.isArray;
    const jsonParse = JSON.parse;
    const jsonStringify = JSON.stringify;
    const stringCharCodeAt = Function.prototype.call.bind(String.prototype.charCodeAt);
    const stringToUpperCase = Function.prototype.call.bind(String.prototype.toUpperCase);
    const stringIndexOf = Function.prototype.call.bind(String.prototype.indexOf);
    const reflectApply = Reflect.apply;
    const finalizationRegister = Function.prototype.call.bind(
        FinalizationRegistry.prototype.register,
    );
    const finalizationUnregister = Function.prototype.call.bind(
        FinalizationRegistry.prototype.unregister,
    );
    const docRegistry = new FinalizationRegistry((id) => {
        opDocRelease(id);
    });
    const docToken = Symbol("vaeljs.dotenv.DotenvDocument");
    const disposeSymbol = typeof Symbol.dispose === "symbol" ? Symbol.dispose : null;

    const MAX_DOTENV_CONTENT_BYTES = 16 * 1024 * 1024;
    const MAX_EXPANSION_VALUE_BYTES = 1024 * 1024;
    const MAX_EXPANSION_TOTAL_BYTES = 8 * 1024 * 1024;
    const MAX_EXPANSION_DEPTH = 64;
    const DEFAULT_DENY_KEYS = [
        "PATH",
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        "LD_AUDIT",
        "LD_DEBUG",
        "LD_DEBUG_OUTPUT",
        "DYLD_INSERT_LIBRARIES",
        "DYLD_LIBRARY_PATH",
        "DYLD_FRAMEWORK_PATH",
        "DYLD_FALLBACK_LIBRARY_PATH",
        "BASH_ENV",
        "ENV",
        "IFS",
        "SHELLOPTS",
        "BASHOPTS",
        "CDPATH",
        "GLOBIGNORE",
        "PS4",
        "NODE_OPTIONS",
        "NODE_PATH",
        "PYTHONPATH",
        "PYTHONSTARTUP",
        "PERL5OPT",
        "PERL5LIB",
        "RUBYOPT",
        "RUBYLIB",
        "GCONV_PATH",
        "LOCPATH",
        "NLSPATH",
    ];
    const DEFAULT_DENY_PREFIXES = ["LD_", "DYLD_", "BASH_FUNC_"];

    function defineOwn(target, key, value, enumerable, writable) {
        defineProperty(target, key, {
            __proto__: null,
            value,
            writable,
            enumerable,
            configurable: true,
        });
    }

    function append(array, value) {
        defineOwn(array, array.length, value, true, true);
    }

    function contains(array, value) {
        for (let index = 0; index < array.length; index += 1) {
            if (array[index] === value) return true;
        }
        return false;
    }

    function neutralizeToJson(arr) {
        defineOwn(arr, "toJSON", undefined, false, true);
        return arr;
    }

    function dotenvError(code, message) {
        const error = new makeError(message);
        defineOwn(error, "code", code, true, true);
        return error;
    }

    function throwOutcome(outcome) {
        if (outcome.name === "RangeError") {
            throw new makeRangeError(outcome.message);
        }
        throw new makeTypeError(outcome.message);
    }

    function unwrapValue(outcome) {
        if (!outcome.ok) throwOutcome(outcome);
        return outcome.value;
    }

    function unwrapUnit(outcome) {
        if (!outcome.ok) throwOutcome(outcome);
    }

    function pairsToObject(pairs) {
        const out = {};
        for (let i = 0; i < pairs.length; i += 1) {
            defineOwn(out, pairs[i][0], pairs[i][1], true, true);
        }
        return out;
    }

    const getOwnPropertyNames = Object.getOwnPropertyNames;
    const getOwnPropertySymbols = Object.getOwnPropertySymbols;
    const ownHas = Function.prototype.call.bind(Object.prototype.hasOwnProperty);
    const arrayPrototype = Array.prototype;

    function rejectAccessor(val, key, msg) {
        const descriptor = getOwnPropertyDescriptor(val, key);
        if (
            descriptor !== undefined &&
            (ownHas(descriptor, "get") || ownHas(descriptor, "set"))
        ) {
            throw new makeTypeError(msg);
        }
    }

    function requirePlainObject(val, msg) {
        if (hostIsProxy(val) || typeof val !== "object" || val === null || arrayIsArray(val)) {
            throw new makeTypeError(msg);
        }
        const prototype = getPrototypeOf(val);
        if (prototype !== objectPrototype && prototype !== null) {
            throw new makeTypeError(msg);
        }
        const names = getOwnPropertyNames(val);
        const symbols = getOwnPropertySymbols(val);
        for (let index = 0; index < names.length; index += 1) {
            rejectAccessor(val, names[index], msg);
        }
        for (let index = 0; index < symbols.length; index += 1) {
            rejectAccessor(val, symbols[index], msg);
        }
    }

    function isAsciiAlpha(code) {
        return (code >= 65 && code <= 90) || (code >= 97 && code <= 122);
    }

    function isAsciiDigit(code) {
        return code >= 48 && code <= 57;
    }

    function isValidKeyKey(key) {
        if (typeof key !== "string" || key.length === 0) return false;
        const first = stringCharCodeAt(key, 0);
        if (!isAsciiAlpha(first) && first !== 95) return false;
        for (let index = 1; index < key.length; index += 1) {
            const code = stringCharCodeAt(key, index);
            if (!isAsciiAlpha(code) && !isAsciiDigit(code) && code !== 95) return false;
        }
        return true;
    }

    function validateKey(key, fnName) {
        if (!isValidKeyKey(key)) {
            throw new makeTypeError(
                `${fnName} keys must be valid environment variable names`,
            );
        }
    }

    function validateValue(value, fnName) {
        if (stringIndexOf(value, "\0") !== -1) {
            throw dotenvError(
                "VAEL_ENV_NUL_VALUE",
                `${fnName} value contains a NUL byte, which cannot be stored in the environment`,
            );
        }
    }

    function collectStringRecord(obj, allowUndefined, fnName, validateKeys) {
        requirePlainObject(obj, `${fnName} expects an object`);
        const keys = objectKeys(obj);
        const out = neutralizeToJson([]);
        let total = 0;
        for (let i = 0; i < keys.length; i += 1) {
            const k = keys[i];
            if (validateKeys) validateKey(k, fnName);
            const descriptor = getOwnPropertyDescriptor(obj, k);
            const v = descriptor && "value" in descriptor ? descriptor.value : undefined;
            if (v === undefined && allowUndefined) continue;
            if (typeof v !== "string") {
                throw new makeTypeError(`${fnName} values must be strings`);
            }
            total += k.length + v.length;
            if (total > MAX_DOTENV_CONTENT_BYTES) {
                throw new makeRangeError("dotenv data exceeds the maximum size");
            }
            append(out, neutralizeToJson([k, v]));
        }
        return out;
    }

    function defaultDenied(key) {
        const upper = stringToUpperCase(key);
        if (contains(DEFAULT_DENY_KEYS, upper)) return true;
        for (let index = 0; index < DEFAULT_DENY_PREFIXES.length; index += 1) {
            if (upper.length >= DEFAULT_DENY_PREFIXES[index].length &&
                stringIndexOf(upper, DEFAULT_DENY_PREFIXES[index]) === 0) {
                return true;
            }
        }
        return false;
    }

    function normalizeKeyList(value, name, optionsAllowed) {
        if (value === undefined) return null;
        if (!arrayIsArray(value)) {
            throw new makeTypeError(`${name} must be an array of strings`);
        }
        const out = [];
        for (let index = 0; index < value.length; index += 1) {
            if (!hasOwn(value, index) || typeof value[index] !== "string") {
                throw new makeTypeError(`${name} entries must be strings`);
            }
            append(out, value[index]);
        }
        return out;
    }

    function keyRefused(key, allow, deny) {
        if (deny !== null && contains(deny, key)) return true;
        if (allow !== null) return !contains(allow, key);
        return defaultDenied(key);
    }

    class DotenvDocument {
        #id;
        #closed = false;

        constructor(token, id) {
            if (token === docToken) {
                this.#id = id;
            } else if (arguments.length === 0) {
                this.#id = unwrapValue(opDocCreate());
            } else {
                throw new makeTypeError("DotenvDocument constructor takes no arguments");
            }
            finalizationRegister(docRegistry, this, this.#id, this);
            freeze(this);
        }

        #requireOpen() {
            if (this.#closed) {
                throw new makeTypeError("DotenvDocument is closed");
            }
        }

        get length() {
            this.#requireOpen();
            return unwrapValue(opDocLength(this.#id));
        }

        get source() {
            this.#requireOpen();
            return unwrapValue(opDocSource(this.#id));
        }

        get closed() {
            return this.#closed;
        }

        at(index) {
            this.#requireOpen();
            const raw = unwrapValue(opDocAt(this.#id, index));
            return raw === undefined ? undefined : jsonParse(raw);
        }

        nodes() {
            this.#requireOpen();
            return jsonParse(unwrapValue(opDocNodes(this.#id)));
        }

        toArray() {
            this.#requireOpen();
            return this.nodes();
        }

        get(key) {
            this.#requireOpen();
            return unwrapValue(opDocGet(this.#id, key));
        }

        has(key) {
            this.#requireOpen();
            return unwrapValue(opDocHas(this.#id, key));
        }

        set(key, value) {
            this.#requireOpen();
            validateKey(key, "DotenvDocument.set");
            if (typeof value !== "string") {
                throw new makeTypeError("DotenvDocument.set value must be a string");
            }
            unwrapUnit(opDocSet(this.#id, key, value));
            return this;
        }

        remove(key) {
            this.#requireOpen();
            return unwrapValue(opDocRemove(this.#id, key));
        }

        keys() {
            this.#requireOpen();
            return unwrapValue(opDocKeys(this.#id));
        }

        comments() {
            this.#requireOpen();
            return unwrapValue(opDocComments(this.#id));
        }

        addBlank() {
            this.#requireOpen();
            unwrapUnit(opDocAddBlank(this.#id));
            return this;
        }

        addComment(text) {
            this.#requireOpen();
            unwrapUnit(opDocAddComment(this.#id, text));
            return this;
        }

        addInlineComment(text) {
            this.#requireOpen();
            unwrapUnit(opDocAddInlineComment(this.#id, text));
            return this;
        }

        addVariable(key, value) {
            this.#requireOpen();
            validateKey(key, "DotenvDocument.addVariable");
            unwrapUnit(opDocAddVariable(this.#id, key, value));
            return this;
        }

        addExportedVariable(key, value) {
            this.#requireOpen();
            validateKey(key, "DotenvDocument.addExportedVariable");
            unwrapUnit(opDocAddExportedVariable(this.#id, key, value));
            return this;
        }

        merge(other) {
            this.#requireOpen();
            if (!(other instanceof DotenvDocument)) {
                throw new makeTypeError("other must be a DotenvDocument");
            }
            other.#requireOpen();
            unwrapUnit(opDocMerge(this.#id, other.#id));
            return this;
        }

        firstInvalid() {
            this.#requireOpen();
            const raw = unwrapValue(opDocFirstInvalid(this.#id));
            return raw === undefined ? undefined : jsonParse(raw);
        }

        toObject() {
            this.#requireOpen();
            return pairsToObject(jsonParse(unwrapValue(opDocToPairs(this.#id))));
        }

        toString() {
            this.#requireOpen();
            return unwrapValue(opDocToString(this.#id));
        }

        toExports() {
            this.#requireOpen();
            return unwrapValue(opDocToExports(this.#id));
        }

        close() {
            if (this.#closed) return;
            this.#closed = true;
            finalizationUnregister(docRegistry, this);
            opDocRelease(this.#id);
        }
    }
    if (disposeSymbol !== null) {
        defineProperty(DotenvDocument.prototype, disposeSymbol, {
            __proto__: null,
            value: function dispose() {
                this.close();
            },
            writable: false,
            enumerable: false,
            configurable: true,
        });
    }
    freeze(DotenvDocument.prototype);
    freeze(DotenvDocument);

    function parse(content) {
        if (typeof content !== "string") {
            throw new makeTypeError("content must be a string");
        }
        if (content.length > MAX_DOTENV_CONTENT_BYTES) {
            throw new makeRangeError("dotenv content exceeds the maximum size");
        }
        return pairsToObject(jsonParse(unwrapValue(opParse(content))));
    }

    function parseDocument(content) {
        if (typeof content !== "string") {
            throw new makeTypeError("content must be a string");
        }
        if (content.length > MAX_DOTENV_CONTENT_BYTES) {
            throw new makeRangeError("dotenv content exceeds the maximum size");
        }
        const id = unwrapValue(opParseDocument(content));
        return new DotenvDocument(docToken, id);
    }

    function stringifyDocument(document) {
        if (!(document instanceof DotenvDocument)) {
            throw new makeTypeError("document must be a DotenvDocument");
        }
        return document.toString();
    }

    function stringify(data) {
        if (data instanceof DotenvDocument) {
            return data.toString();
        }
        const pairs = collectStringRecord(data, true, "stringify", true);
        return unwrapValue(opStringifyPairs(jsonStringify(pairs)));
    }

    function isExpandLimitError(error) {
        return (
            typeof isBrandedExpandLimitError === "function" &&
            isBrandedExpandLimitError(error) === true
        );
    }

    function buildForwardOptions(options, rawMap, expandedMap, literalKeys, pendingWrites, userGet, userSet) {
        const totalState = { bytes: 0 };
        const forwardOpts = objectCreate(null);
        if (options !== undefined) {
            if (hasOwn(options, "windowsVariables")) {
                forwardOpts.windowsVariables = options.windowsVariables;
            }
            if (hasOwn(options, "unixAssignment")) {
                forwardOpts.unixAssignment = options.unixAssignment;
            }
            if (hasOwn(options, "commands")) {
                forwardOpts.commands = options.commands;
            }
        }
        function getKey(key, stack) {
            if (mapHas(expandedMap, key)) return mapGet(expandedMap, key);
            if (mapHas(rawMap, key)) {
                if (literalKeys !== null && mapHas(literalKeys, key)) {
                    return mapGet(rawMap, key);
                }
                return resolveKey(key, stack);
            }
            if (userGet !== null) return userGet(key);
            return envMod.get(key);
        }
        function resolveKey(key, stack) {
            if (mapHas(expandedMap, key)) return mapGet(expandedMap, key);
            if (literalKeys !== null && mapHas(literalKeys, key)) {
                return mapGet(rawMap, key);
            }
            if (stack.length >= MAX_EXPANSION_DEPTH) {
                throw dotenvError(
                    "VAEL_DOTENV_EXPAND_DEPTH",
                    `dotenv expansion nesting exceeds ${MAX_EXPANSION_DEPTH} levels`,
                );
            }
            if (contains(stack, key)) {
                throw dotenvError(
                    "VAEL_DOTENV_EXPAND_CYCLE",
                    `cyclic dotenv variable reference involving "${key}"`,
                );
            }
            const raw = mapGet(rawMap, key);
            if (raw === undefined) return undefined;
            const remaining = MAX_EXPANSION_TOTAL_BYTES - totalState.bytes;
            const cap = remaining < MAX_EXPANSION_VALUE_BYTES ? remaining : MAX_EXPANSION_VALUE_BYTES;
            if (utf8ByteLength(raw) > cap) {
                throw dotenvError(
                    "VAEL_DOTENV_LIMIT",
                    `dotenv value for "${key}" exceeds the maximum expansion size`,
                );
            }
            forwardOpts.byteBudget = cap;
            append(stack, key);
            let expanded;
            try {
                try {
                    expanded = envMod.expand(raw, forwardOpts);
                } catch (error) {
                    if (isExpandLimitError(error)) {
                        throw dotenvError(
                            "VAEL_DOTENV_LIMIT",
                            "dotenv expansion output exceeds the maximum size",
                        );
                    }
                    throw error;
                }
            } finally {
                stack.length = stack.length - 1;
            }
            if (typeof expanded !== "string") {
                throw dotenvError("VAEL_DOTENV_EXPAND_FAILED", "expansion did not return a string");
            }
            chargeExpansion(totalState, expanded);
            mapSet(expandedMap, key, expanded);
            return expanded;
        }
        forwardOpts.get = (key) => getKey(key, []);
        forwardOpts.set = (key, value) => {
            if (typeof value === "string") chargeExpansion(totalState, value);
            mapSet(expandedMap, key, value);
            if (pendingWrites !== null) {
                append(pendingWrites.entries, [key, value]);
                return;
            }
            if (userSet !== null) {
                userSet(key, value);
            } else {
                envMod.set(key, value);
            }
        };
        return { forwardOpts, resolveKey };
    }

    function parseExpandConfig(options, fnName) {
        let userGet = null;
        let userSet = null;
        let parsed = null;
        const forwardOpts = objectCreate(null);
        if (options !== undefined) {
            requirePlainObject(options, "options must be an object");
            parsed = objectCreate(null);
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
            if (hasOwn(options, "windowsVariables")) {
                forwardOpts.windowsVariables = options.windowsVariables;
                parsed.windowsVariables = options.windowsVariables;
            }
            if (hasOwn(options, "unixAssignment")) {
                forwardOpts.unixAssignment = options.unixAssignment;
                parsed.unixAssignment = options.unixAssignment;
            }
            if (hasOwn(options, "commands")) {
                forwardOpts.commands = options.commands;
                parsed.commands = options.commands;
            }
            if (hasOwn(options, "maxOutputBytes")) {
                throw new makeTypeError(`${fnName} option maxOutputBytes is not supported`);
            }
        }
        return { userGet, userSet, parsed };
    }

    function expandRecord(data, options, pendingWrites, literalKeys) {
        if (envMod == null) {
            throw new makeError("vael:dotenv expand requires vael:os/env to be enabled");
        }
        const entries = collectStringRecord(data, false, "expand", true);
        const { userGet, userSet, parsed } = parseExpandConfig(options, "expand");
        const rawMap = new makeMap(entries);
        const expandedMap = new makeMap();
        const result = {};
        const stack = [];
        const { forwardOpts, resolveKey } = buildForwardOptions(
            parsed === null ? undefined : parsed,
            rawMap,
            expandedMap,
            literalKeys,
            pendingWrites,
            userGet,
            userSet,
        );
        const opts = forwardOpts;
        opts.get = (key) => {
            if (mapHas(expandedMap, key)) return mapGet(expandedMap, key);
            if (mapHas(rawMap, key)) {
                if (literalKeys !== null && mapHas(literalKeys, key)) {
                    return mapGet(rawMap, key);
                }
                return resolveKey(key, stack);
            }
            if (userGet !== null) return userGet(key);
            return envMod.get(key);
        };
        if (pendingWrites !== null) pendingWrites.userSet = userSet;
        for (let i = 0; i < entries.length; i += 1) {
            const k = entries[i][0];
            const v = entries[i][1];
            let expanded;
            if (literalKeys !== null && mapHas(literalKeys, k)) {
                expanded = v;
            } else {
                expanded = resolveKey(k, stack);
            }
            if (expanded === undefined) expanded = "";
            defineOwn(result, k, expanded, true, true);
        }
        return result;
    }

    function ownData(obj, key) {
        const descriptor = getOwnPropertyDescriptor(obj, key);
        if (descriptor === undefined) return { present: false, value: undefined };
        if (ownHas(descriptor, "get") || ownHas(descriptor, "set") || !ownHas(descriptor, "value")) {
            throw new makeTypeError("options must not contain accessors");
        }
        return { present: true, value: descriptor.value };
    }

    function isCanonicalIndex(key, length) {
        if (typeof key !== "string" || key.length === 0) return false;
        if (key === "0") return length > 0;
        if (stringCharCodeAt(key, 0) === 48) return false;
        let value = 0;
        for (let index = 0; index < key.length; index += 1) {
            const code = stringCharCodeAt(key, index);
            if (code < 48 || code > 57) return false;
            value = value * 10 + (code - 48);
        }
        return value < length;
    }

    function snapshotStringList(value, name) {
        if (hostIsProxy(value) || !arrayIsArray(value)) {
            throw new makeTypeError(`${name} must be an array of strings`);
        }
        const prototype = getPrototypeOf(value);
        if (prototype !== arrayPrototype && prototype !== null) {
            throw new makeTypeError(`${name} must be an array of strings`);
        }
        const lengthData = ownData(value, "length");
        const length =
            lengthData.present && typeof lengthData.value === "number" ? lengthData.value >>> 0 : 0;
        const names = getOwnPropertyNames(value);
        for (let index = 0; index < names.length; index += 1) {
            const key = names[index];
            if (key === "length") continue;
            if (!isCanonicalIndex(key, length)) {
                throw new makeTypeError(`${name} must be an array of strings`);
            }
            ownData(value, key);
        }
        if (getOwnPropertySymbols(value).length > 0) {
            throw new makeTypeError(`${name} must be an array of strings`);
        }
        const copy = [];
        for (let index = 0; index < length; index += 1) {
            const data = ownData(value, String(index));
            if (!data.present || typeof data.value !== "string") {
                throw new makeTypeError(`${name} entries must be strings`);
            }
            append(copy, data.value);
        }
        return freeze(copy);
    }

    function snapshotAllowedList(value, name) {
        if (hostIsProxy(value) || !arrayIsArray(value)) {
            throw new makeTypeError(`${name} must be an array`);
        }
        const prototype = getPrototypeOf(value);
        if (prototype !== arrayPrototype && prototype !== null) {
            throw new makeTypeError(`${name} must be an array`);
        }
        const lengthData = ownData(value, "length");
        const length =
            lengthData.present && typeof lengthData.value === "number" ? lengthData.value >>> 0 : 0;
        const names = getOwnPropertyNames(value);
        for (let index = 0; index < names.length; index += 1) {
            const key = names[index];
            if (key === "length") continue;
            if (!isCanonicalIndex(key, length)) {
                throw new makeTypeError(`${name} must be an array`);
            }
            ownData(value, key);
        }
        if (getOwnPropertySymbols(value).length > 0) {
            throw new makeTypeError(`${name} must be an array`);
        }
        const copy = [];
        for (let index = 0; index < length; index += 1) {
            const data = ownData(value, String(index));
            if (!data.present) throw new makeTypeError(`${name} entries must be strings or string arrays`);
            if (typeof data.value === "string") {
                append(copy, data.value);
            } else {
                append(copy, snapshotStringList(data.value, name));
            }
        }
        return freeze(copy);
    }

    function snapshotCommands(commands, name) {
        if (commands === undefined || commands === null || commands === false || commands === true) {
            return commands;
        }
        if (hostIsProxy(commands) || typeof commands !== "object" || arrayIsArray(commands)) {
            throw new makeTypeError(`${name} must be a boolean or object`);
        }
        requirePlainObject(commands, `${name} must be a plain object`);
        const names = getOwnPropertyNames(commands);
        for (let index = 0; index < names.length; index += 1) {
            const field = names[index];
            if (
                field !== "enabled" &&
                field !== "allowed" &&
                field !== "shell" &&
                field !== "timeout" &&
                field !== "maxSize"
            ) {
                throw new makeTypeError(`${name} has unsupported field \`${field}\``);
            }
        }
        if (getOwnPropertySymbols(commands).length > 0) {
            throw new makeTypeError(`${name} must not contain symbol keys`);
        }
        const snap = objectCreate(null);
        const fields = ["enabled", "allowed", "shell", "timeout", "maxSize"];
        for (let index = 0; index < fields.length; index += 1) {
            const field = fields[index];
            const data = ownData(commands, field);
            if (!data.present || data.value === undefined) continue;
            if (field === "allowed") {
                defineOwn(snap, field, snapshotAllowedList(data.value, `${name}.allowed`), true, true);
            } else if (hostIsProxy(data.value)) {
                throw new makeTypeError(`${name}.${field} must not be a proxy`);
            } else if (field === "enabled" || field === "shell") {
                if (typeof data.value !== "boolean") {
                    throw new makeTypeError(`${name}.${field} must be a boolean`);
                }
                defineOwn(snap, field, data.value, true, true);
            } else if (field === "timeout" || field === "maxSize") {
                const max = field === "timeout" ? 86400000 : 67108864;
                if (typeof data.value !== "number" || (data.value | 0) !== data.value || data.value <= 0 || data.value > max) {
                    throw new makeRangeError(`${name}.${field} must be an integer between 1 and ${max}`);
                }
                defineOwn(snap, field, data.value, true, true);
            } else {
                defineOwn(snap, field, data.value, true, true);
            }
        }
        return freeze(snap);
    }

    function snapshotExpandValue(value) {
        if (value === undefined || value === null || typeof value === "boolean") return value;
        if (hostIsProxy(value) || typeof value !== "object" || arrayIsArray(value)) {
            throw new makeTypeError("options.expand must be a boolean or object");
        }
        requirePlainObject(value, "options.expand must be a boolean or object");
        const snap = objectCreate(null);
        const fields = ["get", "set", "windowsVariables", "unixAssignment", "commands"];
        for (let index = 0; index < fields.length; index += 1) {
            const field = fields[index];
            const data = ownData(value, field);
            if (!data.present) continue;
            if (field === "commands") {
                defineOwn(snap, field, snapshotCommands(data.value, "options.expand.commands"), true, true);
            } else if (typeof data.value === "function" || data.value === null || typeof data.value !== "object") {
                if (hostIsProxy(data.value)) throw new makeTypeError(`options.expand.${field} must not be a proxy`);
                defineOwn(snap, field, data.value, true, true);
            } else if (hostIsProxy(data.value)) {
                throw new makeTypeError(`options.expand.${field} must not be a proxy`);
            } else {
                defineOwn(snap, field, data.value, true, true);
            }
        }
        return freeze(snap);
    }

    function snapshotOptionValue(key, value) {
        if (key === "commands") return snapshotCommands(value, "options.commands");
        if ((key === "allow" || key === "deny") && value !== undefined) {
            return snapshotStringList(value, `options.${key}`);
        }
        if (key === "expand") return snapshotExpandValue(value);
        if (key === "env" && value !== null && typeof value === "object") {
            if (hostIsProxy(value)) throw new makeTypeError("options.env must not be a proxy");
            requirePlainObject(value, "options.env must be an object");
            const record = objectCreate(null);
            const names = getOwnPropertyNames(value);
            for (let index = 0; index < names.length; index += 1) {
                const data = ownData(value, names[index]);
                if (!data.present) continue;
                if (typeof data.value !== "string") {
                    throw new makeTypeError("options.env values must be strings");
                }
                defineOwn(record, names[index], data.value, true, true);
            }
            return freeze(record);
        }
        if (value !== null && (typeof value === "object" || typeof value === "function") && hostIsProxy(value)) {
            throw new makeTypeError(`options.${key} must not be a proxy`);
        }
        return value;
    }

    function snapshotExpandOptions(rawOptions) {
        if (rawOptions === undefined) return undefined;
        requirePlainObject(rawOptions, "options must be an object");
        if (getOwnPropertySymbols(rawOptions).length > 0) {
            throw new makeTypeError("options must not contain symbol keys");
        }
        const snap = objectCreate(null);
        const names = getOwnPropertyNames(rawOptions);
        for (let index = 0; index < names.length; index += 1) {
            const key = names[index];
            const data = ownData(rawOptions, key);
            if (!data.present) continue;
            defineOwn(snap, key, snapshotOptionValue(key, data.value), true, true);
        }
        return freeze(snap);
    }

    function expand(data, options) {
        return expandRecord(data, snapshotExpandOptions(options), null, null);
    }

    function validateLoadOptions(options) {
        let shouldExpand = true;
        let expandOpts;
        let shouldOverride = false;
        let allow = null;
        let deny = null;
        let strict = false;
        let onInvalid = null;
        if (options !== undefined) {
            requirePlainObject(options, "options must be an object");
            const keys = objectKeys(options);
            for (let index = 0; index < keys.length; index += 1) {
                const key = keys[index];
                if (
                    key !== "override" &&
                    key !== "expand" &&
                    key !== "allow" &&
                    key !== "deny" &&
                    key !== "strict" &&
                    key !== "onInvalid"
                ) {
                    throw new makeTypeError(`unknown load option \`${key}\``);
                }
            }
            if (hasOwn(options, "override") && options.override !== undefined) {
                if (typeof options.override !== "boolean") {
                    throw new makeTypeError("options.override must be a boolean");
                }
                shouldOverride = options.override;
            }
            if (hasOwn(options, "allow")) {
                allow = normalizeKeyList(options.allow, "options.allow", true);
            }
            if (hasOwn(options, "deny")) {
                deny = normalizeKeyList(options.deny, "options.deny", false);
            }
            if (hasOwn(options, "strict") && options.strict !== undefined) {
                if (typeof options.strict !== "boolean") {
                    throw new makeTypeError("options.strict must be a boolean");
                }
                strict = options.strict;
            }
            if (hasOwn(options, "onInvalid") && options.onInvalid !== undefined) {
                if (typeof options.onInvalid !== "function") {
                    throw new makeTypeError("options.onInvalid must be a function");
                }
                onInvalid = options.onInvalid;
            }
            if (hasOwn(options, "expand")) {
                const expandDescriptor = getOwnPropertyDescriptor(options, "expand");
                const expandValue =
                    expandDescriptor && "value" in expandDescriptor ? expandDescriptor.value : undefined;
                if (expandValue !== undefined) {
                    if (typeof expandValue === "boolean") {
                        shouldExpand = expandValue;
                        expandOpts = objectCreate(null);
                    } else {
                        requirePlainObject(expandValue, "options.expand must be a boolean or object");
                        shouldExpand = true;
                        expandOpts = objectCreate(null);
                        if (hasOwn(expandValue, "commands")) {
                            const commandsData = ownData(expandValue, "commands");
                            const commands = commandsData.present ? commandsData.value : undefined;
                            if (commands === true) {
                                throw dotenvError(
                                    "VAEL_DOTENV_COMMANDS_REQUIRE_ALLOWLIST",
                                    "load() requires an explicit expand.commands.allowed allowlist",
                                );
                            }
                            if (
                                commands !== undefined &&
                                commands !== null &&
                                typeof commands === "object" &&
                                !hostIsProxy(commands)
                            ) {
                                const commandsSnap = snapshotCommands(
                                    commands,
                                    "options.expand.commands",
                                );
                                const enabledData = ownData(commandsSnap, "enabled");
                                const allowedData = ownData(commandsSnap, "allowed");
                                const enabled = enabledData.present ? enabledData.value : undefined;
                                const allowed = allowedData.present ? allowedData.value : undefined;
                                if (enabled === true && !arrayIsArray(allowed)) {
                                    throw dotenvError(
                                        "VAEL_DOTENV_COMMANDS_REQUIRE_ALLOWLIST",
                                        "load() requires an explicit expand.commands.allowed allowlist",
                                    );
                                }
                                expandOpts.commands = commandsSnap;
                            } else if (commands !== undefined) {
                                expandOpts.commands = commands;
                            }
                        }
                    }
                }
            }
        }
        return { shouldExpand, expandOpts, shouldOverride, allow, deny, strict, onInvalid };
    }

    function recordFromNodes(nodes, strict, onInvalid) {
        const order = [];
        const values = new Map();
        const literalKeys = new Map();
        let firstInvalid = null;
        let invalidCount = 0;
        for (let index = 0; index < nodes.length; index += 1) {
            const node = nodes[index];
            if (node === null || typeof node !== "object") continue;
            if (node.kind === "invalid") {
                invalidCount += 1;
                const diagnostic = {
                    message: typeof node.message === "string" ? node.message : "invalid line",
                    span: node.span,
                };
                if (firstInvalid === null) firstInvalid = diagnostic;
                if (onInvalid !== null) onInvalid(diagnostic);
                continue;
            }
            if (node.kind !== "assignment") continue;
            const key = node.key;
            if (typeof key !== "string") continue;
            if (!mapHas(values, key)) append(order, key);
            mapSet(values, key, typeof node.value === "string" ? node.value : "");
            if (node.quote === "single" || node.quote === "raw") {
                mapSet(literalKeys, key, true);
            } else {
                literalKeys.delete(key);
            }
        }
        if (strict && invalidCount > 0) {
            throw dotenvError(
                "VAEL_DOTENV_SYNTAX",
                `dotenv source contains ${invalidCount} invalid line(s): ${
                    firstInvalid !== null ? firstInvalid.message : "invalid syntax"
                }`,
            );
        }
        return { order, values, literalKeys };
    }

    function load(source, options) {
        if (envMod == null) {
            throw new makeError("vael:dotenv load requires vael:os/env to be enabled");
        }
        const config = validateLoadOptions(snapshotExpandOptions(options));
        let order = [];
        let values = new Map();
        let literalKeys = null;
        if (typeof source === "string") {
            if (source.length > MAX_DOTENV_CONTENT_BYTES) {
                throw new makeRangeError("dotenv content exceeds the maximum size");
            }
            const doc = parseDocument(source);
            try {
                const nodes = doc.nodes();
                const parsed = recordFromNodes(nodes, config.strict, config.onInvalid);
                order = parsed.order;
                values = parsed.values;
                literalKeys = parsed.literalKeys;
            } finally {
                doc.close();
            }
        } else if (source instanceof DotenvDocument) {
            const nodes = source.nodes();
            const parsed = recordFromNodes(nodes, config.strict, config.onInvalid);
            order = parsed.order;
            values = parsed.values;
            literalKeys = parsed.literalKeys;
        } else {
            const entries = collectStringRecord(source, false, "load", true);
            values = new Map(entries);
            literalKeys = new Map();
            for (let index = 0; index < entries.length; index += 1) {
                append(order, entries[index][0]);
            }
        }

        const filtered = {};
        const filteredLiterals = new Map();
        const refused = [];
        for (let index = 0; index < order.length; index += 1) {
            const key = order[index];
            if (!isValidKeyKey(key)) {
                throw new makeTypeError("load keys must be valid environment variable names");
            }
            const value = mapGet(values, key);
            if (typeof value !== "string") {
                throw new makeTypeError("load values must be strings");
            }
            validateValue(value, "load");
            if (keyRefused(key, config.allow, config.deny)) {
                append(refused, key);
                continue;
            }
            defineOwn(filtered, key, value, true, true);
            if (literalKeys !== null && mapHas(literalKeys, key)) {
                mapSet(filteredLiterals, key, true);
            }
        }
        if (refused.length > 0) {
            throw dotenvError(
                "VAEL_DOTENV_KEY_REFUSED",
                `refusing to load restricted environment variable(s): ${refused.join(", ")}`,
            );
        }

        const pendingWrites = { entries: [], userSet: null };
        const finalData = config.shouldExpand
            ? expandRecord(filtered, config.expandOpts, pendingWrites, filteredLiterals)
            : filtered;
        const keys = objectKeys(finalData);
        // Validate every write (including deferred := assignments) before any
        // value reaches the host environment.
        for (let index = 0; index < pendingWrites.entries.length; index += 1) {
            const key = pendingWrites.entries[index][0];
            const value = pendingWrites.entries[index][1];
            validateKey(key, "load");
            if (typeof value !== "string") {
                throw new makeTypeError("load values must be strings");
            }
            validateValue(value, "load");
            if (keyRefused(key, config.allow, config.deny)) {
                throw dotenvError(
                    "VAEL_DOTENV_KEY_REFUSED",
                    `refusing to load restricted environment variable key "${key}"`,
                );
            }
        }
        for (let index = 0; index < keys.length; index += 1) {
            const key = keys[index];
            validateKey(key, "load");
            validateValue(finalData[key], "load");
        }
        const writeBudget = { bytes: 0 };
        for (let index = 0; index < pendingWrites.entries.length; index += 1) {
            const pendingValue = pendingWrites.entries[index][1];
            if (typeof pendingValue === "string") chargeExpansion(writeBudget, pendingValue);
        }
        for (let index = 0; index < keys.length; index += 1) {
            const written = finalData[keys[index]];
            if (typeof written === "string") chargeExpansion(writeBudget, written);
        }
        const userSet = pendingWrites.userSet;
        for (let index = 0; index < pendingWrites.entries.length; index += 1) {
            const key = pendingWrites.entries[index][0];
            const value = pendingWrites.entries[index][1];
            if (userSet !== null) userSet(key, value);
            else if (config.shouldOverride || !envMod.has(key)) envMod.set(key, value);
        }
        for (let i = 0; i < keys.length; i += 1) {
            const k = keys[i];
            if (config.shouldOverride || !envMod.has(k)) {
                envMod.set(k, finalData[k]);
            }
        }
        return finalData;
    }

    return freeze({
        parse,
        parseDocument,
        stringify,
        stringifyDocument,
        expand,
        load,
        DotenvDocument,
    });
}
