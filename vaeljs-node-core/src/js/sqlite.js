    const sqliteMod = typeof host.sqlite !== "function" ? undefined : (() => {
        const token = Symbol();
        const kLimits = Symbol("limits");
        const kBackup = Symbol("backup");
        const kCall = Symbol("call");
        const maxBytes = 32 * 1024 * 1024;
        const maxStatements = 256;
        const maxRows = 100_000;
        const limitNames = [
            "length", "sqlLength", "column", "exprDepth", "compoundSelect", "vdbeOp",
            "functionArg", "attach", "likePatternLength", "variableNumber", "triggerDepth",
        ];
        const limitNameSet = new Set(limitNames);
        const typeError = (message) => makeNodeError(TypeError, "ERR_INVALID_ARG_TYPE", message);
        const valueError = (message) => makeNodeError(TypeError, "ERR_INVALID_ARG_VALUE", message);
        const rangeError = (message) => makeNodeError(RangeError, "ERR_OUT_OF_RANGE", message);
        const stateError = (message) => makeNodeError(makeError, "ERR_INVALID_STATE", message);
        const notImplemented = (message) => makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", message);
        const checkString = (value, name) => {
            if (typeof value !== "string") throw typeError(`The "${name}" argument must be a string.`);
            if (value.includes("\0")) throw valueError(`The "${name}" argument cannot contain NUL.`);
            return value;
        };
        const checkBoolean = (value, name) => {
            if (typeof value !== "boolean") throw typeError(`The "${name}" argument must be a boolean.`);
            return value;
        };
        const checkFunction = (value, name) => {
            if (typeof value !== "function") throw typeError(`The "${name}" argument must be a function.`);
            return value;
        };
        const checkObject = (value, name) => {
            if (value === null || typeof value !== "object" || bootArrayBufferIsView(value)
                || value instanceof makeArrayBuffer || isSharedArrayBuffer(value)) {
                throw typeError(`The "${name}" argument must be an object.`);
            }
            return value;
        };
        const statementFinalizer = NativeFinalizationRegistry === undefined ? null
            : new NativeFinalizationRegistry((state) => { state.statements--; });

        // Callback wire format shared with the Rust backend. Blobs are base64 so
        // both engines can use the same dispatcher contract.
        function encodeCallback(value) {
            if (value === undefined || value === null) return { k: "null" };
            if (typeof value === "boolean") return { k: "integer", v: value ? "1" : "0" };
            if (typeof value === "number") {
                if (!Number.isFinite(value)) return { k: "real", v: value };
                if (Number.isSafeInteger(value)) return { k: "integer", v: String(value) };
                return { k: "real", v: value };
            }
            if (typeof value === "bigint") {
                if (value < -9223372036854775808n || value > 9223372036854775807n) {
                    throw rangeError("BigInt value is too large to bind.");
                }
                return { k: "integer", v: String(value) };
            }
            if (typeof value === "string") return { k: "text", v: value };
            const bytes = copyBindBytes(value);
            if (bytes !== null) return { k: "blob", v: host.bufferEncode(bytes, "base64") };
            throw typeError("SQLite callback values must be primitive or binary.");
        }
        function decodeCallback(value, useBigInt) {
            if (value.k === "null") return null;
            if (value.k === "integer") return useBigInt ? BigInt(value.v) : Number(value.v);
            if (value.k === "real") return value.v;
            if (value.k === "text") return value.v;
            if (value.k === "blob") return host.bufferDecode(value.v, "base64");
            throw typeError("SQLite callback returned an invalid value.");
        }
        function decodeCallbackList(list, useBigInt) {
            const out = new Array(list.length);
            for (let i = 0; i < list.length; i++) out[i] = decodeCallback(list[i], useBigInt);
            return out;
        }
        function encodeBindingsValue(value) {
            if (value === undefined || value === null) return { k: "null" };
            if (typeof value === "boolean") return { k: "integer", v: value ? "1" : "0" };
            if (typeof value === "number") {
                if (Number.isSafeInteger(value)) return { k: "integer", v: String(value) };
                return { k: "real", v: value };
            }
            if (typeof value === "bigint") {
                if (value < -9223372036854775808n || value > 9223372036854775807n) {
                    throw rangeError("BigInt value is too large to bind.");
                }
                return { k: "integer", v: String(value) };
            }
            if (typeof value === "string") return { k: "text", v: value };
            const bytes = copyBindBytes(value);
            if (bytes !== null) return { k: "blob", v: host.bufferEncode(bytes, "base64") };
            throw typeError("SQLite values must be null, Number, BigInt, string, boolean, or binary data.");
        }
        function copyBindBytes(value) {
            let view = null;
            if (bootArrayBufferIsView(value)) {
                view = readViewSlice(value);
            } else if (value instanceof makeArrayBuffer || isSharedArrayBuffer(value)) {
                view = new makeUint8Array(value);
            }
            if (view === null) return null;
            if (view.byteLength > maxBytes) throw rangeError("SQLite binding data exceeds 32 MiB");
            const copy = new makeUint8Array(view.byteLength);
            typedArraySet(copy, view);
            return copy;
        }
        function encodeBindings(args) {
            let budget = maxBytes;
            function charge(size) {
                budget -= size;
                if (budget < 0) throw rangeError("SQLite binding data exceeds 32 MiB");
            }
            function encode(value) {
                charge(24);
                const wire = encodeBindingsValue(value);
                if (wire.k === "text") charge(wire.v.length * 3);
                if (wire.k === "blob") charge(wire.v.byteLength);
                return wire;
            }
            let named = [];
            if (args.length > 0) {
                const first = args[0];
                if (first !== null && typeof first === "object" && !bootArrayBufferIsView(first)
                    && !(first instanceof makeArrayBuffer) && !isSharedArrayBuffer(first)) {
                    named = objectKeys(first).map((key) => {
                        charge(key.length * 3);
                        return [checkString(key, "parameter name"), encode(first[key])];
                    });
                    args = args.slice(1);
                }
            }
            return { named, positional: args.map(encode), bare: true, bigInts: false, allowUnknown: false };
        }
        function decodeValue(value) {
            if (value.k === "null") return null;
            if (value.k === "integer") return BigInt(value.v);
            if (value.k === "real") return value.v;
            if (value.k === "text") return value.v;
            return value.v;
        }
        function decodeRows(out, returnArrays) {
            if (!out || !out.rows) return [];
            return out.rows.map((values) => {
                if (returnArrays) {
                    const row = new Array(out.names.length);
                    for (let i = 0; i < out.names.length; i++) row[i] = decodeValue(values[i]);
                    return row;
                }
                const row = objectCreate(null);
                for (let i = 0; i < out.names.length; i++) row[out.names[i]] = decodeValue(values[i]);
                return row;
            });
        }

        function checkLimitValue(value) {
            if (typeof value !== "number" || Number.isNaN(value) || value < 0) {
                throw typeError("Limit value must be a non-negative integer or Infinity.");
            }
            if (value !== Infinity && !Number.isSafeInteger(value)) {
                throw typeError("Limit value must be a non-negative integer or Infinity.");
            }
            return value;
        }

        class DatabaseSync {
            #path;
            #options;
            #state;
            #nextId = 1;
            #functions = new Map();
            #authorizer = null;
            #limits = null;
            #dispatch;
            constructor(location, options = {}) {
                this.#path = checkString(location, "location");
                checkObject(options, "options");
                for (const key of [
                    "open", "readOnly", "enableForeignKeyConstraints",
                    "enableDoubleQuotedStringLiterals", "enableLoadExtension",
                    "defensive", "readBigInts", "returnArrays",
                    "allowBareNamedParameters", "allowUnknownNamedParameters",
                ]) {
                    if (options[key] !== undefined) checkBoolean(options[key], `options.${key}`);
                }
                if (options.enableLoadExtension === true) {
                    throw stateError("Cannot enable extension loading because it was disabled at database creation.");
                }
                if (options.allowExtension === true) {
                    throw makeNodeError(makeError, "ERR_SQLITE_EXTENSION_DISABLED", "SQLite extensions are disabled");
                }
                const timeout = options.timeout ?? 0;
                if (!bootNumberIsSafeInteger(timeout) || timeout < 0 || timeout > 60_000) {
                    throw rangeError("Invalid SQLite timeout");
                }
                const limits = {};
                if (options.limits !== undefined) {
                    checkObject(options.limits, "options.limits");
                    for (const name of limitNames) {
                        const value = options.limits[name];
                        if (value === undefined) continue;
                        limits[name] = checkLimitValue(value);
                    }
                }
                this.#options = {
                    readOnly: options.readOnly ?? false,
                    foreignKeys: options.enableForeignKeyConstraints ?? true,
                    doubleQuotes: options.enableDoubleQuotedStringLiterals ?? false,
                    timeout,
                    defensive: options.defensive ?? true,
                    limits,
                    open: options.open ?? true,
                    readBigInts: options.readBigInts ?? false,
                    returnArrays: options.returnArrays ?? false,
                    allowBareNamedParameters: options.allowBareNamedParameters ?? true,
                    allowUnknownNamedParameters: options.allowUnknownNamedParameters ?? false,
                };
                this.#state = { handle: null, statements: 0 };
                this.#dispatch = (kind, id, payload) => this.#dispatchCall(kind, id, payload);
                if (this.#options.open) this.open();
            }
            [kCall](action, sql = "", bindings = { named: [], positional: [], bare: true, bigInts: false, allowUnknown: false }, extra = {}) {
                if (!this.isOpen) throw stateError("database is not open");
                return host.sqlite(this.#state.handle, action, sql, bindings, extra, this.#dispatch);
            }
            #dispatchCall(kind, id, payload) {
                const args = JSON.parse(payload);
                if (kind === "scalar") {
                    const entry = this.#functions.get(id);
                    if (entry === undefined || entry.type !== "scalar") throw typeError("Unknown SQLite function");
                    const result = entry.fn(...decodeCallbackList(args, entry.useBigIntArguments));
                    return JSON.stringify(encodeCallback(result));
                }
                if (kind === "aggregateStart") {
                    const entry = this.#functions.get(id);
                    if (entry === undefined || entry.type !== "aggregate") throw typeError("Unknown SQLite aggregate");
                    const value = typeof entry.start === "function" ? entry.start() : entry.start;
                    return JSON.stringify(encodeCallback(value));
                }
                if (kind === "aggregateStep" || kind === "aggregateInverse") {
                    const entry = this.#functions.get(id);
                    if (entry === undefined || entry.type !== "aggregate") throw typeError("Unknown SQLite aggregate");
                    const values = decodeCallbackList(args, entry.useBigIntArguments);
                    const acc = values.shift();
                    const fn = kind === "aggregateStep" ? entry.step : entry.inverse;
                    return JSON.stringify(encodeCallback(fn(acc, ...values)));
                }
                if (kind === "aggregateResult") {
                    const entry = this.#functions.get(id);
                    if (entry === undefined || entry.type !== "aggregate") throw typeError("Unknown SQLite aggregate");
                    const acc = decodeCallback(JSON.parse(payload)[0] ?? { k: "null" }, entry.useBigIntArguments);
                    return JSON.stringify(encodeCallback(entry.result === undefined ? acc : entry.result(acc)));
                }
                if (kind === "authorize") {
                    const cb = this.#authorizer;
                    if (cb === null) return "0";
                    const [action, arg1, arg2, database, accessor] = args;
                    const code = cb(action, arg1, arg2, database, accessor);
                    if (code !== 0 && code !== 1 && code !== 2) {
                        throw rangeError("Authorizer callback returned a invalid authorization code");
                    }
                    return String(code);
                }
                if (kind === "progress") {
                    const entry = this.#functions.get(id);
                    if (entry !== undefined) entry.fn({ totalPages: args[0], remainingPages: args[1] });
                    return "null";
                }
                throw typeError("Unknown SQLite callback");
            }
            open() {
                if (this.isOpen) throw stateError("database is already open");
                this.#state = {
                    handle: host.sqliteOpen(this.#path, {
                        open: this.#options.open,
                        readOnly: this.#options.readOnly,
                        foreignKeys: this.#options.foreignKeys,
                        doubleQuotes: this.#options.doubleQuotes,
                        timeout: this.#options.timeout,
                        defensive: this.#options.defensive,
                        limits: this.#options.limits,
                    }, this.#dispatch),
                    statements: 0,
                };
            }
            close() {
                if (!this.isOpen) throw stateError("database is not open");
                this[kCall]("close");
                this.#state.handle = null;
                this.#functions.clear();
                this.#authorizer = null;
            }
            get isOpen() { return this.#state.handle !== null; }
            get isTransaction() {
                if (!this.isOpen) throw stateError("database is not open");
                return this[kCall]("transaction").transaction;
            }
            get limits() {
                if (this.#limits === null) this.#limits = this[kLimits]();
                return this.#limits;
            }
            [kLimits]() {
                const get = (name) => this[kCall]("limitGet", "", undefined, { name }).limit;
                const set = (name, value) => {
                    if (value === null) throw typeError("Limit value must be a non-negative integer or Infinity.");
                    const checked = checkLimitValue(value);
                    this[kCall]("limitSet", "", undefined,
                        checked === Infinity ? { name, reset: true } : { name, value: checked });
                };
                const target = {};
                return new Proxy(target, {
                    get(_target, property) {
                        if (typeof property !== "string" || !limitNameSet.has(property)) return undefined;
                        return get(property);
                    },
                    set(_target, property, value) {
                        if (typeof property !== "string" || !limitNameSet.has(property)) return true;
                        set(property, value);
                        return true;
                    },
                    has(_target, property) { return typeof property === "string" && limitNameSet.has(property); },
                    ownKeys() { return limitNames.slice(); },
                    getOwnPropertyDescriptor(_target, property) {
                        if (typeof property !== "string" || !limitNameSet.has(property)) return undefined;
                        return { value: get(property), writable: true, enumerable: true, configurable: true };
                    },
                    defineProperty(_target, property, descriptor) {
                        if (typeof property !== "string" || !limitNameSet.has(property)) return true;
                        if ("value" in descriptor) set(property, descriptor.value);
                        return true;
                    },
                });
            }
            [kBackup](path, options) {
                checkString(path, "path");
                checkObject(options, "options");
                const rate = options.rate ?? 100;
                if (!bootNumberIsSafeInteger(rate) || rate <= 0) {
                    throw rangeError('The "options.rate" argument must be a positive integer.');
                }
                const source = options.source ?? "main";
                const target = options.target ?? "main";
                checkString(source, "options.source");
                checkString(target, "options.target");
                if (options.progress !== undefined) checkFunction(options.progress, "options.progress");
                if (!this.isOpen) throw stateError("database is not open");
                let progressId = -1;
                if (options.progress !== undefined) {
                    progressId = this.#nextId++;
                    this.#functions.set(progressId, { type: "progress", fn: options.progress });
                }
                return host.sqliteBackup(this.#state.handle, path, { rate, source, target }, progressId, this.#dispatch);
            }
            exec(sql) {
                checkString(sql, "sql");
                if (!this.isOpen) throw stateError("database is not open");
                this[kCall]("exec", sql);
            }
            prepare(sql, options = {}) {
                checkString(sql, "sql");
                checkObject(options, "options");
                for (const key of ["readBigInts", "returnArrays", "allowBareNamedParameters", "allowUnknownNamedParameters", "persistent"]) {
                    if (options[key] !== undefined) checkBoolean(options[key], `options.${key}`);
                }
                if (!this.isOpen) throw stateError("database is not open");
                if (this.#state.statements >= maxStatements) throw rangeError("SQLite statement limit exceeded");
                const out = this[kCall]("prepare", sql);
                const statement = new StatementSync(token, this, this.#state, out.source ?? sql, out.expanded ?? null, {
                    bigInts: options.readBigInts ?? this.#options.readBigInts,
                    returnArrays: options.returnArrays ?? this.#options.returnArrays,
                    bare: options.allowBareNamedParameters ?? this.#options.allowBareNamedParameters,
                    allowUnknown: options.allowUnknownNamedParameters ?? this.#options.allowUnknownNamedParameters,
                });
                if (statementFinalizer) finalizationRegister(statementFinalizer, statement, this.#state, statement);
                return statement;
            }
            location(dbName = "main") { return this[kCall]("location", checkString(dbName, "dbName")).location; }
            enableDefensive(active) {
                checkBoolean(active, "active");
                this[kCall]("defensive", "", undefined, { active });
            }
            function(name, optionsOrFunction, maybeFunction) {
                let options = {};
                let fn;
                if (typeof optionsOrFunction === "function") {
                    fn = optionsOrFunction;
                } else {
                    options = optionsOrFunction ?? {};
                    checkObject(options, "options");
                    fn = maybeFunction;
                }
                checkString(name, "name");
                checkFunction(fn, "function");
                for (const key of ["deterministic", "directOnly", "useBigIntArguments", "varargs"]) {
                    if (options[key] !== undefined) checkBoolean(options[key], `options.${key}`);
                }
                const id = this.#nextId++;
                this.#functions.set(id, { type: "scalar", fn, useBigIntArguments: options.useBigIntArguments === true });
                host.sqliteFunction(this.#state.handle, name, {
                    deterministic: options.deterministic === true,
                    directOnly: options.directOnly === true,
                    varargs: options.varargs === true,
                    nArg: options.varargs === true ? -1 : fn.length,
                    window: false,
                }, id);
            }
            aggregate(name, options) {
                checkString(name, "name");
                checkObject(options, "options");
                if (!("start" in options)) throw typeError('The "options.start" argument must be a function or a primitive value.');
                if (options.step === undefined) throw typeError('The "options.step" argument must be a function.');
                checkFunction(options.step, "options.step");
                if (options.result !== undefined) checkFunction(options.result, "options.result");
                if (options.inverse !== undefined) checkFunction(options.inverse, "options.inverse");
                for (const key of ["deterministic", "directOnly", "useBigIntArguments", "varargs"]) {
                    if (options[key] !== undefined) checkBoolean(options[key], `options.${key}`);
                }
                const id = this.#nextId++;
                this.#functions.set(id, {
                    type: "aggregate",
                    start: options.start,
                    step: options.step,
                    useBigIntArguments: options.useBigIntArguments === true,
                    result: options.result,
                    inverse: options.inverse ?? (() => { throw typeError("SQLite aggregate has no inverse"); }),
                });
                host.sqliteAggregate(this.#state.handle, name, {
                    deterministic: options.deterministic === true,
                    directOnly: options.directOnly === true,
                    varargs: options.varargs === true,
                    nArg: options.varargs === true ? -1 : Math.max(options.step.length - 1, 0),
                    window: options.inverse !== undefined,
                }, id);
            }
            setAuthorizer(callback) {
                if (!this.isOpen) throw stateError("database is not open");
                if (callback === undefined || callback === null) {
                    this.#authorizer = null;
                    host.sqliteAuthorizer(this.#state.handle, -1);
                    return;
                }
                checkFunction(callback, "callback");
                this.#authorizer = callback;
                host.sqliteAuthorizer(this.#state.handle, this.#nextId++);
            }
            serialize(dbName) {
                if (dbName !== undefined) checkString(dbName, "dbName");
                return this[kCall]("serialize", dbName ?? "main").data;
            }
            deserialize(buffer, options = {}) {
                checkObject(options, "options");
                const dbName = options.db ?? "main";
                checkString(dbName, "options.db");
                const bytes = copyBindBytes(buffer);
                if (bytes === null) throw typeError('The "buffer" argument must be an ArrayBuffer or ArrayBufferView.');
                this[kCall]("deserialize", dbName, undefined, { buffer: host.bufferEncode(bytes, "base64") });
            }
            createTagStore(maxSize = 1000) {
                if (!bootNumberIsSafeInteger(maxSize) || maxSize <= 0) {
                    throw rangeError('The "maxSize" argument must be a positive integer.');
                }
                return new SQLTagStore(this, maxSize, token);
            }
            createModule(name, options) {
                checkString(name, "name");
                checkObject(options, "options");
                throw notImplemented("SQLite virtual table modules are not implemented");
            }
            createSession() { throw notImplemented("SQLite session extension is not enabled in this build"); }
            applyChangeset() { throw notImplemented("SQLite session extension is not enabled in this build"); }
            enableLoadExtension(active) {
                checkBoolean(active, "active");
                throw stateError("Cannot enable extension loading because it was disabled at database creation.");
            }
            loadExtension(path) {
                checkString(path, "path");
                throw stateError("extension loading is not allowed");
            }
            [Symbol.dispose]() { if (this.isOpen) this.close(); }
        }


        class StatementSync {
            #database;
            #databaseState;
            #state;
            #source;
            #expanded;
            #bigInts;
            #returnArrays;
            #bare;
            #allowUnknown;
            constructor(secret, database, databaseState, source, expanded, options) {
                if (secret !== token) throw typeError("Illegal constructor");
                this.#database = database;
                this.#databaseState = databaseState;
                this.#state = options;
                this.#source = source;
                this.#expanded = expanded;
                this.#bigInts = options.bigInts;
                this.#returnArrays = options.returnArrays;
                this.#bare = options.bare;
                this.#allowUnknown = options.allowUnknown;
                databaseState.statements++;
            }
            #require() {
                if (this.#state === null) throw stateError("statement has been finalized");
                if (this.#databaseState.handle === null) throw stateError("database is not open");
                return this.#state;
            }
            close() {
                this.#require();
                this.#state = null;
                if (statementFinalizer) finalizationUnregister(statementFinalizer, this);
                this.#databaseState.statements--;
            }
            [Symbol.dispose]() { this.close(); }
            #call(action, args) {
                const state = this.#require();
                const bindings = encodeBindings(args);
                bindings.bare = this.#bare;
                bindings.bigInts = this.#bigInts;
                bindings.allowUnknown = this.#allowUnknown;
                const out = this.#database[kCall](action, this.#source, bindings);
                if (action !== "columns" && typeof out.expanded === "string") this.#expanded = out.expanded;
                return out;
            }
            all(...params) { return decodeRows(this.#call("all", params), this.#returnArrays); }
            get(...params) { return decodeRows(this.#call("get", params), this.#returnArrays)[0]; }
            run(...params) {
                const out = this.#call("run", params);
                return { changes: decodeValue(out.changes), lastInsertRowid: decodeValue(out.lastInsertRowid) };
            }
            iterate(...params) { return this.all(...params)[Symbol.iterator](); }
            columns() {
                return this.#call("columns", []).columns.map((info) => {
                    const column = objectCreate(null);
                    for (const key of objectKeys(info)) column[key] = info[key];
                    return column;
                });
            }
            stat(counter) {
                if (typeof counter !== "string") throw typeError('The "counter" argument must be a string.');
                const out = this.#database[kCall]("stat", this.#source, undefined,
                    { counter, resetStats: false });
                return out.stat;
            }
            resetStats() {
                this.#require();
                this.#database[kCall]("resetStats", this.#source);
            }
            get sourceSQL() { this.#require(); return this.#source; }
            get expandedSQL() { this.#require(); return this.#expanded; }
            setAllowBareNamedParameters(value) {
                this.#require();
                checkBoolean(value, "enabled");
                this.#bare = value;
            }
            setAllowUnknownNamedParameters(value) {
                this.#require();
                checkBoolean(value, "enabled");
                this.#allowUnknown = value;
            }
            setReadBigInts(value) {
                this.#require();
                checkBoolean(value, "enabled");
                this.#bigInts = value;
            }
            setReturnArrays(value) {
                this.#require();
                checkBoolean(value, "enabled");
                this.#returnArrays = value;
            }
        }

        class SQLTagStore {
            #database;
            #cache = new Map();
            #capacity;
            constructor(database, capacity, secret) {
                if (secret !== token) throw typeError("Illegal constructor");
                this.#database = database;
                this.#capacity = capacity;
            }
            get capacity() { return this.#capacity; }
            get size() { return this.#cache.size; }
            get db() { return this.#database; }
            #prepare(strings, values) {
                if (!Array.isArray(strings) || !Array.isArray(strings.raw)) {
                    throw typeError("First argument must be an array of strings (template literal).");
                }
                let sql = strings[0];
                for (let i = 0; i < values.length; i++) sql += "?" + strings[i + 1];
                let statement = this.#cache.get(sql);
                if (statement !== undefined) {
                    this.#cache.delete(sql);
                } else {
                    statement = this.#database.prepare(sql);
                    if (this.#cache.size >= this.#capacity) {
                        const oldest = this.#cache.keys().next().value;
                        const evicted = this.#cache.get(oldest);
                        this.#cache.delete(oldest);
                        if (evicted !== undefined) evicted.close();
                    }
                }
                this.#cache.set(sql, statement);
                return statement;
            }
            all(strings, ...values) { return this.#prepare(strings, values).all(...values); }
            get(strings, ...values) { return this.#prepare(strings, values).get(...values); }
            run(strings, ...values) { return this.#prepare(strings, values).run(...values); }
            iterate(strings, ...values) { return this.#prepare(strings, values).iterate(...values); }
            clear() {
                for (const statement of this.#cache.values()) statement.close();
                this.#cache.clear();
            }
        }

        class Session {
            constructor() { throw makeNodeError(makeError, "ERR_ILLEGAL_CONSTRUCTOR", "Illegal constructor"); }
            changeset() { throw notImplemented("SQLite session extension is not enabled in this build"); }
            patchset() { throw notImplemented("SQLite session extension is not enabled in this build"); }
            close() { throw notImplemented("SQLite session extension is not enabled in this build"); }
        }

        const constants = {
            SQLITE_CHANGESET_OMIT: 0, SQLITE_CHANGESET_REPLACE: 1, SQLITE_CHANGESET_ABORT: 2,
            SQLITE_CHANGESET_DATA: 1, SQLITE_CHANGESET_NOTFOUND: 2, SQLITE_CHANGESET_CONFLICT: 3,
            SQLITE_CHANGESET_CONSTRAINT: 4, SQLITE_CHANGESET_FOREIGN_KEY: 5,
            SQLITE_OK: 0, SQLITE_DENY: 1, SQLITE_IGNORE: 2,
            SQLITE_CREATE_INDEX: 1, SQLITE_CREATE_TABLE: 2, SQLITE_CREATE_TEMP_INDEX: 3,
            SQLITE_CREATE_TEMP_TABLE: 4, SQLITE_CREATE_TEMP_TRIGGER: 5, SQLITE_CREATE_TEMP_VIEW: 6,
            SQLITE_CREATE_TRIGGER: 7, SQLITE_CREATE_VIEW: 8, SQLITE_DELETE: 9,
            SQLITE_DROP_INDEX: 10, SQLITE_DROP_TABLE: 11, SQLITE_DROP_TEMP_INDEX: 12,
            SQLITE_DROP_TEMP_TABLE: 13, SQLITE_DROP_TEMP_TRIGGER: 14, SQLITE_DROP_TEMP_VIEW: 15,
            SQLITE_DROP_TRIGGER: 16, SQLITE_DROP_VIEW: 17, SQLITE_INSERT: 18, SQLITE_PRAGMA: 19,
            SQLITE_READ: 20, SQLITE_SELECT: 21, SQLITE_TRANSACTION: 22, SQLITE_UPDATE: 23,
            SQLITE_ATTACH: 24, SQLITE_DETACH: 25, SQLITE_ALTER_TABLE: 26, SQLITE_REINDEX: 27,
            SQLITE_ANALYZE: 28, SQLITE_CREATE_VTABLE: 29, SQLITE_DROP_VTABLE: 30,
            SQLITE_FUNCTION: 31, SQLITE_SAVEPOINT: 32, SQLITE_COPY: 0, SQLITE_RECURSIVE: 33,
        };


        async function backup(sourceDb, path, options = {}) {
            if (!(sourceDb instanceof DatabaseSync)) {
                throw typeError('The "sourceDb" argument must be an instance of Database.');
            }
            return sourceDb[kBackup](path, options);
        }

        const sqlite = {
            DatabaseSync,
            Database: DatabaseSync,
            StatementSync,
            Statement: StatementSync,
            Session,
            SQLTagStore,
            constants,
            backup,
        };
        return sqlite;
    })();
