    const sqliteMod = typeof host.sqlite !== "function" ? undefined : (() => {
        // The module body is evaluated both inside the core Node factory and as
        // a standalone lazy group, so resolve bootstrap-captured intrinsics
        // when present and fall back to the lazy group's captured bindings.
        const sqliteMap = typeof makeMap === "undefined" ? Map : makeMap;
        const sqliteSet = typeof makeSet === "undefined" ? Set : makeSet;
        const sqliteJsonParse = typeof jsonParse === "undefined" ? JSON.parse : jsonParse;
        const sqliteJsonStringify = typeof jsonStringify === "undefined" ? JSON.stringify : jsonStringify;
        const sqliteNumber = typeof numberCoerce === "undefined" ? Number : numberCoerce;
        const sqliteBigInt = typeof BigIntCtor === "undefined" ? BigInt : BigIntCtor;
        const token = Symbol();
        const kLimits = Symbol("limits");
        const kBackup = Symbol("backup");
        const kCall = Symbol("call");
        const kGeneration = Symbol("generation");
        const maxBytes = 32 * 1024 * 1024;
        const maxStatements = 256;
        const maxRows = 100_000;
        const limitNames = [
            "length", "sqlLength", "column", "exprDepth", "compoundSelect", "vdbeOp",
            "functionArg", "attach", "likePatternLength", "variableNumber", "triggerDepth",
        ];
        const limitNameSet = new sqliteSet(limitNames);
        const typeError = (message) => makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", message);
        const valueError = (message) => makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", message);
        const rangeError = (message) => makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", message);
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
                || isRealArrayBuffer(value) || isSharedArrayBuffer(value)) {
                throw typeError(`The "${name}" argument must be an object.`);
            }
            return value;
        };
        const statementFinalizer = NativeFinalizationRegistry === undefined ? null
            : new NativeFinalizationRegistry((held) => {
                held.state.statements--;
                // Drop the per-statement statistics entry even when the owner
                // was collected without an explicit `close()`.
                if (held.state.handle !== null) {
                    try {
                        host.sqlite(held.state.handle, "closeStatement", "", {
                            named: [], positional: [], bare: true, bigInts: false,
                            allowUnknown: false, instance: 0,
                        }, { instance: held.instance }, held.dispatch);
                    } catch {}
                }
            });
        const databaseFinalizer = NativeFinalizationRegistry === undefined || typeof host.sqliteRelease !== "function"
            ? null
            : new NativeFinalizationRegistry((handle) => {
                try { host.sqliteRelease(handle); } catch {}
            });

        // Callback wire format shared with the Rust backend. Blobs are base64 so
        // both engines can use the same dispatcher contract. Non-finite reals
        // use explicit tags because JSON cannot represent them.
        function encodeCallback(value) {
            if (value === undefined || value === null) return { k: "null" };
            if (typeof value === "boolean") return { k: "integer", v: value ? "1" : "0" };
            if (typeof value === "number") {
                if (value !== value) return { k: "nan" };
                if (value === Infinity) return { k: "infinity" };
                if (value === -Infinity) return { k: "negativeInfinity" };
                if (bootNumberIsSafeInteger(value)) return { k: "integer", v: String(value) };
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
            if (value.k === "integer") {
                if (useBigInt) return sqliteBigInt(value.v);
                const number = sqliteNumber(value.v);
                if (!bootNumberIsSafeInteger(number)) {
                    throw rangeError("SQLite integer is outside the safe JavaScript integer range");
                }
                return number;
            }
            if (value.k === "real") return value.v;
            if (value.k === "infinity") return Infinity;
            if (value.k === "negativeInfinity") return -Infinity;
            if (value.k === "nan") return NaN;
            if (value.k === "text") return value.v;
            if (value.k === "blob") return host.bufferDecode(value.v, "base64");
            throw typeError("SQLite callback returned an invalid value.");
        }
        function decodeCallbackList(list, useBigInt) {
            const out = new Array(list.length);
            for (let i = 0; i < list.length; i++) out[i] = decodeCallback(list[i], useBigInt);
            return out;
        }
        function encodeBindingsValue(value, charge) {
            if (value === undefined || value === null) return { k: "null" };
            if (typeof value === "boolean") return { k: "integer", v: value ? "1" : "0" };
            if (typeof value === "number") {
                if (value !== value) return { k: "nan" };
                if (value === Infinity) return { k: "infinity" };
                if (value === -Infinity) return { k: "negativeInfinity" };
                if (bootNumberIsSafeInteger(value)) return { k: "integer", v: String(value) };
                return { k: "real", v: value };
            }
            if (typeof value === "bigint") {
                if (value < -9223372036854775808n || value > 9223372036854775807n) {
                    throw rangeError("BigInt value is too large to bind.");
                }
                return { k: "integer", v: String(value) };
            }
            if (typeof value === "string") {
                charge(value.length * 3);
                return { k: "text", v: value };
            }
            const bytes = copyBindBytes(value);
            if (bytes !== null) {
                // Charge the original byte length before base64 expands it.
                charge(bytes.byteLength);
                return { k: "blob", v: host.bufferEncode(bytes, "base64") };
            }
            throw typeError("SQLite values must be null, Number, BigInt, string, boolean, or binary data.");
        }
        function copyBindBytes(value) {
            let view = null;
            if (bootArrayBufferIsView(value)) {
                view = readViewSlice(value);
            } else if (isRealArrayBuffer(value) || isSharedArrayBuffer(value)) {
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
                return encodeBindingsValue(value, charge);
            }
            let named = [];
            if (args.length > 0) {
                const first = args[0];
                if (first !== null && typeof first === "object" && !bootArrayBufferIsView(first)
                    && !isRealArrayBuffer(first) && !isSharedArrayBuffer(first)) {
                    named = objectKeys(first).map((key) => {
                        charge(key.length * 3);
                        return [checkString(key, "parameter name"), encode(ownOpt(first, key))];
                    });
                    args = args.slice(1);
                }
            }
            return { named, positional: args.map(encode), bare: true, bigInts: false, allowUnknown: false, instance: 0 };
        }
        function decodeValue(value) {
            if (value.k === "null") return null;
            if (value.k === "integer") return sqliteBigInt(value.v);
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
            if (typeof value !== "number" || bootNumberIsNaN(value) || value < 0) {
                throw typeError("Limit value must be a non-negative integer or Infinity.");
            }
            if (value !== Infinity && !bootNumberIsSafeInteger(value)) {
                throw typeError("Limit value must be a non-negative integer or Infinity.");
            }
            if (value !== Infinity && value > 0x7fffffff) {
                throw rangeError("Limit value must be a non-negative integer or Infinity.");
            }
            return value;
        }

        class DatabaseSync {
            #path;
            #options;
            #state;
            #nextId = 1;
            #generation = 0;
            #functions = new sqliteMap();
            #authorizer = null;
            #limits = null;
            #dispatch;
            constructor(location, options = {}) {
                this.#path = checkString(location, "location");
                checkObject(options, "options");
                for (const key of [
                    "open", "readOnly", "enableForeignKeyConstraints",
                    "enableDoubleQuotedStringLiterals", "enableLoadExtension",
                    "allowExtension", "defensive", "readBigInts", "returnArrays",
                    "allowBareNamedParameters", "allowUnknownNamedParameters",
                ]) {
                    const value = ownOpt(options, key);
                    if (value !== undefined) checkBoolean(value, `options.${key}`);
                }
                if (ownOpt(options, "enableLoadExtension") === true) {
                    throw stateError("Cannot enable extension loading because it was disabled at database creation.");
                }
                if (ownOpt(options, "allowExtension") === true) {
                    throw makeNodeError(makeError, "ERR_SQLITE_EXTENSION_DISABLED", "SQLite extensions are disabled");
                }
                const timeout = ownOpt(options, "timeout") ?? 0;
                if (!bootNumberIsSafeInteger(timeout) || timeout < 0 || timeout > 60_000) {
                    throw rangeError("Invalid SQLite timeout");
                }
                const limits = objectCreate(null);
                const requestedLimits = ownOpt(options, "limits");
                if (requestedLimits !== undefined) {
                    checkObject(requestedLimits, "options.limits");
                    for (const name of limitNames) {
                        const value = ownOpt(requestedLimits, name);
                        if (value === undefined) continue;
                        limits[name] = checkLimitValue(value);
                    }
                }
                this.#options = {
                    __proto__: null,
                    readOnly: ownOpt(options, "readOnly") ?? false,
                    foreignKeys: ownOpt(options, "enableForeignKeyConstraints") ?? true,
                    doubleQuotes: ownOpt(options, "enableDoubleQuotedStringLiterals") ?? false,
                    timeout,
                    defensive: ownOpt(options, "defensive") ?? true,
                    limits,
                    open: ownOpt(options, "open") ?? true,
                    readBigInts: ownOpt(options, "readBigInts") ?? false,
                    returnArrays: ownOpt(options, "returnArrays") ?? false,
                    allowBareNamedParameters: ownOpt(options, "allowBareNamedParameters") ?? true,
                    allowUnknownNamedParameters: ownOpt(options, "allowUnknownNamedParameters") ?? false,
                };
                this.#state = { handle: null, statements: 0 };
                this.#dispatch = (kind, id, payload) => this.#dispatchCall(kind, id, payload);
                if (this.#options.open) this.open();
            }
            [kCall](action, sql = "", bindings = { named: [], positional: [], bare: true, bigInts: false, allowUnknown: false, instance: 0 }, extra = {}) {
                if (!this.isOpen) throw stateError("database is not open");
                return host.sqlite(this.#state.handle, action, sql, bindings, extra, this.#dispatch);
            }
            [kGeneration]() { return this.#generation; }
            #dispatchCall(kind, id, payload) {
                const args = sqliteJsonParse(payload);
                if (kind === "scalar") {
                    const entry = this.#functions.get(id);
                    if (entry === undefined || entry.type !== "scalar") throw typeError("Unknown SQLite function");
                    const result = entry.fn(...decodeCallbackList(args, entry.useBigIntArguments));
                    return sqliteJsonStringify(encodeCallback(result));
                }
                if (kind === "aggregateStart") {
                    const entry = this.#functions.get(id);
                    if (entry === undefined || entry.type !== "aggregate") throw typeError("Unknown SQLite aggregate");
                    const value = typeof entry.start === "function" ? entry.start() : entry.start;
                    return sqliteJsonStringify(encodeCallback(value));
                }
                if (kind === "aggregateStep" || kind === "aggregateInverse") {
                    const entry = this.#functions.get(id);
                    if (entry === undefined || entry.type !== "aggregate") throw typeError("Unknown SQLite aggregate");
                    const values = decodeCallbackList(args, entry.useBigIntArguments);
                    const acc = values.shift();
                    const fn = kind === "aggregateStep" ? entry.step : entry.inverse;
                    return sqliteJsonStringify(encodeCallback(fn(acc, ...values)));
                }
                if (kind === "aggregateResult") {
                    const entry = this.#functions.get(id);
                    if (entry === undefined || entry.type !== "aggregate") throw typeError("Unknown SQLite aggregate");
                    const acc = decodeCallback(sqliteJsonParse(payload)[0] ?? { k: "null" }, entry.useBigIntArguments);
                    return sqliteJsonStringify(encodeCallback(entry.result === undefined ? acc : entry.result(acc)));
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
                const opened = host.sqliteOpen(this.#path, {
                    readOnly: this.#options.readOnly,
                    foreignKeys: this.#options.foreignKeys,
                    doubleQuotes: this.#options.doubleQuotes,
                    timeout: this.#options.timeout,
                    defensive: this.#options.defensive,
                    limits: this.#options.limits,
                }, this.#dispatch);
                const native = host.isV8 === true;
                this.#state = {
                    handle: native ? opened : opened.id,
                    token: native ? null : opened.token,
                    statements: 0,
                };
                this.#generation++;
                if (databaseFinalizer) finalizationRegister(databaseFinalizer, this.#state, this.#state.handle);
            }
            close() {
                if (!this.isOpen) throw stateError("database is not open");
                this[kCall]("close");
                this.#state.handle = null;
                this.#functions.clear();
                this.#authorizer = null;
                this.#generation++;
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
                const target = objectCreate(null);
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
                const rate = ownOpt(options, "rate") ?? 100;
                if (!bootNumberIsSafeInteger(rate) || rate <= 0 || rate > 0x7fffffff) {
                    throw rangeError('The "options.rate" argument must be a positive integer.');
                }
                const source = ownOpt(options, "source") ?? "main";
                const target = ownOpt(options, "target") ?? "main";
                checkString(source, "options.source");
                checkString(target, "options.target");
                const progress = ownOpt(options, "progress");
                if (progress !== undefined) checkFunction(progress, "options.progress");
                if (!this.isOpen) throw stateError("database is not open");
                let progressId = -1;
                if (progress !== undefined) {
                    progressId = this.#nextId++;
                    this.#functions.set(progressId, { type: "progress", fn: progress });
                }
                try {
                    return host.sqliteBackup(this.#state.handle, path, { rate, source, target }, progressId, this.#dispatch);
                } finally {
                    if (progressId >= 0) this.#functions.delete(progressId);
                }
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
                    const value = ownOpt(options, key);
                    if (value !== undefined) checkBoolean(value, `options.${key}`);
                }
                if (!this.isOpen) throw stateError("database is not open");
                if (this.#state.statements >= maxStatements) throw rangeError("SQLite statement limit exceeded");
                const out = this[kCall]("prepare", sql);
                const instance = this.#nextId++;
                const statement = new StatementSync(token, this, this.#state, out.source ?? sql, out.expanded ?? null, {
                    bigInts: ownOpt(options, "readBigInts") ?? this.#options.readBigInts,
                    returnArrays: ownOpt(options, "returnArrays") ?? this.#options.returnArrays,
                    bare: ownOpt(options, "allowBareNamedParameters") ?? this.#options.allowBareNamedParameters,
                    allowUnknown: ownOpt(options, "allowUnknownNamedParameters") ?? this.#options.allowUnknownNamedParameters,
                    instance,
                });
                if (statementFinalizer) {
                    finalizationRegister(statementFinalizer, statement, {
                        state: this.#state,
                        instance,
                        dispatch: this.#dispatch,
                    }, statement);
                }
                return statement;
            }
            location(dbName = "main") { return this[kCall]("location", checkString(dbName, "dbName")).location; }
            enableDefensive(active) {
                checkBoolean(active, "active");
                this[kCall]("defensive", "", undefined, { active });
            }
            function(name, optionsOrFunction, maybeFunction) {
                if (!this.isOpen) throw stateError("database is not open");
                let options = {};
                let fn;
                if (typeof optionsOrFunction === "function") {
                    fn = optionsOrFunction;
                } else {
                    if (optionsOrFunction === null) {
                        throw typeError('The "options" argument must be an object or a function.');
                    }
                    options = optionsOrFunction ?? {};
                    checkObject(options, "options");
                    fn = maybeFunction;
                }
                checkString(name, "name");
                checkFunction(fn, "function");
                for (const key of ["deterministic", "directOnly", "useBigIntArguments", "varargs"]) {
                    const value = ownOpt(options, key);
                    if (value !== undefined) checkBoolean(value, `options.${key}`);
                }
                const id = this.#nextId++;
                this.#functions.set(id, { type: "scalar", fn, useBigIntArguments: ownOpt(options, "useBigIntArguments") === true });
                try {
                    host.sqliteFunction(this.#state.handle, name, {
                        deterministic: ownOpt(options, "deterministic") === true,
                        directOnly: ownOpt(options, "directOnly") === true,
                        varargs: ownOpt(options, "varargs") === true,
                        nArg: ownOpt(options, "varargs") === true ? -1 : fn.length,
                        window: false,
                    }, id);
                } catch (error) {
                    this.#functions.delete(id);
                    throw error;
                }
            }
            aggregate(name, options) {
                if (!this.isOpen) throw stateError("database is not open");
                checkString(name, "name");
                checkObject(options, "options");
                if (!hasOwn(options, "start")) throw typeError('The "options.start" argument must be a function or a primitive value.');
                if (ownOpt(options, "step") === undefined) throw typeError('The "options.step" argument must be a function.');
                checkFunction(ownOpt(options, "step"), "options.step");
                if (ownOpt(options, "result") !== undefined) checkFunction(ownOpt(options, "result"), "options.result");
                if (ownOpt(options, "inverse") !== undefined) checkFunction(ownOpt(options, "inverse"), "options.inverse");
                for (const key of ["deterministic", "directOnly", "useBigIntArguments", "varargs"]) {
                    const value = ownOpt(options, key);
                    if (value !== undefined) checkBoolean(value, `options.${key}`);
                }
                const id = this.#nextId++;
                this.#functions.set(id, {
                    type: "aggregate",
                    start: ownOpt(options, "start"),
                    step: ownOpt(options, "step"),
                    useBigIntArguments: ownOpt(options, "useBigIntArguments") === true,
                    result: ownOpt(options, "result"),
                    inverse: ownOpt(options, "inverse") ?? (() => { throw typeError("SQLite aggregate has no inverse"); }),
                });
                try {
                    host.sqliteAggregate(this.#state.handle, name, {
                        deterministic: ownOpt(options, "deterministic") === true,
                        directOnly: ownOpt(options, "directOnly") === true,
                        varargs: ownOpt(options, "varargs") === true,
                        nArg: ownOpt(options, "varargs") === true ? -1 : Math.max(ownOpt(options, "step").length - 1, 0),
                        window: ownOpt(options, "inverse") !== undefined,
                    }, id);
                } catch (error) {
                    this.#functions.delete(id);
                    throw error;
                }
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
                const dbName = ownOpt(options, "db") ?? "main";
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
            #instance;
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
                this.#instance = options.instance;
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
                try {
                    this.#database[kCall]("closeStatement", "", undefined, { instance: this.#instance });
                } finally {
                    this.#databaseState.statements--;
                }
            }
            [Symbol.dispose]() { this.close(); }
            #call(action, args) {
                const state = this.#require();
                const bindings = encodeBindings(args);
                bindings.bare = this.#bare;
                bindings.bigInts = this.#bigInts;
                bindings.allowUnknown = this.#allowUnknown;
                bindings.instance = this.#instance;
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
                this.#require();
                if (typeof counter !== "string") throw typeError('The "counter" argument must be a string.');
                const out = this.#database[kCall]("stat", this.#source, undefined,
                    { counter, resetStats: false, instance: this.#instance });
                return out.stat;
            }
            resetStats() {
                this.#require();
                this.#database[kCall]("resetStats", this.#source, undefined,
                    { instance: this.#instance });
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
            #cache = new sqliteMap();
            #capacity;
            #generation;
            constructor(database, capacity, secret) {
                if (secret !== token) throw typeError("Illegal constructor");
                this.#database = database;
                this.#capacity = capacity;
                this.#generation = database[kGeneration]();
            }
            get capacity() { return this.#capacity; }
            get size() { return this.#cache.size; }
            get db() { return this.#database; }
            #checkGeneration() {
                const generation = this.#database[kGeneration]();
                if (generation !== this.#generation) {
                    // Statements prepared before close/open belong to the old
                    // database generation and must never be reused.
                    this.#cache.clear();
                    this.#generation = generation;
                }
            }
            #prepare(strings, values) {
                this.#checkGeneration();
                if (!arrayIsArray(strings) || !hasOwn(strings, "raw")) {
                    throw typeError("First argument must be an array of strings (template literal).");
                }
                if (strings.length !== values.length + 1) {
                    throw typeError("Not enough arguments provided for the SQL template.");
                }
                let sql = strings[0];
                if (typeof sql !== "string") throw typeError("SQL template segments must be strings.");
                for (let i = 0; i < values.length; i++) {
                    const segment = strings[i + 1];
                    if (typeof segment !== "string") throw typeError("SQL template segments must be strings.");
                    sql += "?" + segment;
                }
                let statement = this.#cache.get(sql);
                if (statement !== undefined) {
                    this.#cache.delete(sql);
                } else {
                    if (this.#cache.size >= this.#capacity) {
                        const oldest = this.#cache.keys().next().value;
                        const evicted = this.#cache.get(oldest);
                        this.#cache.delete(oldest);
                        if (evicted !== undefined) {
                            try { evicted.close(); } catch {}
                        }
                    }
                    statement = this.#database.prepare(sql);
                }
                this.#cache.set(sql, statement);
                return statement;
            }
            all(strings, ...values) { return this.#prepare(strings, values).all(...values); }
            get(strings, ...values) { return this.#prepare(strings, values).get(...values); }
            run(strings, ...values) { return this.#prepare(strings, values).run(...values); }
            iterate(strings, ...values) { return this.#prepare(strings, values).iterate(...values); }
            clear() {
                for (const statement of this.#cache.values()) {
                    try { statement.close(); } catch {}
                }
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
        objectFreeze(constants);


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
