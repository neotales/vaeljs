// The `vael:dotenv` built-in module factory, evaluated inside `vael.js` only
// when the `vael-dotenv` Cargo feature is enabled.
function createVaelDotenv(deps) {
    "use strict";

    const ops = deps.ops;
    const envMod = deps.env;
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
    const hasOwn = Object.hasOwn;
    const arrayIsArray = Array.isArray;
    const jsonParse = JSON.parse;
    const jsonStringify = JSON.stringify;
    const finalizationRegister = Function.prototype.call.bind(
        FinalizationRegistry.prototype.register,
    );
    const docRegistry = new FinalizationRegistry((id) => {
        opDocRelease(id);
    });
    const docToken = Symbol("vaeljs.dotenv.DotenvDocument");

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

    function requirePlainObject(val, msg) {
        if (typeof val !== "object" || val === null || arrayIsArray(val)) {
            throw new makeTypeError(msg);
        }
    }

    function collectStringRecord(obj, allowUndefined, fnName) {
        requirePlainObject(obj, `${fnName} expects an object`);
        const keys = objectKeys(obj);
        const out = neutralizeToJson([]);
        for (let i = 0; i < keys.length; i += 1) {
            const k = keys[i];
            const v = obj[k];
            if (v === undefined && allowUndefined) continue;
            if (typeof v !== "string") {
                throw new makeTypeError(`${fnName} values must be strings`);
            }
            out.push(neutralizeToJson([k, v]));
        }
        return out;
    }

    /**
     * Source-preserving dotenv document holding ordered nodes, comments,
     * quoting styles, and key-value assignments.
     */
    class DotenvDocument {
        #id;

        constructor(token, id) {
            if (token === docToken) {
                this.#id = id;
            } else if (arguments.length === 0) {
                this.#id = unwrapValue(opDocCreate());
            } else {
                throw new makeTypeError("DotenvDocument constructor takes no arguments");
            }
            finalizationRegister(docRegistry, this, this.#id);
            freeze(this);
        }

        get length() {
            return unwrapValue(opDocLength(this.#id));
        }

        get source() {
            return unwrapValue(opDocSource(this.#id));
        }

        at(index) {
            const raw = unwrapValue(opDocAt(this.#id, index));
            return raw === undefined ? undefined : jsonParse(raw);
        }

        nodes() {
            return jsonParse(unwrapValue(opDocNodes(this.#id)));
        }

        toArray() {
            return this.nodes();
        }

        get(key) {
            return unwrapValue(opDocGet(this.#id, key));
        }

        has(key) {
            return unwrapValue(opDocHas(this.#id, key));
        }

        set(key, value) {
            unwrapUnit(opDocSet(this.#id, key, value));
            return this;
        }

        remove(key) {
            return unwrapValue(opDocRemove(this.#id, key));
        }

        keys() {
            return unwrapValue(opDocKeys(this.#id));
        }

        comments() {
            return unwrapValue(opDocComments(this.#id));
        }

        addBlank() {
            unwrapUnit(opDocAddBlank(this.#id));
            return this;
        }

        addComment(text) {
            unwrapUnit(opDocAddComment(this.#id, text));
            return this;
        }

        addInlineComment(text) {
            unwrapUnit(opDocAddInlineComment(this.#id, text));
            return this;
        }

        addVariable(key, value) {
            unwrapUnit(opDocAddVariable(this.#id, key, value));
            return this;
        }

        addExportedVariable(key, value) {
            unwrapUnit(opDocAddExportedVariable(this.#id, key, value));
            return this;
        }

        merge(other) {
            if (!(other instanceof DotenvDocument)) {
                throw new makeTypeError("other must be a DotenvDocument");
            }
            unwrapUnit(opDocMerge(this.#id, other.#id));
            return this;
        }

        firstInvalid() {
            const raw = unwrapValue(opDocFirstInvalid(this.#id));
            return raw === undefined ? undefined : jsonParse(raw);
        }

        toObject() {
            return pairsToObject(jsonParse(unwrapValue(opDocToPairs(this.#id))));
        }

        toString() {
            return unwrapValue(opDocToString(this.#id));
        }

        toExports() {
            return unwrapValue(opDocToExports(this.#id));
        }
    }
    freeze(DotenvDocument.prototype);
    freeze(DotenvDocument);

    function parse(content) {
        return pairsToObject(jsonParse(unwrapValue(opParse(content))));
    }

    function parseDocument(content) {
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
        const pairs = collectStringRecord(data, true, "stringify");
        return unwrapValue(opStringifyPairs(jsonStringify(pairs)));
    }

    function expand(data, options) {
        if (envMod === null) {
            throw new makeError("vael:dotenv expand requires vael:env to be enabled");
        }
        const entries = collectStringRecord(data, false, "expand");
        let userGet = null;
        let userSet = null;
        const forwardOpts = objectCreate(null);
        if (options !== undefined) {
            requirePlainObject(options, "options must be an object");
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
            }
            if (hasOwn(options, "unixAssignment")) {
                forwardOpts.unixAssignment = options.unixAssignment;
            }
            if (hasOwn(options, "commands")) {
                forwardOpts.commands = options.commands;
            }
        }

        const rawMap = new makeMap(entries);
        const expandedMap = new makeMap();
        const result = {};

        forwardOpts.get = (key) => {
            if (mapHas(expandedMap, key)) return mapGet(expandedMap, key);
            if (mapHas(rawMap, key)) return mapGet(rawMap, key);
            if (userGet !== null) return userGet(key);
            return envMod.get(key);
        };
        forwardOpts.set = (key, value) => {
            mapSet(expandedMap, key, value);
            if (userSet !== null) {
                userSet(key, value);
            } else {
                envMod.set(key, value);
            }
        };

        for (let i = 0; i < entries.length; i += 1) {
            const k = entries[i][0];
            const v = entries[i][1];
            const expanded = envMod.expand(v, forwardOpts);
            mapSet(expandedMap, k, expanded);
            defineOwn(result, k, expanded, true, true);
        }

        return result;
    }

    function load(source, options) {
        if (envMod === null) {
            throw new makeError("vael:dotenv load requires vael:env to be enabled");
        }
        let parsed;
        if (typeof source === "string") {
            parsed = parse(source);
        } else if (source instanceof DotenvDocument) {
            parsed = source.toObject();
        } else {
            const entries = collectStringRecord(source, false, "load");
            parsed = pairsToObject(entries);
        }

        let shouldExpand = true;
        let expandOpts;
        let shouldOverride = false;
        if (options !== undefined) {
            requirePlainObject(options, "options must be an object");
            if (hasOwn(options, "override") && options.override !== undefined) {
                if (typeof options.override !== "boolean") {
                    throw new makeTypeError("options.override must be a boolean");
                }
                shouldOverride = options.override;
            }
            if (hasOwn(options, "expand") && options.expand !== undefined) {
                if (typeof options.expand === "boolean") {
                    shouldExpand = options.expand;
                } else {
                    requirePlainObject(options.expand, "options.expand must be a boolean or object");
                    shouldExpand = true;
                    expandOpts = options.expand;
                }
            }
        }

        const finalData = shouldExpand ? expand(parsed, expandOpts) : parsed;
        const keys = objectKeys(finalData);
        for (let i = 0; i < keys.length; i += 1) {
            const k = keys[i];
            if (shouldOverride || !envMod.has(k)) {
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
