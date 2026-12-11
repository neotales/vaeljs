function createVaelDotenv(host) {
    "use strict";

    const envMod = host.env;
    const hostParse = host.parse;
    const hostParseDocument = host.parseDocument;
    const hostStringifyPairs = host.stringifyPairs;
    const hostDocCreate = host.docCreate;
    const hostDocLength = host.docLength;
    const hostDocSource = host.docSource;
    const hostDocAt = host.docAt;
    const hostDocNodes = host.docNodes;
    const hostDocGet = host.docGet;
    const hostDocHas = host.docHas;
    const hostDocSet = host.docSet;
    const hostDocRemove = host.docRemove;
    const hostDocKeys = host.docKeys;
    const hostDocComments = host.docComments;
    const hostDocAddBlank = host.docAddBlank;
    const hostDocAddComment = host.docAddComment;
    const hostDocAddInlineComment = host.docAddInlineComment;
    const hostDocAddVariable = host.docAddVariable;
    const hostDocAddExportedVariable = host.docAddExportedVariable;
    const hostDocMerge = host.docMerge;
    const hostDocFirstInvalid = host.docFirstInvalid;
    const hostDocToPairs = host.docToPairs;
    const hostDocToString = host.docToString;
    const hostDocToExports = host.docToExports;

    const makeError = Error;
    const makeTypeError = TypeError;
    const makeRangeError = RangeError;
    const makeMap = Map;
    const mapGet = Function.prototype.call.bind(Map.prototype.get);
    const mapSet = Function.prototype.call.bind(Map.prototype.set);
    const mapHas = Function.prototype.call.bind(Map.prototype.has);
    const freeze = typeof host.objectFreeze === "function" ? host.objectFreeze : Object.freeze;
    const defineProperty = Object.defineProperty;
    const objectCreate = Object.create;
    const objectKeys = Object.keys;
    const hasOwn = Object.hasOwn;
    const arrayIsArray = Array.isArray;
    const jsonParse = typeof host.jsonParse === "function" ? host.jsonParse : JSON.parse;
    const jsonStringify =
        typeof host.jsonStringify === "function" ? host.jsonStringify : JSON.stringify;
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

    class DotenvDocument {
        #handle;

        constructor(token, handle) {
            if (token === docToken) {
                this.#handle = handle;
            } else if (arguments.length === 0) {
                this.#handle = unwrapValue(hostDocCreate());
            } else {
                throw new makeTypeError("DotenvDocument constructor takes no arguments");
            }
            freeze(this);
        }

        get length() {
            return unwrapValue(hostDocLength(this.#handle));
        }

        get source() {
            return unwrapValue(hostDocSource(this.#handle));
        }

        at(index) {
            const raw = unwrapValue(hostDocAt(this.#handle, index));
            return raw === undefined ? undefined : jsonParse(raw);
        }

        nodes() {
            return jsonParse(unwrapValue(hostDocNodes(this.#handle)));
        }

        toArray() {
            return this.nodes();
        }

        get(key) {
            return unwrapValue(hostDocGet(this.#handle, key));
        }

        has(key) {
            return unwrapValue(hostDocHas(this.#handle, key));
        }

        set(key, value) {
            unwrapUnit(hostDocSet(this.#handle, key, value));
            return this;
        }

        remove(key) {
            return unwrapValue(hostDocRemove(this.#handle, key));
        }

        keys() {
            return unwrapValue(hostDocKeys(this.#handle));
        }

        comments() {
            return unwrapValue(hostDocComments(this.#handle));
        }

        addBlank() {
            unwrapUnit(hostDocAddBlank(this.#handle));
            return this;
        }

        addComment(text) {
            unwrapUnit(hostDocAddComment(this.#handle, text));
            return this;
        }

        addInlineComment(text) {
            unwrapUnit(hostDocAddInlineComment(this.#handle, text));
            return this;
        }

        addVariable(key, value) {
            unwrapUnit(hostDocAddVariable(this.#handle, key, value));
            return this;
        }

        addExportedVariable(key, value) {
            unwrapUnit(hostDocAddExportedVariable(this.#handle, key, value));
            return this;
        }

        merge(other) {
            if (!(other instanceof DotenvDocument)) {
                throw new makeTypeError("other must be a DotenvDocument");
            }
            unwrapUnit(hostDocMerge(this.#handle, other.#handle));
            return this;
        }

        firstInvalid() {
            const raw = unwrapValue(hostDocFirstInvalid(this.#handle));
            return raw === undefined ? undefined : jsonParse(raw);
        }

        toObject() {
            return pairsToObject(jsonParse(unwrapValue(hostDocToPairs(this.#handle))));
        }

        toString() {
            return unwrapValue(hostDocToString(this.#handle));
        }

        toExports() {
            return unwrapValue(hostDocToExports(this.#handle));
        }
    }
    freeze(DotenvDocument.prototype);
    freeze(DotenvDocument);

    function parse(content) {
        return pairsToObject(jsonParse(unwrapValue(hostParse(content))));
    }

    function parseDocument(content) {
        const handle = unwrapValue(hostParseDocument(content));
        return new DotenvDocument(docToken, handle);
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
        return unwrapValue(hostStringifyPairs(jsonStringify(pairs)));
    }

    function expand(data, options) {
        if (envMod == null) {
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
        if (envMod == null) {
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
