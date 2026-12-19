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
        // R2 (Sec L3): boot-captured intrinsics for every prototype
        // dispatch this module performs. `bootProtos` carries the
        // factory-time captures in both eager and lazy evaluation;
        // the fnCallBind fallbacks only serve bare stand-alone harnesses.
        const sqliteBootProtos = typeof bootProtos === "object" && bootProtos !== null ? bootProtos : null;
        const sqliteFnCallBind = typeof fnCallBind === "function"
            ? fnCallBind
            : (fn) => Function.prototype.call.bind(fn);
        const sqliteReflectApply = typeof reflectApplyIntrinsic === "function"
            ? reflectApplyIntrinsic
            : Reflect.apply;
        const sqliteMapGet = sqliteBootProtos && typeof sqliteBootProtos.mapGetIntrinsic === "function"
            ? sqliteBootProtos.mapGetIntrinsic
            : sqliteFnCallBind(sqliteMap.prototype.get);
        const sqliteMapSet = sqliteBootProtos && typeof sqliteBootProtos.mapSetIntrinsic === "function"
            ? sqliteBootProtos.mapSetIntrinsic
            : sqliteFnCallBind(sqliteMap.prototype.set);
        const sqliteMapDelete = sqliteBootProtos && typeof sqliteBootProtos.mapDeleteIntrinsic === "function"
            ? sqliteBootProtos.mapDeleteIntrinsic
            : sqliteFnCallBind(sqliteMap.prototype.delete);
        const sqliteMapClear = sqliteBootProtos && typeof sqliteBootProtos.mapClearIntrinsic === "function"
            ? sqliteBootProtos.mapClearIntrinsic
            : sqliteFnCallBind(sqliteMap.prototype.clear);
        const sqliteMapForEach = sqliteBootProtos && typeof sqliteBootProtos.mapForEach === "function"
            ? sqliteBootProtos.mapForEach
            : sqliteFnCallBind(sqliteMap.prototype.forEach);
        const sqliteMapSizeGet = sqliteBootProtos && typeof sqliteBootProtos.mapSizeGet === "function"
            ? sqliteBootProtos.mapSizeGet
            : typeof getOwnPropertyDescriptor === "function"
                ? sqliteFnCallBind(getOwnPropertyDescriptor(sqliteMap.prototype, "size").get)
                : (map) => map.size;
        const sqliteSetHas = sqliteBootProtos && typeof sqliteBootProtos.setHasIntrinsic === "function"
            ? sqliteBootProtos.setHasIntrinsic
            : typeof bootSetHas === "function"
                ? bootSetHas
                : sqliteFnCallBind(sqliteSet.prototype.has);
        const sqliteStringIndexOf = typeof stringIndexOf === "function"
            ? stringIndexOf
            : (value, needle) => value.indexOf(needle);
        const sqliteStringCharCodeAt = typeof bootStringCharCodeAt === "function"
            ? bootStringCharCodeAt
            : (value, index) => value.charCodeAt(index);
        const sqliteStringFromCharCode = typeof stringFromCharCode === "function"
            ? stringFromCharCode
            : String.fromCharCode;
        // ASCII-only canonicalisation for function-name keys: SQLite
        // function names are ASCII case-insensitive (the Rust engine
        // lowercases with `to_ascii_lowercase`).
        function sqliteCanonicalName(name) {
            let out = "";
            for (let i = 0; i < name.length; i++) {
                const code = sqliteStringCharCodeAt(name, i);
                out += code >= 65 && code <= 90 ? sqliteStringFromCharCode(code + 32) : name[i];
            }
            return out;
        }
        const token = Symbol();
        const kLimits = Symbol("limits");
        const kBackup = Symbol("backup");
        const kCall = Symbol("call");
        const kGeneration = Symbol("generation");
        const kStatementCount = Symbol("statementCount");
        const kNextId = Symbol("nextId");
        const maxBytes = 32 * 1024 * 1024;
        const maxStatements = 256;
        const limitNames = [
            "length", "sqlLength", "column", "exprDepth", "compoundSelect", "vdbeOp",
            "functionArg", "attach", "likePatternLength", "variableNumber", "triggerDepth",
        ];
        // R3 (Sec L2): populate without `Set` constructor iterable
        // dispatch (`Array.prototype[Symbol.iterator]`/`Set.prototype.add`
        // may be polluted before this lazy group loads).
        const limitNameSet = new sqliteSet();
        for (let i = 0; i < limitNames.length; i++) {
            bootProtos.setAddIntrinsic(limitNameSet, limitNames[i]);
        }
        const typeError = (message) => makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", message);
        const valueError = (message) => makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", message);
        const rangeError = (message) => makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", message);
        const stateError = (message) => makeNodeError(makeError, "ERR_INVALID_STATE", message);
        const notImplemented = (message) => makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", message);
        const checkString = (value, name) => {
            if (typeof value !== "string") throw typeError(`The "${name}" argument must be a string.`);
            if (sqliteStringIndexOf(value, "\0") !== -1) throw valueError(`The "${name}" argument cannot contain NUL.`);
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
                            __proto__: null,
                            named: [], positional: [], bare: true, bigInts: false,
                            allowUnknown: false, instance: 0,
                        }, { __proto__: null, instance: held.instance }, held.dispatch);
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
        // R2 (Sec M2): wire objects are null-prototype so a polluted
        // `Object.prototype.toJSON` can never hijack callback
        // serialisation (or smuggle a small payload past the 32 MiB
        // pre-check below) when the dispatch stringifies the result.
        function encodeCallback(value) {
            if (value === undefined || value === null) return { __proto__: null, k: "null" };
            if (typeof value === "boolean") return { __proto__: null, k: "integer", v: value ? "1" : "0" };
            if (typeof value === "number") {
                if (value !== value) return { __proto__: null, k: "nan" };
                if (value === Infinity) return { __proto__: null, k: "infinity" };
                if (value === -Infinity) return { __proto__: null, k: "negativeInfinity" };
                if (bootNumberIsSafeInteger(value)) return { __proto__: null, k: "integer", v: String(value) };
                return { __proto__: null, k: "real", v: value };
            }
            if (typeof value === "bigint") {
                if (value < -9223372036854775808n || value > 9223372036854775807n) {
                    throw rangeError("BigInt value is too large to bind.");
                }
                return { __proto__: null, k: "integer", v: String(value) };
            }
            if (typeof value === "string") {
                // NSQL-04: callback return values (and aggregate
                // accumulators, which flow through here) are charged
                // against the same 32 MiB budget as binding arguments.
                if (value.length * 3 > maxBytes) throw rangeError("SQLite callback value exceeds 32 MiB");
                return { __proto__: null, k: "text", v: value };
            }
            const bytes = copyBindBytes(value);
            if (bytes !== null) return { __proto__: null, k: "blob", v: host.bufferEncode(bytes, "base64") };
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
            const out = [];
            for (let i = 0; i < list.length; i++) {
                defineDataProp(out, i, decodeCallback(list[i], useBigInt));
            }
            return out;
        }
        function encodeBindingsValue(value, charge) {
            if (value === undefined || value === null) return { __proto__: null, k: "null" };
            if (typeof value === "boolean") return { __proto__: null, k: "integer", v: value ? "1" : "0" };
            if (typeof value === "number") {
                if (value !== value) return { __proto__: null, k: "nan" };
                if (value === Infinity) return { __proto__: null, k: "infinity" };
                if (value === -Infinity) return { __proto__: null, k: "negativeInfinity" };
                if (bootNumberIsSafeInteger(value)) return { __proto__: null, k: "integer", v: String(value) };
                return { __proto__: null, k: "real", v: value };
            }
            if (typeof value === "bigint") {
                if (value < -9223372036854775808n || value > 9223372036854775807n) {
                    throw rangeError("BigInt value is too large to bind.");
                }
                return { __proto__: null, k: "integer", v: String(value) };
            }
            if (typeof value === "string") {
                charge(value.length * 3);
                return { __proto__: null, k: "text", v: value };
            }
            const bytes = copyBindBytes(value);
            if (bytes !== null) {
                // Charge the original byte length before base64 expands it.
                charge(bytes.byteLength);
                return { __proto__: null, k: "blob", v: host.bufferEncode(bytes, "base64") };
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
            // R2 (Sec L3): indexed defineDataProp loops instead of
            // `.map`/`.slice` prototype dispatch, and each named
            // parameter value is read exactly once via ownOpt.
            const named = [];
            let positionalStart = 0;
            if (args.length > 0) {
                const first = args[0];
                if (first !== null && typeof first === "object" && !bootArrayBufferIsView(first)
                    && !isRealArrayBuffer(first) && !isSharedArrayBuffer(first)) {
                    const keys = objectKeys(first);
                    let namedCount = 0;
                    for (let i = 0; i < keys.length; i++) {
                        const key = keys[i];
                        charge(key.length * 3);
                        const checkedKey = checkString(key, "parameter name");
                        const pair = [];
                        defineDataProp(pair, 0, checkedKey);
                        defineDataProp(pair, 1, encode(ownOpt(first, key)));
                        defineDataProp(named, namedCount, pair);
                        namedCount++;
                    }
                    positionalStart = 1;
                }
            }
            const positional = [];
            let positionalCount = 0;
            for (let i = positionalStart; i < args.length; i++) {
                defineDataProp(positional, positionalCount, encode(args[i]));
                positionalCount++;
            }
            const bindings = objectCreate(null);
            defineDataProp(bindings, "named", named);
            defineDataProp(bindings, "positional", positional);
            defineDataProp(bindings, "bare", true);
            defineDataProp(bindings, "bigInts", false);
            defineDataProp(bindings, "allowUnknown", false);
            defineDataProp(bindings, "instance", 0);
            defineDataProp(bindings, "cursorId", 0);
            return bindings;
        }
        // R2 (Rev #2): snapshot the encoded wire bindings. Encoded
        // values are primitives (text/blob base64 strings, numbers),
        // so copying the wire objects freezes the exact bytes bound
        // at execution time; later caller mutation of a Uint8Array or
        // of the named-parameter object cannot change `expandedSQL`.
        function snapshotWireValue(value) {
            const copy = objectCreate(null);
            defineDataProp(copy, "k", value.k);
            if (hasOwn(value, "v")) defineDataProp(copy, "v", value.v);
            return copy;
        }
        function snapshotBindings(bindings) {
            const named = [];
            for (let i = 0; i < bindings.named.length; i++) {
                const pair = [];
                defineDataProp(pair, 0, bindings.named[i][0]);
                defineDataProp(pair, 1, snapshotWireValue(bindings.named[i][1]));
                defineDataProp(named, i, pair);
            }
            const positional = [];
            for (let i = 0; i < bindings.positional.length; i++) {
                defineDataProp(positional, i, snapshotWireValue(bindings.positional[i]));
            }
            const snapshot = objectCreate(null);
            defineDataProp(snapshot, "named", named);
            defineDataProp(snapshot, "positional", positional);
            return snapshot;
        }
        function bindingsFromSnapshot(snapshot) {
            const bindings = objectCreate(null);
            defineDataProp(bindings, "named", snapshot.named);
            defineDataProp(bindings, "positional", snapshot.positional);
            defineDataProp(bindings, "bare", true);
            defineDataProp(bindings, "bigInts", false);
            defineDataProp(bindings, "allowUnknown", false);
            defineDataProp(bindings, "instance", 0);
            defineDataProp(bindings, "cursorId", 0);
            return bindings;
        }
        function decodeValue(value) {
            // NSQL-15: the QuickJS host returns typed primitives directly
            // (null, number incl. NaN/Infinity, string, BigInt, typed-array
            // blob); only the V8 host uses tagged {k, v} wire objects.
            if (value === null || typeof value === "number" || typeof value === "string"
                || typeof value === "bigint" || bootArrayBufferIsView(value)) {
                return value;
            }
            if (value.k === "null") return null;
            if (value.k === "integer") return sqliteBigInt(value.v);
            if (value.k === "real") return value.v;
            if (value.k === "text") return value.v;
            return value.v;
        }
        function decodeRows(out, returnArrays) {
            if (!out || !out.rows) return [];
            const rows = [];
            for (let r = 0; r < out.rows.length; r++) {
                const values = out.rows[r];
                if (returnArrays) {
                    const row = [];
                    for (let i = 0; i < out.names.length; i++) {
                        defineDataProp(row, i, decodeValue(values[i]));
                    }
                    defineDataProp(rows, r, row);
                } else {
                    const row = objectCreate(null);
                    for (let i = 0; i < out.names.length; i++) {
                        defineDataProp(row, out.names[i], decodeValue(values[i]));
                    }
                    defineDataProp(rows, r, row);
                }
            }
            return rows;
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
            // R2 (Rev #1): canonical `(name, arity, kind)` -> live
            // callback id, so a replacement registration can delete the
            // superseded closure from #functions instead of leaking it.
            #functionKeys = new sqliteMap();
            #authorizer = null;
            #limits = null;
            #dispatch;
            constructor(location, options = {}) {
                this.#path = checkString(location, "location");
                checkObject(options, "options");
                // R2 (Sec L3): every option is read exactly once via
                // ownOpt; validation and #options both use the locals,
                // so a getter cannot change its value between checks.
                const optOpen = ownOpt(options, "open");
                if (optOpen !== undefined) checkBoolean(optOpen, "options.open");
                const optReadOnly = ownOpt(options, "readOnly");
                if (optReadOnly !== undefined) checkBoolean(optReadOnly, "options.readOnly");
                const optForeignKeys = ownOpt(options, "enableForeignKeyConstraints");
                if (optForeignKeys !== undefined) checkBoolean(optForeignKeys, "options.enableForeignKeyConstraints");
                const optDoubleQuotes = ownOpt(options, "enableDoubleQuotedStringLiterals");
                if (optDoubleQuotes !== undefined) checkBoolean(optDoubleQuotes, "options.enableDoubleQuotedStringLiterals");
                const optEnableLoadExtension = ownOpt(options, "enableLoadExtension");
                if (optEnableLoadExtension !== undefined) checkBoolean(optEnableLoadExtension, "options.enableLoadExtension");
                const optAllowExtension = ownOpt(options, "allowExtension");
                if (optAllowExtension !== undefined) checkBoolean(optAllowExtension, "options.allowExtension");
                const optDefensive = ownOpt(options, "defensive");
                if (optDefensive !== undefined) checkBoolean(optDefensive, "options.defensive");
                const optReadBigInts = ownOpt(options, "readBigInts");
                if (optReadBigInts !== undefined) checkBoolean(optReadBigInts, "options.readBigInts");
                const optReturnArrays = ownOpt(options, "returnArrays");
                if (optReturnArrays !== undefined) checkBoolean(optReturnArrays, "options.returnArrays");
                const optAllowBare = ownOpt(options, "allowBareNamedParameters");
                if (optAllowBare !== undefined) checkBoolean(optAllowBare, "options.allowBareNamedParameters");
                const optAllowUnknown = ownOpt(options, "allowUnknownNamedParameters");
                if (optAllowUnknown !== undefined) checkBoolean(optAllowUnknown, "options.allowUnknownNamedParameters");
                if (optEnableLoadExtension === true) {
                    throw stateError("Cannot enable extension loading because it was disabled at database creation.");
                }
                if (optAllowExtension === true) {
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
                    for (let i = 0; i < limitNames.length; i++) {
                        const name = limitNames[i];
                        const value = ownOpt(requestedLimits, name);
                        if (value === undefined) continue;
                        defineDataProp(limits, name, checkLimitValue(value));
                    }
                }
                this.#options = {
                    __proto__: null,
                    readOnly: optReadOnly ?? false,
                    foreignKeys: optForeignKeys ?? true,
                    doubleQuotes: optDoubleQuotes ?? false,
                    timeout,
                    defensive: optDefensive ?? true,
                    limits,
                    open: optOpen ?? true,
                    readBigInts: optReadBigInts ?? false,
                    returnArrays: optReturnArrays ?? false,
                    allowBareNamedParameters: optAllowBare ?? true,
                    allowUnknownNamedParameters: optAllowUnknown ?? false,
                };
                this.#state = { handle: null, statements: 0 };
                this.#dispatch = (kind, id, payload) => this.#dispatchCall(kind, id, payload);
                if (this.#options.open) this.open();
            }
            // R3 (Sec M2): every `bindings`/`extra` literal forwarded to
            // `host.sqlite*` (here and at the `sqliteOpen`/`sqliteBackup`/
            // `sqliteFunction`/`sqliteAggregate` call sites) is
            // null-prototype, so `Object.prototype.reset`/`cursorId`
            // pollution can never smuggle wire fields past the host reads.
            [kCall](action, sql = "", bindings = { __proto__: null, named: [], positional: [], bare: true, bigInts: false, allowUnknown: false, instance: 0, cursorId: 0 }, extra = { __proto__: null }) {
                if (!this.isOpen) throw stateError("database is not open");
                return host.sqlite(this.#state.handle, action, sql, bindings, extra, this.#dispatch);
            }
            [kGeneration]() { return this.#generation; }
            [kStatementCount]() { return this.#state.statements; }
            [kNextId]() { return this.#nextId++; }
            #dispatchCall(kind, id, payload) {
                const args = sqliteJsonParse(payload);
                if (kind === "scalar") {
                    const entry = sqliteMapGet(this.#functions, id);
                    if (entry === undefined || entry.type !== "scalar") throw typeError("Unknown SQLite function");
                    const result = sqliteReflectApply(entry.fn, undefined, decodeCallbackList(args, entry.useBigIntArguments));
                    return sqliteJsonStringify(encodeCallback(result));
                }
                if (kind === "aggregateStart") {
                    const entry = sqliteMapGet(this.#functions, id);
                    if (entry === undefined || entry.type !== "aggregate") throw typeError("Unknown SQLite aggregate");
                    const value = typeof entry.start === "function" ? entry.start() : entry.start;
                    return sqliteJsonStringify(encodeCallback(value));
                }
                if (kind === "aggregateStep" || kind === "aggregateInverse") {
                    const entry = sqliteMapGet(this.#functions, id);
                    if (entry === undefined || entry.type !== "aggregate") throw typeError("Unknown SQLite aggregate");
                    // values[0] is the accumulator; step/inverse receive
                    // (acc, ...rest) without a prototype-dispatched shift.
                    const values = decodeCallbackList(args, entry.useBigIntArguments);
                    const fn = kind === "aggregateStep" ? entry.step : entry.inverse;
                    return sqliteJsonStringify(encodeCallback(sqliteReflectApply(fn, undefined, values)));
                }
                if (kind === "aggregateResult") {
                    const entry = sqliteMapGet(this.#functions, id);
                    if (entry === undefined || entry.type !== "aggregate") throw typeError("Unknown SQLite aggregate");
                    const acc = decodeCallback(args[0] ?? { __proto__: null, k: "null" }, entry.useBigIntArguments);
                    return sqliteJsonStringify(encodeCallback(entry.result === undefined ? acc : entry.result(acc)));
                }
                if (kind === "authorize") {
                    const cb = this.#authorizer;
                    if (cb === null) return "0";
                    const action = args[0];
                    const arg1 = args[1];
                    const arg2 = args[2];
                    const database = args[3];
                    const accessor = args[4];
                    const code = cb(action, arg1, arg2, database, accessor);
                    if (code !== 0 && code !== 1 && code !== 2) {
                        throw rangeError("Authorizer callback returned a invalid authorization code");
                    }
                    return String(code);
                }
                if (kind === "progress") {
                    const entry = sqliteMapGet(this.#functions, id);
                    if (entry !== undefined) entry.fn({ totalPages: args[0], remainingPages: args[1] });
                    return "null";
                }
                throw typeError("Unknown SQLite callback");
            }
            open() {
                if (this.isOpen) throw stateError("database is already open");
                const opened = host.sqliteOpen(this.#path, {
                    __proto__: null,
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
                sqliteMapClear(this.#functions);
                sqliteMapClear(this.#functionKeys);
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
                const get = (name) => this[kCall]("limitGet", "", undefined, { __proto__: null, name }).limit;
                const set = (name, value) => {
                    if (value === null) throw typeError("Limit value must be a non-negative integer or Infinity.");
                    const checked = checkLimitValue(value);
                    this[kCall]("limitSet", "", undefined,
                        checked === Infinity ? { __proto__: null, name, reset: true } : { __proto__: null, name, value: checked });
                };
                const target = objectCreate(null);
                return new Proxy(target, {
                    get(_target, property) {
                        if (typeof property !== "string" || !sqliteSetHas(limitNameSet, property)) return undefined;
                        return get(property);
                    },
                    set(_target, property, value) {
                        if (typeof property !== "string" || !sqliteSetHas(limitNameSet, property)) return true;
                        set(property, value);
                        return true;
                    },
                    has(_target, property) { return typeof property === "string" && sqliteSetHas(limitNameSet, property); },
                    ownKeys() {
                        const keys = [];
                        for (let i = 0; i < limitNames.length; i++) defineDataProp(keys, i, limitNames[i]);
                        return keys;
                    },
                    getOwnPropertyDescriptor(_target, property) {
                        if (typeof property !== "string" || !sqliteSetHas(limitNameSet, property)) return undefined;
                        return { value: get(property), writable: true, enumerable: true, configurable: true };
                    },
                    defineProperty(_target, property, descriptor) {
                        if (typeof property !== "string" || !sqliteSetHas(limitNameSet, property)) return true;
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
                    sqliteMapSet(this.#functions, progressId, { type: "progress", fn: progress });
                }
                try {
                    return host.sqliteBackup(this.#state.handle, path, { __proto__: null, rate, source, target }, progressId, this.#dispatch);
                } finally {
                    if (progressId >= 0) sqliteMapDelete(this.#functions, progressId);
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
                // R2 (Sec L3): single-read locals, reused below.
                const optReadBigInts = ownOpt(options, "readBigInts");
                if (optReadBigInts !== undefined) checkBoolean(optReadBigInts, "options.readBigInts");
                const optReturnArrays = ownOpt(options, "returnArrays");
                if (optReturnArrays !== undefined) checkBoolean(optReturnArrays, "options.returnArrays");
                const optAllowBare = ownOpt(options, "allowBareNamedParameters");
                if (optAllowBare !== undefined) checkBoolean(optAllowBare, "options.allowBareNamedParameters");
                const optAllowUnknown = ownOpt(options, "allowUnknownNamedParameters");
                if (optAllowUnknown !== undefined) checkBoolean(optAllowUnknown, "options.allowUnknownNamedParameters");
                const optPersistent = ownOpt(options, "persistent");
                if (optPersistent !== undefined) checkBoolean(optPersistent, "options.persistent");
                if (!this.isOpen) throw stateError("database is not open");
                if (this.#state.statements >= maxStatements) throw rangeError("SQLite statement limit exceeded");
                const out = this[kCall]("prepare", sql);
                const instance = this.#nextId++;
                const statement = new StatementSync(token, this, this.#state, out.source ?? sql, {
                    bigInts: optReadBigInts ?? this.#options.readBigInts,
                    returnArrays: optReturnArrays ?? this.#options.returnArrays,
                    bare: optAllowBare ?? this.#options.allowBareNamedParameters,
                    allowUnknown: optAllowUnknown ?? this.#options.allowUnknownNamedParameters,
                    instance,
                });
                // NSQL-11: `persistent: true` statements are not finalized
                // by garbage collection; the caller must close() them.
                if (statementFinalizer && optPersistent !== true) {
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
                this[kCall]("defensive", "", undefined, { __proto__: null, active });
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
                // R2 (Sec L3): single-read option locals.
                const optDeterministic = ownOpt(options, "deterministic");
                if (optDeterministic !== undefined) checkBoolean(optDeterministic, "options.deterministic");
                const optDirectOnly = ownOpt(options, "directOnly");
                if (optDirectOnly !== undefined) checkBoolean(optDirectOnly, "options.directOnly");
                const optUseBigIntArguments = ownOpt(options, "useBigIntArguments");
                if (optUseBigIntArguments !== undefined) checkBoolean(optUseBigIntArguments, "options.useBigIntArguments");
                const optVarargs = ownOpt(options, "varargs");
                if (optVarargs !== undefined) checkBoolean(optVarargs, "options.varargs");
                const nArg = optVarargs === true ? -1 : fn.length;
                const functionKey = sqliteCanonicalName(name) + "\0" + nArg + "\0scalar";
                const id = this.#nextId++;
                sqliteMapSet(this.#functions, id, { type: "scalar", fn, useBigIntArguments: optUseBigIntArguments === true });
                try {
                    host.sqliteFunction(this.#state.handle, name, {
                        __proto__: null,
                        deterministic: optDeterministic === true,
                        directOnly: optDirectOnly === true,
                        varargs: optVarargs === true,
                        nArg,
                        window: false,
                    }, id);
                } catch (error) {
                    sqliteMapDelete(this.#functions, id);
                    throw error;
                }
                // R2 (Rev #1): the engine replaced any previous scalar
                // with this canonical key; drop its JS closure too.
                const replacedId = sqliteMapGet(this.#functionKeys, functionKey);
                if (replacedId !== undefined && replacedId !== id) {
                    sqliteMapDelete(this.#functions, replacedId);
                }
                sqliteMapSet(this.#functionKeys, functionKey, id);
            }
            aggregate(name, options) {
                if (!this.isOpen) throw stateError("database is not open");
                checkString(name, "name");
                checkObject(options, "options");
                if (!hasOwn(options, "start")) throw typeError('The "options.start" argument must be a function or a primitive value.');
                // R2 (Sec L3): each option read exactly once via ownOpt.
                const start = ownOpt(options, "start");
                const step = ownOpt(options, "step");
                if (step === undefined) throw typeError('The "options.step" argument must be a function.');
                checkFunction(step, "options.step");
                const resultOption = ownOpt(options, "result");
                if (resultOption !== undefined) checkFunction(resultOption, "options.result");
                const inverseOption = ownOpt(options, "inverse");
                if (inverseOption !== undefined) checkFunction(inverseOption, "options.inverse");
                const optDeterministic = ownOpt(options, "deterministic");
                if (optDeterministic !== undefined) checkBoolean(optDeterministic, "options.deterministic");
                const optDirectOnly = ownOpt(options, "directOnly");
                if (optDirectOnly !== undefined) checkBoolean(optDirectOnly, "options.directOnly");
                const optUseBigIntArguments = ownOpt(options, "useBigIntArguments");
                if (optUseBigIntArguments !== undefined) checkBoolean(optUseBigIntArguments, "options.useBigIntArguments");
                const optVarargs = ownOpt(options, "varargs");
                if (optVarargs !== undefined) checkBoolean(optVarargs, "options.varargs");
                const isWindow = inverseOption !== undefined;
                const nArg = optVarargs === true ? -1 : (step.length > 1 ? step.length - 1 : 0);
                const functionKey = sqliteCanonicalName(name) + "\0" + nArg + "\0" + (isWindow ? "window" : "aggregate");
                const id = this.#nextId++;
                sqliteMapSet(this.#functions, id, {
                    type: "aggregate",
                    start,
                    step,
                    useBigIntArguments: optUseBigIntArguments === true,
                    result: resultOption,
                    inverse: inverseOption ?? (() => { throw typeError("SQLite aggregate has no inverse"); }),
                });
                try {
                    host.sqliteAggregate(this.#state.handle, name, {
                        __proto__: null,
                        deterministic: optDeterministic === true,
                        directOnly: optDirectOnly === true,
                        varargs: optVarargs === true,
                        nArg,
                        window: isWindow,
                    }, id);
                } catch (error) {
                    sqliteMapDelete(this.#functions, id);
                    throw error;
                }
                // R2 (Rev #1): drop the replaced aggregate closure.
                const replacedId = sqliteMapGet(this.#functionKeys, functionKey);
                if (replacedId !== undefined && replacedId !== id) {
                    sqliteMapDelete(this.#functions, replacedId);
                }
                sqliteMapSet(this.#functionKeys, functionKey, id);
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
                this[kCall]("deserialize", dbName, undefined, { __proto__: null, buffer: host.bufferEncode(bytes, "base64") });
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
            #expandedDirty = true;
            // R2 (Rev #2): encoded-bindings snapshot for lazy
            // expandedSQL, immune to later caller mutation.
            #lastBindings = null;
            // R2 (Rev #3): cursor id of the one active iterate()
            // iterator on this statement, 0 when none is active.
            #activeCursorId = 0;
            #bigInts;
            #returnArrays;
            #bare;
            #allowUnknown;
            #instance;
            constructor(secret, database, databaseState, source, options) {
                if (secret !== token) throw typeError("Illegal constructor");
                this.#database = database;
                this.#databaseState = databaseState;
                this.#state = options;
                this.#source = source;
                this.#expanded = null;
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
                // Finalize any live iterate() cursor first (NSQL-03).
                try {
                    this.#database[kCall]("iterateClose", "", undefined, {
                        __proto__: null,
                        instance: this.#instance,
                        cursorId: this.#activeCursorId,
                    });
                } catch {}
                this.#state = null;
                // R2 (Rev #3): release retained execution buffers (up to
                // the 32 MiB binding budget) and cursor state on close.
                this.#lastBindings = null;
                this.#expanded = null;
                this.#expandedDirty = true;
                this.#activeCursorId = 0;
                if (statementFinalizer) finalizationUnregister(statementFinalizer, this);
                try {
                    this.#database[kCall]("closeStatement", "", undefined, { __proto__: null, instance: this.#instance });
                } finally {
                    this.#databaseState.statements--;
                }
            }
            [Symbol.dispose]() { this.close(); }
            #call(action, args) {
                this.#require();
                const bindings = encodeBindings(args);
                bindings.bare = this.#bare;
                bindings.bigInts = this.#bigInts;
                bindings.allowUnknown = this.#allowUnknown;
                bindings.instance = this.#instance;
                bindings.cursorId = 0;
                const out = this.#database[kCall](action, this.#source, bindings);
                // NSQL-02/R2: remember an encoded snapshot of the
                // bindings for a lazy expandedSQL read instead of
                // expanding (and retaining) on every call. The snapshot
                // is taken from the encoded wire values, so caller-side
                // mutation after execution cannot change the expansion.
                if (action !== "columns") {
                    this.#lastBindings = snapshotBindings(bindings);
                    this.#expanded = null;
                    this.#expandedDirty = true;
                }
                return out;
            }
            all(...params) { return decodeRows(this.#call("all", params), this.#returnArrays); }
            get(...params) { return decodeRows(this.#call("get", params), this.#returnArrays)[0]; }
            run(...params) {
                const out = this.#call("run", params);
                return { changes: decodeValue(out.changes), lastInsertRowid: decodeValue(out.lastInsertRowid) };
            }
            iterate(...params) {
                this.#require();
                const statement = this;
                // R2 (Rev #3): each iterate() allocates a fresh monotonic
                // cursor id and becomes the statement's one active
                // cursor. Starting a new iterator closes the previous
                // host cursor; the previous JS iterator is invalidated
                // and its next()/return() throw ERR_INVALID_STATE.
                const cursorId = statement.#database[kNextId]();
                const previousCursorId = statement.#activeCursorId;
                statement.#activeCursorId = cursorId;
                if (previousCursorId !== 0) {
                    try {
                        statement.#database[kCall]("iterateClose", "", undefined, {
                            __proto__: null,
                            instance: statement.#instance,
                            cursorId: previousCursorId,
                        });
                    } catch {}
                }
                let started = false;
                let finished = false;
                const clearActive = () => {
                    if (statement.#activeCursorId === cursorId) statement.#activeCursorId = 0;
                };
                const assertActive = () => {
                    if (statement.#activeCursorId !== cursorId) {
                        throw stateError("iterator was invalidated");
                    }
                };
                const callCursor = (action, args) => {
                    statement.#require();
                    const bindings = encodeBindings(args);
                    bindings.bare = statement.#bare;
                    bindings.bigInts = statement.#bigInts;
                    bindings.allowUnknown = statement.#allowUnknown;
                    bindings.instance = statement.#instance;
                    bindings.cursorId = cursorId;
                    const snapshot = action === "iterateStart" ? snapshotBindings(bindings) : null;
                    const out = statement.#database[kCall](action, statement.#source, bindings);
                    if (snapshot !== null) {
                        statement.#lastBindings = snapshot;
                        statement.#expanded = null;
                        statement.#expandedDirty = true;
                    }
                    return out;
                };
                const closeCursor = () => {
                    if (finished) return;
                    finished = true;
                    clearActive();
                    if (started) {
                        try { callCursor("iterateClose", []); } catch {}
                    }
                };
                // NSQL-03: true streaming — prepare+bind once on start, then
                // one host step per row. Breaking out of for..of (or
                // return()/throw()) finalizes the cursor immediately.
                return {
                    next() {
                        if (finished) return { value: undefined, done: true };
                        assertActive();
                        try {
                            for (;;) {
                                const wasStarted = started;
                                const out = callCursor(
                                    wasStarted ? "iterateNext" : "iterateStart",
                                    wasStarted ? [] : params,
                                );
                                if (!wasStarted) started = true;
                                if (out.rows && out.rows.length > 0) {
                                    return { value: decodeRows(out, statement.#returnArrays)[0], done: false };
                                }
                                if (wasStarted) {
                                    finished = true;
                                    clearActive();
                                    return { value: undefined, done: true };
                                }
                            }
                        } catch (error) {
                            closeCursor();
                            throw error;
                        }
                    },
                    return(value) {
                        if (!finished) assertActive();
                        closeCursor();
                        return { value, done: true };
                    },
                    throw(error) {
                        closeCursor();
                        throw error;
                    },
                    [Symbol.iterator]() { return this; },
                };
            }
            columns() {
                const infos = this.#call("columns", []).columns;
                const columns = [];
                for (let i = 0; i < infos.length; i++) {
                    const info = infos[i];
                    const column = objectCreate(null);
                    const keys = objectKeys(info);
                    for (let j = 0; j < keys.length; j++) {
                        defineDataProp(column, keys[j], info[keys[j]]);
                    }
                    defineDataProp(columns, i, column);
                }
                return columns;
            }
            stat(counter) {
                this.#require();
                if (typeof counter !== "string") throw typeError('The "counter" argument must be a string.');
                const out = this.#database[kCall]("stat", this.#source, undefined,
                    { __proto__: null, counter, resetStats: false, instance: this.#instance });
                return out.stat;
            }
            resetStats() {
                this.#require();
                this.#database[kCall]("resetStats", this.#source, undefined,
                    { __proto__: null, instance: this.#instance });
            }
            get sourceSQL() { this.#require(); return this.#source; }
            get expandedSQL() {
                this.#require();
                if (this.#expandedDirty) {
                    // NSQL-02/R2: expand lazily from the encoded snapshot
                    // taken at execution time; a null result (expansion
                    // unavailable/too large) clears the value instead of
                    // retaining a stale one.
                    const bindings = this.#lastBindings !== null
                        ? bindingsFromSnapshot(this.#lastBindings)
                        : encodeBindings([]);
                    bindings.bare = this.#bare;
                    bindings.bigInts = this.#bigInts;
                    bindings.allowUnknown = this.#allowUnknown;
                    bindings.instance = this.#instance;
                    bindings.cursorId = 0;
                    const out = this.#database[kCall]("expanded", this.#source, bindings);
                    this.#expanded = typeof out.expanded === "string" ? out.expanded : null;
                    this.#expandedDirty = false;
                }
                return this.#expanded;
            }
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
                // NSQL-01: the store can never hold more live statements
                // than the per-database budget, so clamp capacity to it
                // (the previous 1000 default always threw at template 257).
                this.#capacity = capacity < maxStatements ? capacity : maxStatements;
                this.#generation = database[kGeneration]();
            }
            get capacity() { return this.#capacity; }
            get size() { return sqliteMapSizeGet(this.#cache); }
            get db() { return this.#database; }
            #checkGeneration() {
                const generation = this.#database[kGeneration]();
                if (generation !== this.#generation) {
                    // Statements prepared before close/open belong to the old
                    // database generation and must never be reused.
                    sqliteMapClear(this.#cache);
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
                let statement = sqliteMapGet(this.#cache, sql);
                if (statement !== undefined) {
                    sqliteMapDelete(this.#cache, sql);
                } else {
                    // Evict on either bound (NSQL-01): the store capacity,
                    // or the live-statement budget once statements prepared
                    // outside this store consume part of it. The oldest
                    // key is the first insertion-ordered forEach entry —
                    // no iterator-protocol dispatch is involved (R2).
                    while (
                        sqliteMapSizeGet(this.#cache) > 0
                        && (sqliteMapSizeGet(this.#cache) >= this.#capacity
                            || this.#database[kStatementCount]() >= maxStatements)
                    ) {
                        let oldest;
                        sqliteMapForEach(this.#cache, (_value, key) => {
                            if (oldest === undefined) oldest = key;
                        });
                        const evicted = sqliteMapGet(this.#cache, oldest);
                        sqliteMapDelete(this.#cache, oldest);
                        if (evicted !== undefined) {
                            try { evicted.close(); } catch {}
                        }
                    }
                    statement = this.#database.prepare(sql);
                }
                sqliteMapSet(this.#cache, sql, statement);
                return statement;
            }
            all(strings, ...values) { const stmt = this.#prepare(strings, values); return sqliteReflectApply(stmt.all, stmt, values); }
            get(strings, ...values) { const stmt = this.#prepare(strings, values); return sqliteReflectApply(stmt.get, stmt, values); }
            run(strings, ...values) { const stmt = this.#prepare(strings, values); return sqliteReflectApply(stmt.run, stmt, values); }
            iterate(strings, ...values) { const stmt = this.#prepare(strings, values); return sqliteReflectApply(stmt.iterate, stmt, values); }
            clear() {
                const statements = [];
                let count = 0;
                sqliteMapForEach(this.#cache, (statement) => {
                    defineDataProp(statements, count, statement);
                    count++;
                });
                for (let i = 0; i < statements.length; i++) {
                    try { statements[i].close(); } catch {}
                }
                sqliteMapClear(this.#cache);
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
