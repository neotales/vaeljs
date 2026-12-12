    const sqliteMod = typeof host.sqlite !== "function" ? undefined : (() => {
        const token = Symbol();
        const maxBytes = 32 * 1024 * 1024;
        const sqliteError = (code, message) => makeNodeError(makeError, code, message);
        const unimplemented = () => { throw sqliteError("ERR_NOT_IMPLEMENTED", "SQLite operation is not implemented"); };
        const stateError = (message) => sqliteError("ERR_INVALID_STATE", message);
        const statementFinalizer = NativeFinalizationRegistry === undefined ? null
            : new NativeFinalizationRegistry((state) => { state.statements--; });
        const checkText = (value, name) => {
            if (typeof value !== "string" || value.includes("\0")) throw new TypeError(`${name} must be a string without NUL`);
            return value;
        };
        function dbCall(state, action, sql = "", args = {}) {
            if (state.handle === null) throw stateError("Database is not open");
            return host.sqlite(state.handle, action, sql, args);
        }

        class DatabaseSync {
            #path;
            #options;
            #state;
            constructor(location, options = {}) {
                this.#path = checkText(location, "location");
                if (options === null || typeof options !== "object") throw new TypeError("Expected SQLite options");
                for (const key of ["open", "readOnly", "enableForeignKeyConstraints", "enableDoubleQuotedStringLiterals", "allowExtension"]) {
                    if (options[key] !== undefined && typeof options[key] !== "boolean") throw new TypeError(`${key} must be boolean`);
                }
                if (options.allowExtension) throw sqliteError("ERR_SQLITE_EXTENSION_DISABLED", "SQLite extensions are disabled");
                const timeout = options.timeout ?? 0;
                if (!bootNumberIsSafeInteger(timeout) || timeout < 0 || timeout > 60_000) throw new RangeError("Invalid SQLite timeout");
                this.#options = { readOnly: options.readOnly ?? false, foreignKeys: options.enableForeignKeyConstraints ?? true,
                    doubleQuotes: options.enableDoubleQuotedStringLiterals ?? false, timeout };
                this.#state = { handle: null, statements: 0 };
                if (options.open ?? true) this.open();
            }
            open() {
                if (this.isOpen) throw stateError("Database is already open");
                this.#state = { handle: host.sqliteOpen(this.#path, this.#options), statements: 0 };
            }
            close() {
                dbCall(this.#state, "close");
                this.#state.handle = null;
            }
            get isOpen() { return this.#state.handle !== null; }
            get isTransaction() { return this.isOpen && dbCall(this.#state, "transaction").transaction; }
            exec(sql) { dbCall(this.#state, "exec", checkText(sql, "sql")); }
            prepare(sql) {
                checkText(sql, "sql");
                const state = this.#state;
                if (state.statements >= 256) throw new RangeError("SQLite statement limit exceeded");
                const { source, expanded } = dbCall(state, "prepare", sql);
                return new StatementSync(token, state, source, expanded);
            }
            location(dbName = "main") { return dbCall(this.#state, "location", checkText(dbName, "dbName")).location; }
            function() { unimplemented(); }
            [Symbol.dispose]() { if (this.isOpen) this.close(); }
        }

        function bindings(args, bare, bigInts) {
            let budget = maxBytes;
            function charge(size) {
                budget -= size;
                if (budget < 0) throw new RangeError("SQLite binding data exceeds 32 MiB");
            }
            function encode(value) {
                charge(24);
                if (value === null) return "Null";
                if (typeof value === "number") return { Real: value };
                if (typeof value === "bigint") {
                    if (value < -9223372036854775808n || value > 9223372036854775807n) throw new RangeError("SQLite BigInt is outside the signed 64-bit range");
                    return { Integer: String(value) };
                }
                if (typeof value === "string") {
                    charge(value.length * 3);
                    return { Text: value };
                }
                if (taTagOf(value) === "Uint8Array") {
                    const bytes = readViewSlice(value);
                    if (bytes !== null && !isSharedArrayBuffer(taBufferOf(bytes))) {
                        const length = taByteLengthOf(bytes);
                        charge(length);
                        const copy = new makeUint8Array(length);
                        typedArraySet(copy, bytes);
                        return { Blob: copy };
                    }
                }
                throw new TypeError("SQLite values must be null, Number, BigInt, string, or Uint8Array");
            }
            let named = [];
            const first = args[0];
            if (first !== null && typeof first === "object" && !bootArrayBufferIsView(first)) {
                named = objectKeys(first).map((key) => {
                    charge(key.length * 3);
                    return [checkText(key, "parameter name"), encode(first[key])];
                });
                args = args.slice(1);
            }
            return { named, positional: args.map(encode), bare, bigInts };
        }

        function decode(value) {
            if (value === "Null") return null;
            if (hasOwn(value, "Integer")) return BigInt(value.Integer);
            if (hasOwn(value, "Real")) return value.Real;
            if (hasOwn(value, "Text")) return value.Text;
            return value.Blob;
        }

        class StatementSync {
            #state;
            constructor(secret, database, sql, expanded) {
                if (secret !== token) throw new TypeError("Illegal constructor");
                this.#state = { database, sql, expanded, bare: true, bigInts: false };
                database.statements++;
                if (statementFinalizer) finalizationRegister(statementFinalizer, this, database, this);
            }
            #requireState() {
                if (this.#state === null) throw stateError("Statement is closed");
                if (this.#state.database.handle === null) throw stateError("Database is not open");
                return this.#state;
            }
            close() {
                const state = this.#state;
                if (state === null) return;
                this.#state = null;
                if (statementFinalizer) finalizationUnregister(statementFinalizer, this);
                state.database.statements--;
            }
            [Symbol.dispose]() { this.close(); }
            #call(action, args) {
                const state = this.#requireState();
                const out = dbCall(state.database, action, state.sql, bindings(args, state.bare, state.bigInts));
                if (action !== "columns") state.expanded = out.expanded;
                return out;
            }
            #rows(action, args) {
                const out = this.#call(action, args);
                return out.rows.map((values) => {
                    const row = objectCreate(null);
                    for (let i = 0; i < out.names.length; i++) row[out.names[i]] = decode(values[i]);
                    return row;
                });
            }
            all(...params) { return this.#rows("all", params); }
            get(...params) { return this.#rows("get", params)[0]; }
            run(...params) {
                const out = this.#call("run", params);
                return { changes: decode(out.changes), lastInsertRowid: decode(out.lastInsertRowid) };
            }
            iterate(...params) { return this.all(...params)[Symbol.iterator](); }
            columns() {
                return this.#call("columns", []).columns.map((info) => {
                    const column = objectCreate(null);
                    for (const key of objectKeys(info)) column[key] = info[key];
                    return column;
                });
            }
            get sourceSQL() { return this.#requireState().sql; }
            get expandedSQL() { return this.#requireState().expanded; }
            setAllowBareNamedParameters(value) {
                const state = this.#requireState();
                if (typeof value !== "boolean") throw new TypeError("Expected a boolean");
                state.bare = value;
            }
            setReadBigInts(value) {
                const state = this.#requireState();
                if (typeof value !== "boolean") throw new TypeError("Expected a boolean");
                state.bigInts = value;
            }
        }
        const constants = objectFreeze({
            SQLITE_CHANGESET_OMIT: 0, SQLITE_CHANGESET_REPLACE: 1, SQLITE_CHANGESET_ABORT: 2,
            SQLITE_CHANGESET_DATA: 1, SQLITE_CHANGESET_NOTFOUND: 2, SQLITE_CHANGESET_CONFLICT: 3,
            SQLITE_CHANGESET_CONSTRAINT: 4, SQLITE_CHANGESET_FOREIGN_KEY: 5,
            SQLITE_OK: 0, SQLITE_DENY: 1, SQLITE_IGNORE: 2,
        });
        return { DatabaseSync, StatementSync, constants, async backup() { unimplemented(); } };
    })();
