((internalBridge) => {
    const dbOps = Deno.core.ops;
    const opOpen = dbOps.op_vael_db_open;
    const opOpenSqlite = dbOps.op_vael_db_open_sqlite;
    const opExecute = dbOps.op_vael_db_execute;
    const opQuery = dbOps.op_vael_db_query;
    const opQueryOne = dbOps.op_vael_db_query_one;
    const opClose = dbOps.op_vael_db_close;
    const opTxBegin = dbOps.op_vael_db_tx_begin;
    const opTxExecute = dbOps.op_vael_db_tx_execute;
    const opTxQuery = dbOps.op_vael_db_tx_query;
    const opTxQueryOne = dbOps.op_vael_db_tx_query_one;
    const opTxCommit = dbOps.op_vael_db_tx_commit;
    const opTxRollback = dbOps.op_vael_db_tx_rollback;
    const opTxSavepoint = dbOps.op_vael_db_tx_savepoint;
    const opIsProxy = dbOps.op_vael_db_is_proxy;
    const opQueryToSql = dbOps.op_vael_db_query_to_sql;
    const opQueryExecute = dbOps.op_vael_db_query_execute;
    const opQueryAll = dbOps.op_vael_db_query_all;
    const opQueryFirst = dbOps.op_vael_db_query_first;
    const opQueryStrictOne = dbOps.op_vael_db_query_strict_one;
    const opQueryOneCardinality = dbOps.op_vael_db_query_one_cardinality;
    const opQueryExists = dbOps.op_vael_db_query_exists;

    const dbError = Error;
    const dbTypeError = TypeError;
    const dbFreeze = Object.freeze;
    const dbCreate = Object.create;
    const dbDefineProperty = Object.defineProperty;
    const dbHasOwn = Object.hasOwn;
    const dbKeys = Object.keys;
    const dbGetOwnPropDesc = Object.getOwnPropertyDescriptor;
    const dbGetProto = Object.getPrototypeOf;
    const dbObjectProto = Object.prototype;
    const dbIsArray = Array.isArray;
    const dbArrayFrom = Array.from;
    const dbJsonStringify = JSON.stringify;
    const dbMap = Map;
    const dbSet = Set;
    const dbAsyncDispose =
        typeof Symbol.asyncDispose === "symbol" ? Symbol.asyncDispose : null;

    /**
     * Sanitized database error with a stable screaming-snake-case `code`.
     */
    class DbError extends dbError {
        constructor(code, message, databaseKind, reason, constraintKind) {
            super(message);
            dbDefineProperty(this, "name", {
                __proto__: null,
                value: "DbError",
                writable: true,
                enumerable: false,
                configurable: true,
            });
            dbDefineProperty(this, "code", {
                __proto__: null,
                value: code,
                writable: true,
                enumerable: true,
                configurable: true,
            });
            if (typeof databaseKind === "string") {
                dbDefineProperty(this, "databaseKind", {
                    __proto__: null,
                    value: databaseKind,
                    writable: true,
                    enumerable: true,
                    configurable: true,
                });
            }
            if (typeof reason === "string") {
                dbDefineProperty(this, "reason", {
                    __proto__: null,
                    value: reason,
                    writable: true,
                    enumerable: true,
                    configurable: true,
                });
            }
            if (typeof constraintKind === "string") {
                dbDefineProperty(this, "constraintKind", {
                    __proto__: null,
                    value: constraintKind,
                    writable: true,
                    enumerable: true,
                    configurable: true,
                });
            }
        }
    }

    function unwrap(outcome) {
        if (outcome.ok) return outcome;
        throw new DbError(
            outcome.code,
            outcome.message,
            outcome.databaseKind,
            outcome.reason,
            outcome.constraintKind,
        );
    }

    function isPlainObject(val) {
        if (val === null || typeof val !== "object" || opIsProxy(val) || dbIsArray(val)) {
            return false;
        }
        const proto = dbGetProto(val);
        return proto === null || proto === dbObjectProto;
    }

    function isPlainArray(val) {
        return dbIsArray(val) && !opIsProxy(val);
    }

    function readOwnProp(obj, key, errMsg) {
        if (!dbHasOwn(obj, key)) return undefined;
        const desc = dbGetOwnPropDesc(obj, key);
        if (!desc || !dbHasOwn(desc, "value") || dbHasOwn(desc, "get") || dbHasOwn(desc, "set")) {
            throw new DbError("INVALID_PARAM", errMsg);
        }
        return desc.value;
    }

    function readOwnDataEntries(obj, errMsg) {
        if (!isPlainObject(obj)) {
            throw new DbError("INVALID_PARAM", errMsg);
        }
        const keys = dbKeys(obj);
        const entries = [];
        for (let i = 0; i < keys.length; i++) {
            const key = keys[i];
            const desc = dbGetOwnPropDesc(obj, key);
            if (!desc || !dbHasOwn(desc, "value") || dbHasOwn(desc, "get") || dbHasOwn(desc, "set")) {
                throw new DbError("INVALID_PARAM", errMsg);
            }
            entries.push([key, desc.value]);
        }
        return entries;
    }

    function getKind(val) {
        if (val === null || typeof val !== "object" || opIsProxy(val) || dbIsArray(val)) return null;
        if (!dbHasOwn(val, "__vaelDbKind")) return null;
        const desc = dbGetOwnPropDesc(val, "__vaelDbKind");
        if (!desc || !dbHasOwn(desc, "value") || typeof desc.value !== "string") return null;
        return desc.value;
    }

    function cloneArray(arr) {
        const out = new Array(arr.length);
        for (let i = 0; i < arr.length; i++) {
            out[i] = arr[i];
        }
        return out;
    }

    function shiftParamIndices(node, offset) {
        if (offset === 0 || node === null || typeof node !== "object") {
            return node;
        }
        if (dbIsArray(node)) {
            const out = new Array(node.length);
            for (let i = 0; i < node.length; i++) {
                out[i] = shiftParamIndices(node[i], offset);
            }
            return out;
        }
        const kind = readOwnProp(node, "kind", "invalid AST node");
        if (kind === "param") {
            const index = readOwnProp(node, "index", "invalid param node");
            return dbFreeze({ __proto__: null, kind: "param", index: index + offset });
        }
        if (kind === "raw") {
            const sqlText = readOwnProp(node, "sql", "invalid raw node");
            const paramIndices = readOwnProp(node, "paramIndices", "invalid raw node");
            const shifted = [];
            if (dbIsArray(paramIndices)) {
                for (let i = 0; i < paramIndices.length; i++) {
                    shifted.push(paramIndices[i] + offset);
                }
            }
            const out = { __proto__: null, kind: "raw", sql: sqlText, paramIndices: dbFreeze(shifted) };
            const inlineParams = readOwnProp(node, "params", "invalid raw node");
            if (inlineParams !== undefined) out.params = inlineParams;
            return dbFreeze(out);
        }
        const out = dbCreate(null);
        const keys = dbKeys(node);
        for (let i = 0; i < keys.length; i++) {
            const k = keys[i];
            out[k] = shiftParamIndices(readOwnProp(node, k, "invalid AST node"), offset);
        }
        return dbFreeze(out);
    }

    function appendSubParams(targetParams, subParams, node) {
        const offset = targetParams.length;
        if (subParams && subParams.length > 0) {
            for (let i = 0; i < subParams.length; i++) {
                targetParams.push(subParams[i]);
            }
        }
        return shiftParamIndices(node, offset);
    }

    function normalizeTableRef(t) {
        if (typeof t === "string") {
            return dbFreeze({ __proto__: null, __vaelDbKind: "table", name: t });
        }
        if (getKind(t) === "table") {
            return t;
        }
        if (!isPlainObject(t)) {
            throw new DbError("INVALID_PARAM", "table must be a string or table reference");
        }
        const entries = readOwnDataEntries(t, "table reference must be a plain object");
        let name;
        let schema;
        let as;
        for (let i = 0; i < entries.length; i++) {
            const [k, v] = entries[i];
            if (k === "name") {
                if (typeof v !== "string") throw new DbError("INVALID_PARAM", "table.name must be a string");
                name = v;
            } else if (k === "schema") {
                if (v !== undefined) {
                    if (typeof v !== "string") throw new DbError("INVALID_PARAM", "table.schema must be a string");
                    schema = v;
                }
            } else if (k === "as") {
                if (v !== undefined) {
                    if (typeof v !== "string") throw new DbError("INVALID_PARAM", "table.as must be a string");
                    as = v;
                }
            } else {
                throw new DbError("INVALID_PARAM", "table reference contains an unknown property");
            }
        }
        if (typeof name !== "string") {
            throw new DbError("INVALID_PARAM", "table reference requires a string name");
        }
        const out = { __proto__: null, __vaelDbKind: "table", name };
        if (schema !== undefined) out.schema = schema;
        if (as !== undefined) out.as = as;
        return dbFreeze(out);
    }

    function tableRefToAst(t) {
        const out = { __proto__: null, name: t.name };
        if (t.schema !== undefined) out.schema = t.schema;
        if (t.as !== undefined) out.as = t.as;
        return dbFreeze(out);
    }

    function table(name, opts) {
        if (typeof name !== "string") {
            throw new DbError("INVALID_PARAM", "table name must be a string");
        }
        let schema;
        let as;
        if (opts !== undefined) {
            const entries = readOwnDataEntries(opts, "table options must be a plain object");
            for (let i = 0; i < entries.length; i++) {
                const [k, v] = entries[i];
                if (k === "schema") {
                    if (v !== undefined) {
                        if (typeof v !== "string") throw new DbError("INVALID_PARAM", "table schema must be a string");
                        schema = v;
                    }
                } else if (k === "as") {
                    if (v !== undefined) {
                        if (typeof v !== "string") throw new DbError("INVALID_PARAM", "table alias must be a string");
                        as = v;
                    }
                } else {
                    throw new DbError("INVALID_PARAM", "table options contain an unknown field");
                }
            }
        }
        const out = { __proto__: null, __vaelDbKind: "table", name };
        if (schema !== undefined) out.schema = schema;
        if (as !== undefined) out.as = as;
        return dbFreeze(out);
    }

    function col(tableOrColumn, column) {
        if (column === undefined) {
            if (typeof tableOrColumn !== "string") {
                throw new DbError("INVALID_PARAM", "column name must be a string");
            }
            return dbFreeze({
                __proto__: null,
                __vaelDbKind: "column",
                column: tableOrColumn,
            });
        }
        if (typeof tableOrColumn !== "string" || typeof column !== "string") {
            throw new DbError("INVALID_PARAM", "table and column names must be strings");
        }
        return dbFreeze({
            __proto__: null,
            __vaelDbKind: "column",
            table: tableOrColumn,
            column,
        });
    }

    function makeExpr(ast, params) {
        return dbFreeze({
            __proto__: null,
            __vaelDbKind: "expr",
            ast: dbFreeze(ast),
            params: dbFreeze(params),
        });
    }

    function toColumnExprAst(item, targetParams) {
        if (typeof item === "string") {
            return dbFreeze({ __proto__: null, kind: "col", column: item });
        }
        const kind = getKind(item);
        if (kind === "column") {
            const out = { __proto__: null, kind: "col", column: item.column };
            if (item.table !== undefined) out.table = item.table;
            return dbFreeze(out);
        }
        if (kind === "expr") {
            return appendSubParams(targetParams, item.params, item.ast);
        }
        if (kind === "sql_fragment") {
            return appendSubParams(targetParams, item.params, {
                __proto__: null,
                kind: "sql_fragment",
                segments: item.segments,
            });
        }
        throw new DbError("INVALID_PARAM", "expected column name, column ref, or expression");
    }

    function toValueExprAst(val, targetParams) {
        const kind = getKind(val);
        if (kind === "column") {
            const out = { __proto__: null, kind: "col", column: val.column };
            if (val.table !== undefined) out.table = val.table;
            return dbFreeze(out);
        }
        if (kind === "expr") {
            return appendSubParams(targetParams, val.params, val.ast);
        }
        if (kind === "sql_fragment") {
            return appendSubParams(targetParams, val.params, {
                __proto__: null,
                kind: "sql_fragment",
                segments: val.segments,
            });
        }
        const idx = targetParams.length;
        targetParams.push(val);
        return dbFreeze({ __proto__: null, kind: "param", index: idx });
    }

    function makeFuncExpr(name, args, distinct) {
        if (typeof name !== "string") {
            throw new DbError("INVALID_PARAM", "SQL function name must be a string");
        }
        const params = [];
        const compiledArgs = [];
        const isCount = name.toUpperCase() === "COUNT";
        for (let i = 0; i < args.length; i++) {
            const arg = args[i];
            if (isCount && arg === "*") {
                compiledArgs.push(dbFreeze({ __proto__: null, kind: "wildcard" }));
            } else {
                compiledArgs.push(toValueExprAst(arg, params));
            }
        }
        return makeExpr(
            { __proto__: null, kind: "func", name, args: dbFreeze(compiledArgs), distinct },
            params,
        );
    }

    function func(name, ...args) {
        return makeFuncExpr(name, args, false);
    }

    dbDefineProperty(func, "distinct", {
        __proto__: null,
        value: (name, ...args) => makeFuncExpr(name, args, true),
        enumerable: true,
        writable: false,
        configurable: false,
    });

    function makeSqlFragment(segments, params, previewSql) {
        const frozenSegments = dbFreeze(segments);
        const frozenParams = dbFreeze(params);
        const frag = {
            __proto__: null,
            __vaelDbKind: "sql_fragment",
            sql: previewSql,
            params: frozenParams,
            segments: frozenSegments,
            toSql(dialect) {
                if (typeof dialect !== "string") {
                    throw new DbError(
                        "INVALID_PARAM",
                        "dialect is required when calling toSql() on a standalone sql fragment",
                    );
                }
                const ast = { __proto__: null, kind: "sql_fragment", segments: frozenSegments };
                return unwrap(opQueryToSql(dialect, ast, frozenParams)).value;
            },
        };
        return dbFreeze(frag);
    }

    function appendFragmentValue(segments, params, previewParts, val) {
        const kind = getKind(val);
        if (kind === "sql_fragment") {
            const offset = params.length;
            for (let i = 0; i < val.params.length; i++) {
                params.push(val.params[i]);
            }
            for (let i = 0; i < val.segments.length; i++) {
                const seg = val.segments[i];
                segments.push(offset === 0 ? seg : shiftParamIndices(seg, offset));
            }
            previewParts.push(val.sql);
            return;
        }
        if (kind === "column") {
            const seg = { __proto__: null, kind: "ident", column: val.column };
            if (val.table !== undefined) seg.table = val.table;
            segments.push(dbFreeze(seg));
            previewParts.push(val.table !== undefined ? `"${val.table}"."${val.column}"` : `"${val.column}"`);
            return;
        }
        if (kind === "table") {
            const seg = { __proto__: null, kind: "ident", column: val.name };
            if (val.schema !== undefined) seg.table = val.schema;
            segments.push(dbFreeze(seg));
            previewParts.push(val.schema !== undefined ? `"${val.schema}"."${val.name}"` : `"${val.name}"`);
            return;
        }
        const idx = params.length;
        params.push(val);
        segments.push(dbFreeze({ __proto__: null, kind: "param", index: idx }));
        previewParts.push("?");
    }

    function sql(strings, ...values) {
        if (!dbIsArray(strings) || strings.length === 0) {
            throw new DbError("INVALID_PARAM", "sql must be called as a tagged template literal");
        }
        const segments = [];
        const params = [];
        const previewParts = [];
        for (let i = 0; i < strings.length; i++) {
            const text = strings[i];
            if (typeof text !== "string") {
                throw new DbError("INVALID_PARAM", "sql template strings must be strings");
            }
            if (text.length > 0) {
                segments.push(dbFreeze({ __proto__: null, kind: "text", text }));
                previewParts.push(text);
            }
            if (i < values.length) {
                appendFragmentValue(segments, params, previewParts, values[i]);
            }
        }
        return makeSqlFragment(segments, params, previewParts.join(""));
    }

    function makeTypedParam(type, value) {
        return dbFreeze({
            __proto__: null,
            __vaelDbKind: "typed_param",
            type,
            value,
        });
    }

    dbDefineProperty(sql, "ident", {
        __proto__: null,
        value: (name) => {
            if (typeof name !== "string") {
                throw new DbError("INVALID_PARAM", "sql.ident name must be a string");
            }
            return dbFreeze({ __proto__: null, __vaelDbKind: "column", column: name });
        },
        enumerable: true,
        writable: false,
        configurable: false,
    });
    dbDefineProperty(sql, "col", {
        __proto__: null,
        value: (tableName, colName) => col(tableName, colName),
        enumerable: true,
        writable: false,
        configurable: false,
    });
    dbDefineProperty(sql, "raw", {
        __proto__: null,
        value: (text, rawParams) => {
            if (typeof text !== "string") {
                throw new DbError("INVALID_PARAM", "sql.raw text must be a string");
            }
            const params = [];
            const paramIndices = [];
            if (rawParams !== undefined) {
                if (!isPlainArray(rawParams)) {
                    throw new DbError("INVALID_PARAM", "sql.raw params must be an array");
                }
                for (let i = 0; i < rawParams.length; i++) {
                    const desc = dbGetOwnPropDesc(rawParams, i);
                    if (!desc || !dbHasOwn(desc, "value") || dbHasOwn(desc, "get")) {
                        throw new DbError("INVALID_PARAM", "sql.raw params must be a dense data array");
                    }
                    paramIndices.push(params.length);
                    params.push(desc.value);
                }
            }
            const seg = dbFreeze({
                __proto__: null,
                kind: "raw",
                sql: text,
                paramIndices: dbFreeze(paramIndices),
            });
            return makeSqlFragment([seg], params, text);
        },
        enumerable: true,
        writable: false,
        configurable: false,
    });
    dbDefineProperty(sql, "join", {
        __proto__: null,
        value: (parts, separator = ", ") => {
            if (!isPlainArray(parts)) {
                throw new DbError("INVALID_PARAM", "sql.join parts must be an array");
            }
            if (typeof separator !== "string") {
                throw new DbError("INVALID_PARAM", "sql.join separator must be a string");
            }
            const segments = [];
            const params = [];
            const previewParts = [];
            for (let i = 0; i < parts.length; i++) {
                const desc = dbGetOwnPropDesc(parts, i);
                if (!desc || !dbHasOwn(desc, "value") || dbHasOwn(desc, "get")) {
                    throw new DbError("INVALID_PARAM", "sql.join parts must be a dense data array");
                }
                if (i > 0 && separator.length > 0) {
                    segments.push(dbFreeze({ __proto__: null, kind: "text", text: separator }));
                    previewParts.push(separator);
                }
                appendFragmentValue(segments, params, previewParts, desc.value);
            }
            return makeSqlFragment(segments, params, previewParts.join(""));
        },
        enumerable: true,
        writable: false,
        configurable: false,
    });
    dbDefineProperty(sql, "uuid", {
        __proto__: null,
        value: (v) => makeTypedParam("uuid", v),
        enumerable: true,
        writable: false,
        configurable: false,
    });
    dbDefineProperty(sql, "date", {
        __proto__: null,
        value: (v) => makeTypedParam("date", v),
        enumerable: true,
        writable: false,
        configurable: false,
    });
    dbDefineProperty(sql, "timestamp", {
        __proto__: null,
        value: (v) => makeTypedParam("timestamp", v),
        enumerable: true,
        writable: false,
        configurable: false,
    });
    dbDefineProperty(sql, "timestampTz", {
        __proto__: null,
        value: (v) => makeTypedParam("timestampTz", v),
        enumerable: true,
        writable: false,
        configurable: false,
    });
    dbDefineProperty(sql, "decimal", {
        __proto__: null,
        value: (v) => makeTypedParam("decimal", v),
        enumerable: true,
        writable: false,
        configurable: false,
    });
    dbDefineProperty(sql, "json", {
        __proto__: null,
        value: (v) => {
            if (v === undefined) {
                throw new DbError("INVALID_PARAM", "sql.json value cannot be undefined");
            }
            let encoded;
            try {
                encoded = dbJsonStringify(v);
            } catch {
                throw new DbError("INVALID_PARAM", "sql.json value could not be serialized");
            }
            if (typeof encoded !== "string") {
                throw new DbError("INVALID_PARAM", "sql.json value could not be serialized");
            }
            return makeTypedParam("json", encoded);
        },
        enumerable: true,
        writable: false,
        configurable: false,
    });

    function mapCompareOp(op) {
        switch (op) {
            case "=":
            case "==":
            case "eq":
                return "eq";
            case "!=":
            case "<>":
            case "ne":
                return "ne";
            case "<":
            case "lt":
                return "lt";
            case "<=":
            case "le":
            case "lte":
                return "lte";
            case ">":
            case "gt":
                return "gt";
            case ">=":
            case "ge":
            case "gte":
                return "gte";
            case "like":
                return "like";
            case "notLike":
                return "notLike";
            case "ilike":
            case "iLike":
                return "ilike";
            case "notIlike":
            case "notILike":
                return "notIlike";
            default:
                throw new DbError("INVALID_PARAM", "unsupported comparison operator");
        }
    }

    function makeBinaryExpr(op, lhs, rhs, lhsIsColumn = true) {
        const params = [];
        const left = lhsIsColumn ? toColumnExprAst(lhs, params) : toValueExprAst(lhs, params);
        const right = toValueExprAst(rhs, params);
        return makeExpr({ __proto__: null, kind: "binary", op, left, right }, params);
    }

    function makeNaryExpr(kind, predicates) {
        const params = [];
        const items = [];
        for (let i = 0; i < predicates.length; i++) {
            items.push(toColumnExprAst(predicates[i], params));
        }
        return makeExpr({ __proto__: null, kind, items: dbFreeze(items) }, params);
    }

    function makeInExpr(lhs, valuesOrSubquery, negated) {
        const params = [];
        const expr = toColumnExprAst(lhs, params);
        if (getKind(valuesOrSubquery) === "select_builder") {
            const sub = valuesOrSubquery.__toSubquery();
            const subAst = appendSubParams(params, sub.params, sub.ast);
            return makeExpr(
                {
                    __proto__: null,
                    kind: negated ? "notInSubquery" : "inSubquery",
                    expr,
                    query: subAst,
                },
                params,
            );
        }
        if (!isPlainArray(valuesOrSubquery)) {
            throw new DbError("INVALID_PARAM", "inList values must be an array or SelectBuilder");
        }
        const list = [];
        for (let i = 0; i < valuesOrSubquery.length; i++) {
            const desc = dbGetOwnPropDesc(valuesOrSubquery, i);
            if (!desc || !dbHasOwn(desc, "value") || dbHasOwn(desc, "get")) {
                throw new DbError("INVALID_PARAM", "inList values must be a dense data array");
            }
            list.push(toValueExprAst(desc.value, params));
        }
        return makeExpr(
            {
                __proto__: null,
                kind: negated ? "notIn" : "in",
                expr,
                list: dbFreeze(list),
            },
            params,
        );
    }

    const exprBuilder = dbFreeze({
        __proto__: null,
        col: (a, b) => {
            const c = col(a, b);
            const ast = { __proto__: null, kind: "col", column: c.column };
            if (c.table !== undefined) ast.table = c.table;
            return makeExpr(ast, []);
        },
        lit: (v) => {
            const params = [v];
            return makeExpr({ __proto__: null, kind: "param", index: 0 }, params);
        },
        val: (v) => {
            const params = [v];
            return makeExpr({ __proto__: null, kind: "param", index: 0 }, params);
        },
        null: () => makeExpr({ __proto__: null, kind: "null" }, []),
        excluded: (column) => {
            if (typeof column !== "string") {
                throw new DbError("INVALID_PARAM", "excluded column must be a string");
            }
            return makeExpr({ __proto__: null, kind: "excluded", column }, []);
        },
        eq: (lhs, rhs) => makeBinaryExpr("eq", lhs, rhs),
        ne: (lhs, rhs) => makeBinaryExpr("ne", lhs, rhs),
        lt: (lhs, rhs) => makeBinaryExpr("lt", lhs, rhs),
        lte: (lhs, rhs) => makeBinaryExpr("lte", lhs, rhs),
        le: (lhs, rhs) => makeBinaryExpr("lte", lhs, rhs),
        gt: (lhs, rhs) => makeBinaryExpr("gt", lhs, rhs),
        gte: (lhs, rhs) => makeBinaryExpr("gte", lhs, rhs),
        ge: (lhs, rhs) => makeBinaryExpr("gte", lhs, rhs),
        like: (lhs, pattern) => makeBinaryExpr("like", lhs, pattern),
        notLike: (lhs, pattern) => makeBinaryExpr("notLike", lhs, pattern),
        iLike: (lhs, pattern) => makeBinaryExpr("ilike", lhs, pattern),
        ilike: (lhs, pattern) => makeBinaryExpr("ilike", lhs, pattern),
        notILike: (lhs, pattern) => makeBinaryExpr("notIlike", lhs, pattern),
        notIlike: (lhs, pattern) => makeBinaryExpr("notIlike", lhs, pattern),
        inList: (lhs, values) => makeInExpr(lhs, values, false),
        in: (lhs, values) => makeInExpr(lhs, values, false),
        notInList: (lhs, values) => makeInExpr(lhs, values, true),
        notIn: (lhs, values) => makeInExpr(lhs, values, true),
        isNull: (lhs) => {
            const params = [];
            const expr = toColumnExprAst(lhs, params);
            return makeExpr({ __proto__: null, kind: "isNull", expr }, params);
        },
        isNotNull: (lhs) => {
            const params = [];
            const expr = toColumnExprAst(lhs, params);
            return makeExpr({ __proto__: null, kind: "isNotNull", expr }, params);
        },
        between: (lhs, low, high) => {
            const params = [];
            return makeExpr(
                {
                    __proto__: null,
                    kind: "between",
                    expr: toColumnExprAst(lhs, params),
                    low: toValueExprAst(low, params),
                    high: toValueExprAst(high, params),
                    negated: false,
                },
                params,
            );
        },
        notBetween: (lhs, low, high) => {
            const params = [];
            return makeExpr(
                {
                    __proto__: null,
                    kind: "between",
                    expr: toColumnExprAst(lhs, params),
                    low: toValueExprAst(low, params),
                    high: toValueExprAst(high, params),
                    negated: true,
                },
                params,
            );
        },
        and: (...predicates) => makeNaryExpr("and", predicates),
        or: (...predicates) => makeNaryExpr("or", predicates),
        not: (predicate) => {
            const params = [];
            const expr = toColumnExprAst(predicate, params);
            return makeExpr({ __proto__: null, kind: "not", expr }, params);
        },
        add: (lhs, rhs) => makeBinaryExpr("add", lhs, rhs, false),
        sub: (lhs, rhs) => makeBinaryExpr("sub", lhs, rhs, false),
        mul: (lhs, rhs) => makeBinaryExpr("mul", lhs, rhs, false),
        div: (lhs, rhs) => makeBinaryExpr("div", lhs, rhs, false),
        neg: (exprVal) => {
            const params = [];
            return makeExpr(
                { __proto__: null, kind: "neg", expr: toValueExprAst(exprVal, params) },
                params,
            );
        },
        func: (name, ...args) => func(name, ...args),
        countAll: () => func("COUNT", "*"),
        count: (exprVal) => (exprVal === undefined ? func("COUNT", "*") : func("COUNT", exprVal)),
        sum: (exprVal) => func("SUM", exprVal),
        avg: (exprVal) => func("AVG", exprVal),
        min: (exprVal) => func("MIN", exprVal),
        max: (exprVal) => func("MAX", exprVal),
        coalesce: (...args) => func("COALESCE", ...args),
        caseWhen: (arms, elseVal) => {
            if (!isPlainArray(arms)) {
                throw new DbError("INVALID_PARAM", "caseWhen arms must be an array");
            }
            const params = [];
            const whenThen = [];
            for (let i = 0; i < arms.length; i++) {
                const arm = arms[i];
                let w;
                let t;
                if (isPlainArray(arm) && arm.length === 2) {
                    w = arm[0];
                    t = arm[1];
                } else if (isPlainObject(arm)) {
                    w = readOwnProp(arm, "when", "caseWhen arm requires when");
                    t = readOwnProp(arm, "then", "caseWhen arm requires then");
                } else {
                    throw new DbError("INVALID_PARAM", "caseWhen arm must be [when, then] or { when, then }");
                }
                whenThen.push(
                    dbFreeze({
                        __proto__: null,
                        when: toColumnExprAst(w, params),
                        then: toValueExprAst(t, params),
                    }),
                );
            }
            const ast = { __proto__: null, kind: "case", whenThen: dbFreeze(whenThen) };
            if (elseVal !== undefined) {
                ast.elseExpr = toValueExprAst(elseVal, params);
            }
            return makeExpr(ast, params);
        },
        exists: (subqueryBuilder) => {
            if (getKind(subqueryBuilder) !== "select_builder") {
                throw new DbError("INVALID_PARAM", "exists() requires a SelectBuilder");
            }
            const sub = subqueryBuilder.__toSubquery();
            return makeExpr({ __proto__: null, kind: "exists", query: sub.ast }, sub.params);
        },
        subquery: (subqueryBuilder) => {
            if (getKind(subqueryBuilder) !== "select_builder") {
                throw new DbError("INVALID_PARAM", "subquery() requires a SelectBuilder");
            }
            const sub = subqueryBuilder.__toSubquery();
            return makeExpr({ __proto__: null, kind: "subquery", query: sub.ast }, sub.params);
        },
        raw: (fragmentOrSql, rawParams) => {
            const frag =
                getKind(fragmentOrSql) === "sql_fragment"
                    ? fragmentOrSql
                    : sql.raw(fragmentOrSql, rawParams);
            return makeExpr(
                { __proto__: null, kind: "sql_fragment", segments: frag.segments },
                cloneArray(frag.params),
            );
        },
        byDialect: (defaultExpr, overridesObj) => {
            const params = [];
            const ast = { __proto__: null, kind: "byDialect", overrides: [] };
            if (defaultExpr !== undefined && defaultExpr !== null) {
                ast.default = toValueExprAst(defaultExpr, params);
            }
            const overrides = [];
            if (overridesObj !== undefined) {
                const entries = readOwnDataEntries(
                    overridesObj,
                    "byDialect overrides must be a plain object",
                );
                for (let i = 0; i < entries.length; i++) {
                    const [dialectName, exprVal] = entries[i];
                    overrides.push(
                        dbFreeze({
                            __proto__: null,
                            dialect: dialectName,
                            expr: toValueExprAst(exprVal, params),
                        }),
                    );
                }
            }
            ast.overrides = dbFreeze(overrides);
            return makeExpr(ast, params);
        },
    });

    function resolvePredicateExpr(args, targetParams) {
        if (args.length === 1) {
            const arg = args[0];
            if (typeof arg === "function") {
                const res = arg(exprBuilder);
                return toColumnExprAst(res, targetParams);
            }
            const k = getKind(arg);
            if (k === "expr" || k === "sql_fragment" || k === "column") {
                return toColumnExprAst(arg, targetParams);
            }
            if (isPlainObject(arg)) {
                const entries = readOwnDataEntries(arg, "where criteria must be a plain object");
                const items = [];
                for (let i = 0; i < entries.length; i++) {
                    const [colName, val] = entries[i];
                    if (val === undefined) continue;
                    const e = exprBuilder.eq(colName, val);
                    items.push(appendSubParams(targetParams, e.params, e.ast));
                }
                if (items.length === 0) return null;
                if (items.length === 1) return items[0];
                return dbFreeze({ __proto__: null, kind: "and", items: dbFreeze(items) });
            }
            throw new DbError("INVALID_PARAM", "invalid where predicate");
        }
        if (args.length === 2) {
            const e = exprBuilder.eq(args[0], args[1]);
            return appendSubParams(targetParams, e.params, e.ast);
        }
        if (args.length === 3) {
            const op = mapCompareOp(args[1]);
            const e = makeBinaryExpr(op, args[0], args[2]);
            return appendSubParams(targetParams, e.params, e.ast);
        }
        throw new DbError("INVALID_PARAM", "invalid where() arguments");
    }

    function combineWhere(existing, next, mode, targetParams) {
        if (next === null) return existing;
        if (!existing) return next;
        if (mode === "and") {
            if (existing.kind === "and") {
                return dbFreeze({
                    __proto__: null,
                    kind: "and",
                    items: dbFreeze([...existing.items, next]),
                });
            }
            return dbFreeze({
                __proto__: null,
                kind: "and",
                items: dbFreeze([existing, next]),
            });
        }
        if (existing.kind === "or") {
            return dbFreeze({
                __proto__: null,
                kind: "or",
                items: dbFreeze([...existing.items, next]),
            });
        }
        return dbFreeze({
            __proto__: null,
            kind: "or",
            items: dbFreeze([existing, next]),
        });
    }

    function normalizeOptions(opts) {
        if (opts === undefined || opts === null) return undefined;
        const entries = readOwnDataEntries(opts, "query options must be a plain object");
        const out = { __proto__: null };
        for (let i = 0; i < entries.length; i++) {
            const [k, v] = entries[i];
            if (v === undefined) continue;
            if (k !== "maxRows" && k !== "maxBytes" && k !== "timeoutMs") {
                throw new DbError("INVALID_PARAM", "query options contain an unknown field");
            }
            out[k] = v;
        }
        return dbFreeze(out);
    }

    function parseReturningItems(args, params) {
        if (args.length === 1 && opIsProxy(args[0])) {
            throw new DbError("INVALID_PARAM", "returning list must not be a Proxy");
        }
        const list = args.length === 1 && dbIsArray(args[0]) ? args[0] : args;
        const items = [];
        for (let i = 0; i < list.length; i++) {
            const item = list[i];
            if (typeof item === "string") {
                items.push(
                    dbFreeze({
                        __proto__: null,
                        kind: "expr",
                        expr: dbFreeze({ __proto__: null, kind: "col", column: item }),
                    }),
                );
            } else {
                const exprAst = toColumnExprAst(item, params);
                items.push(dbFreeze({ __proto__: null, kind: "expr", expr: exprAst }));
            }
        }
        return items;
    }

    function requireBoundTarget(target) {
        if (!target) {
            throw new DbError(
                "CLOSED",
                "query builder is not bound to an open database or transaction",
            );
        }
        target.ensureOpen();
        return target;
    }

    function resolveDialectForToSql(target, dialect) {
        if (dialect !== undefined) {
            if (typeof dialect !== "string") {
                throw new DbError("INVALID_PARAM", "dialect must be a string");
            }
            return dialect;
        }
        if (target) {
            return target.dialect;
        }
        throw new DbError(
            "INVALID_PARAM",
            "dialect is required when calling toSql() on an unbound query",
        );
    }

    function makeSelectBuilder(target, state) {
        function cloneWith(patch) {
            const nextState = {
                __proto__: null,
                ctes: state.ctes,
                distinct: state.distinct,
                hasExplicitSelect: state.hasExplicitSelect,
                items: state.items,
                from: state.from,
                joins: state.joins,
                where: state.where,
                groupBy: state.groupBy,
                having: state.having,
                orderBy: state.orderBy,
                limit: state.limit,
                offset: state.offset,
                lock: state.lock,
                setOps: state.setOps,
                params: state.params,
                options: state.options,
            };
            const keys = dbKeys(patch);
            for (let i = 0; i < keys.length; i++) {
                const k = keys[i];
                nextState[k] = patch[k];
            }
            return makeSelectBuilder(target, dbFreeze(nextState));
        }

        function buildAstAndParams(overrideItems, overrideLimit) {
            const items = overrideItems !== undefined
                ? overrideItems
                : state.hasExplicitSelect
                    ? state.items
                    : dbFreeze([dbFreeze({ __proto__: null, kind: "star" })]);
            const ast = {
                __proto__: null,
                kind: "select",
                ctes: state.ctes,
                distinct: state.distinct,
                items,
                joins: state.joins,
                groupBy: state.groupBy,
                orderBy: state.orderBy,
                setOps: state.setOps,
            };
            if (state.from !== null) ast.from = tableRefToAst(state.from);
            if (state.where !== null) ast.where = state.where;
            if (state.having !== null) ast.having = state.having;
            const limit = overrideLimit !== undefined ? overrideLimit : state.limit;
            if (limit !== undefined) ast.limit = limit;
            if (state.offset !== undefined) ast.offset = state.offset;
            if (state.lock !== undefined) ast.lock = state.lock;
            return { __proto__: null, ast: dbFreeze(ast), params: state.params };
        }

        function addJoin(joinKind, tbl, onArgs) {
            const nextParams = cloneArray(state.params);
            const tableAst = tableRefToAst(normalizeTableRef(tbl));
            let onAst;
            if (joinKind !== "cross") {
                if (onArgs.length === 1) {
                    const onArg = onArgs[0];
                    if (typeof onArg === "function") {
                        onAst = toColumnExprAst(onArg(exprBuilder), nextParams);
                    } else {
                        onAst = toColumnExprAst(onArg, nextParams);
                    }
                } else if (onArgs.length === 2) {
                    const eqExpr = exprBuilder.eq(onArgs[0], onArgs[1]);
                    onAst = appendSubParams(nextParams, eqExpr.params, eqExpr.ast);
                } else {
                    throw new DbError("INVALID_PARAM", "join requires an ON predicate");
                }
            } else if (onArgs.length > 0) {
                throw new DbError("INVALID_PARAM", "crossJoin does not accept an ON predicate");
            }
            const joinNode = { __proto__: null, kind: joinKind, table: tableAst };
            if (onAst !== undefined) joinNode.on = onAst;
            return cloneWith({
                joins: dbFreeze([...state.joins, dbFreeze(joinNode)]),
                params: dbFreeze(nextParams),
            });
        }

        function addWhere(mode, args) {
            const nextParams = cloneArray(state.params);
            const pred = resolvePredicateExpr(args, nextParams);
            return cloneWith({
                where: combineWhere(state.where, pred, mode, nextParams),
                params: dbFreeze(nextParams),
            });
        }

        function addSimpleWhere(expr) {
            const nextParams = cloneArray(state.params);
            const pred = appendSubParams(nextParams, expr.params, expr.ast);
            return cloneWith({
                where: combineWhere(state.where, pred, "and", nextParams),
                params: dbFreeze(nextParams),
            });
        }

        function extractSingleColName(colArg) {
            if (typeof colArg === "string") return colArg;
            if (getKind(colArg) === "column") return colArg.column;
            throw new DbError("INVALID_PARAM", "column argument must be a column name or col()");
        }

        const builder = {
            __proto__: null,
            __vaelDbKind: "select_builder",
            __toSubquery: () => buildAstAndParams(),
            __bind: (nextTarget) => makeSelectBuilder(nextTarget, state),
            from(tbl) {
                return cloneWith({ from: normalizeTableRef(tbl) });
            },
            with(name, cteQuery) {
                if (typeof name !== "string") {
                    throw new DbError("INVALID_PARAM", "CTE name must be a string");
                }
                if (getKind(cteQuery) !== "select_builder") {
                    throw new DbError("INVALID_PARAM", "CTE query must be a SelectBuilder");
                }
                const nextParams = cloneArray(state.params);
                const sub = cteQuery.__toSubquery();
                const subAst = appendSubParams(nextParams, sub.params, sub.ast);
                const cteNode = dbFreeze({
                    __proto__: null,
                    name,
                    recursive: false,
                    query: subAst,
                });
                return cloneWith({
                    ctes: dbFreeze([...state.ctes, cteNode]),
                    params: dbFreeze(nextParams),
                });
            },
            withRecursive(name, cteQuery) {
                if (typeof name !== "string") {
                    throw new DbError("INVALID_PARAM", "CTE name must be a string");
                }
                if (getKind(cteQuery) !== "select_builder") {
                    throw new DbError("INVALID_PARAM", "CTE query must be a SelectBuilder");
                }
                const nextParams = cloneArray(state.params);
                const sub = cteQuery.__toSubquery();
                const subAst = appendSubParams(nextParams, sub.params, sub.ast);
                const cteNode = dbFreeze({
                    __proto__: null,
                    name,
                    recursive: true,
                    query: subAst,
                });
                return cloneWith({
                    ctes: dbFreeze([...state.ctes, cteNode]),
                    params: dbFreeze(nextParams),
                });
            },
            distinct() {
                return cloneWith({ distinct: true });
            },
            select(...args) {
                const nextParams = cloneArray(state.params);
                const added = [];
                if (args.length === 1 && opIsProxy(args[0])) {
                    throw new DbError("INVALID_PARAM", "select columns must not be a Proxy");
                }
                if (args.length === 1 && dbIsArray(args[0])) {
                    const arr = args[0];
                    for (let i = 0; i < arr.length; i++) {
                        const colItem = arr[i];
                        added.push(
                            dbFreeze({
                                __proto__: null,
                                kind: "expr",
                                expr: toColumnExprAst(colItem, nextParams),
                            }),
                        );
                    }
                } else if (
                    args.length === 1 &&
                    isPlainObject(args[0]) &&
                    getKind(args[0]) === null
                ) {
                    const entries = readOwnDataEntries(
                        args[0],
                        "select projection map must be a plain object",
                    );
                    for (let i = 0; i < entries.length; i++) {
                        const [alias, exprVal] = entries[i];
                        added.push(
                            dbFreeze({
                                __proto__: null,
                                kind: "expr",
                                expr: toColumnExprAst(exprVal, nextParams),
                                alias,
                            }),
                        );
                    }
                } else {
                    for (let i = 0; i < args.length; i++) {
                        added.push(
                            dbFreeze({
                                __proto__: null,
                                kind: "expr",
                                expr: toColumnExprAst(args[i], nextParams),
                            }),
                        );
                    }
                }
                const nextItems = state.hasExplicitSelect
                    ? [...state.items, ...added]
                    : added;
                return cloneWith({
                    hasExplicitSelect: true,
                    items: dbFreeze(nextItems),
                    params: dbFreeze(nextParams),
                });
            },
            selectAll() {
                const nextItems = state.hasExplicitSelect
                    ? [...state.items, dbFreeze({ __proto__: null, kind: "star" })]
                    : [dbFreeze({ __proto__: null, kind: "star" })];
                return cloneWith({
                    hasExplicitSelect: true,
                    items: dbFreeze(nextItems),
                });
            },
            selectTableAll(tbl) {
                if (typeof tbl !== "string") {
                    throw new DbError("INVALID_PARAM", "selectTableAll requires a table name string");
                }
                const item = dbFreeze({ __proto__: null, kind: "tableStar", table: tbl });
                const nextItems = state.hasExplicitSelect ? [...state.items, item] : [item];
                return cloneWith({
                    hasExplicitSelect: true,
                    items: dbFreeze(nextItems),
                });
            },
            where(...args) {
                return addWhere("and", args);
            },
            orWhere(...args) {
                return addWhere("or", args);
            },
            whereIn(column, values) {
                return addSimpleWhere(exprBuilder.inList(column, values));
            },
            whereNotIn(column, values) {
                return addSimpleWhere(exprBuilder.notInList(column, values));
            },
            whereNull(column) {
                return addSimpleWhere(exprBuilder.isNull(column));
            },
            whereNotNull(column) {
                return addSimpleWhere(exprBuilder.isNotNull(column));
            },
            whereBetween(column, low, high) {
                return addSimpleWhere(exprBuilder.between(column, low, high));
            },
            whereNotBetween(column, low, high) {
                return addSimpleWhere(exprBuilder.notBetween(column, low, high));
            },
            whereLike(column, pattern) {
                return addSimpleWhere(exprBuilder.like(column, pattern));
            },
            whereILike(column, pattern) {
                return addSimpleWhere(exprBuilder.iLike(column, pattern));
            },
            whereExists(subquery) {
                return addSimpleWhere(exprBuilder.exists(subquery));
            },
            when(condition, fn) {
                if (typeof fn !== "function") {
                    throw new dbTypeError("when() callback must be a function");
                }
                return condition ? fn(builder) : builder;
            },
            join(tbl, ...onArgs) {
                return addJoin("inner", tbl, onArgs);
            },
            innerJoin(tbl, ...onArgs) {
                return addJoin("inner", tbl, onArgs);
            },
            leftJoin(tbl, ...onArgs) {
                return addJoin("left", tbl, onArgs);
            },
            rightJoin(tbl, ...onArgs) {
                return addJoin("right", tbl, onArgs);
            },
            fullJoin(tbl, ...onArgs) {
                return addJoin("full", tbl, onArgs);
            },
            crossJoin(tbl, ...onArgs) {
                return addJoin("cross", tbl, onArgs);
            },
            groupBy(...args) {
                if (args.length === 1 && opIsProxy(args[0])) {
                    throw new DbError("INVALID_PARAM", "groupBy list must not be a Proxy");
                }
                const list = args.length === 1 && dbIsArray(args[0]) ? args[0] : args;
                const nextParams = cloneArray(state.params);
                const added = [];
                for (let i = 0; i < list.length; i++) {
                    added.push(toColumnExprAst(list[i], nextParams));
                }
                return cloneWith({
                    groupBy: dbFreeze([...state.groupBy, ...added]),
                    params: dbFreeze(nextParams),
                });
            },
            having(...args) {
                const nextParams = cloneArray(state.params);
                const pred = resolvePredicateExpr(args, nextParams);
                return cloneWith({
                    having: combineWhere(state.having, pred, "and", nextParams),
                    params: dbFreeze(nextParams),
                });
            },
            orderBy(column, dirOrOpts, maybeOpts) {
                const nextParams = cloneArray(state.params);
                const exprAst = toColumnExprAst(column, nextParams);
                let dir = "asc";
                let nulls;
                if (typeof dirOrOpts === "string") {
                    dir = dirOrOpts;
                    if (maybeOpts !== undefined) {
                        const n = readOwnProp(maybeOpts, "nulls", "orderBy options must be plain object");
                        if (n !== undefined) nulls = n;
                    }
                } else if (dirOrOpts !== undefined) {
                    const entries = readOwnDataEntries(dirOrOpts, "orderBy options must be plain object");
                    for (let i = 0; i < entries.length; i++) {
                        const [k, v] = entries[i];
                        if (k === "dir" && v !== undefined) dir = v;
                        else if (k === "nulls" && v !== undefined) nulls = v;
                        else if (v !== undefined) {
                            throw new DbError("INVALID_PARAM", "unknown orderBy option");
                        }
                    }
                }
                const node = { __proto__: null, expr: exprAst, dir };
                if (nulls !== undefined) node.nulls = nulls;
                return cloneWith({
                    orderBy: dbFreeze([...state.orderBy, dbFreeze(node)]),
                    params: dbFreeze(nextParams),
                });
            },
            orderAsc(column) {
                return builder.orderBy(column, "asc");
            },
            orderDesc(column) {
                return builder.orderBy(column, "desc");
            },
            limit(count) {
                return cloneWith({ limit: count });
            },
            offset(count) {
                return cloneWith({ offset: count });
            },
            page(limitCount, offsetCount) {
                return cloneWith({ limit: limitCount, offset: offsetCount });
            },
            forUpdate(mode) {
                let lock = "forUpdate";
                if (mode === "skipLocked") lock = "skipLocked";
                else if (mode === "nowait") lock = "nowait";
                else if (mode !== undefined && mode !== "update") {
                    throw new DbError("INVALID_PARAM", "forUpdate mode must be update, skipLocked, or nowait");
                }
                return cloneWith({ lock });
            },
            forShare() {
                return cloneWith({ lock: "forShare" });
            },
            union(other) {
                if (getKind(other) !== "select_builder") {
                    throw new DbError("INVALID_PARAM", "union() requires a SelectBuilder");
                }
                const nextParams = cloneArray(state.params);
                const sub = other.__toSubquery();
                const subAst = appendSubParams(nextParams, sub.params, sub.ast);
                return cloneWith({
                    setOps: dbFreeze([
                        ...state.setOps,
                        dbFreeze({ __proto__: null, op: "union", query: subAst }),
                    ]),
                    params: dbFreeze(nextParams),
                });
            },
            unionAll(other) {
                if (getKind(other) !== "select_builder") {
                    throw new DbError("INVALID_PARAM", "unionAll() requires a SelectBuilder");
                }
                const nextParams = cloneArray(state.params);
                const sub = other.__toSubquery();
                const subAst = appendSubParams(nextParams, sub.params, sub.ast);
                return cloneWith({
                    setOps: dbFreeze([
                        ...state.setOps,
                        dbFreeze({ __proto__: null, op: "unionAll", query: subAst }),
                    ]),
                    params: dbFreeze(nextParams),
                });
            },
            intersect(other) {
                if (getKind(other) !== "select_builder") {
                    throw new DbError("INVALID_PARAM", "intersect() requires a SelectBuilder");
                }
                const nextParams = cloneArray(state.params);
                const sub = other.__toSubquery();
                const subAst = appendSubParams(nextParams, sub.params, sub.ast);
                return cloneWith({
                    setOps: dbFreeze([
                        ...state.setOps,
                        dbFreeze({ __proto__: null, op: "intersect", query: subAst }),
                    ]),
                    params: dbFreeze(nextParams),
                });
            },
            except(other) {
                if (getKind(other) !== "select_builder") {
                    throw new DbError("INVALID_PARAM", "except() requires a SelectBuilder");
                }
                const nextParams = cloneArray(state.params);
                const sub = other.__toSubquery();
                const subAst = appendSubParams(nextParams, sub.params, sub.ast);
                return cloneWith({
                    setOps: dbFreeze([
                        ...state.setOps,
                        dbFreeze({ __proto__: null, op: "except", query: subAst }),
                    ]),
                    params: dbFreeze(nextParams),
                });
            },
            options(opts) {
                return cloneWith({ options: normalizeOptions(opts) });
            },
            toSql(dialect) {
                const d = resolveDialectForToSql(target, dialect);
                const { ast, params } = buildAstAndParams();
                return unwrap(opQueryToSql(d, ast, params)).value;
            },
            async all() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await opQueryAll(t.id, t.isTx, ast, params, state.options)).value;
            },
            async first() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await opQueryFirst(t.id, t.isTx, ast, params, state.options)).value;
            },
            async one() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await opQueryStrictOne(t.id, t.isTx, ast, params, state.options)).value;
            },
            async value(column) {
                const t = requireBoundTarget(target);
                const colName = extractSingleColName(column);
                const item = dbFreeze({
                    __proto__: null,
                    kind: "expr",
                    expr: dbFreeze({
                        __proto__: null,
                        kind: "col",
                        column: colName,
                        ...(getKind(column) === "column" && column.table !== undefined
                            ? { table: column.table }
                            : {}),
                    }),
                });
                const effLimit = state.limit === 0 ? 0 : 1;
                const { ast, params } = buildAstAndParams(dbFreeze([item]), effLimit);
                const row = unwrap(await opQueryFirst(t.id, t.isTx, ast, params, state.options)).value;
                return row === null ? null : row[colName];
            },
            async pluck(column) {
                const t = requireBoundTarget(target);
                const colName = extractSingleColName(column);
                const item = dbFreeze({
                    __proto__: null,
                    kind: "expr",
                    expr: dbFreeze({
                        __proto__: null,
                        kind: "col",
                        column: colName,
                        ...(getKind(column) === "column" && column.table !== undefined
                            ? { table: column.table }
                            : {}),
                    }),
                });
                const { ast, params } = buildAstAndParams(dbFreeze([item]), undefined);
                const rows = unwrap(await opQueryAll(t.id, t.isTx, ast, params, state.options)).value;
                const out = new Array(rows.length);
                for (let i = 0; i < rows.length; i++) {
                    out[i] = rows[i][colName];
                }
                return out;
            },
            async exists() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await opQueryExists(t.id, t.isTx, ast, params, state.options)).value;
            },
            async count() {
                const t = requireBoundTarget(target);
                if (
                    state.hasExplicitSelect ||
                    state.distinct ||
                    state.ctes.length > 0 ||
                    state.groupBy.length > 0 ||
                    state.having !== null ||
                    state.orderBy.length > 0 ||
                    state.setOps.length > 0 ||
                    state.limit !== undefined ||
                    state.offset !== undefined ||
                    state.lock !== undefined
                ) {
                    throw new DbError(
                        "DATABASE",
                        "count() cannot be combined with explicit projection, distinct, CTEs, groupBy, having, orderBy, setOps, limit, offset, or lock",
                        "InvalidArgument",
                    );
                }
                const countItem = dbFreeze({
                    __proto__: null,
                    kind: "expr",
                    expr: dbFreeze({
                        __proto__: null,
                        kind: "func",
                        name: "COUNT",
                        args: dbFreeze([dbFreeze({ __proto__: null, kind: "wildcard" })]),
                        distinct: false,
                    }),
                    alias: "count",
                });
                const { ast, params } = buildAstAndParams(dbFreeze([countItem]), undefined);
                const row = unwrap(
                    await opQueryStrictOne(t.id, t.isTx, ast, params, state.options),
                ).value;
                return row.count;
            },
        };
        return dbFreeze(builder);
    }

    function initialSelectState(tbl) {
        return dbFreeze({
            __proto__: null,
            ctes: dbFreeze([]),
            distinct: false,
            hasExplicitSelect: false,
            items: dbFreeze([]),
            from: tbl === undefined ? null : normalizeTableRef(tbl),
            joins: dbFreeze([]),
            where: null,
            groupBy: dbFreeze([]),
            having: null,
            orderBy: dbFreeze([]),
            limit: undefined,
            offset: undefined,
            lock: undefined,
            setOps: dbFreeze([]),
            params: dbFreeze([]),
            options: undefined,
        });
    }

    function makeInsertBuilder(target, state) {
        function cloneWith(patch) {
            const nextState = {
                __proto__: null,
                table: state.table,
                columns: state.columns,
                rows: state.rows,
                onConflict: state.onConflict,
                returning: state.returning,
                params: state.params,
                options: state.options,
            };
            const keys = dbKeys(patch);
            for (let i = 0; i < keys.length; i++) {
                const k = keys[i];
                nextState[k] = patch[k];
            }
            return makeInsertBuilder(target, dbFreeze(nextState));
        }

        function buildAstAndParams() {
            const ast = {
                __proto__: null,
                kind: "insert",
                table: tableRefToAst(state.table),
                columns: state.columns,
                rows: state.rows,
                returning: state.returning,
            };
            if (state.onConflict !== null) ast.onConflict = state.onConflict;
            return { __proto__: null, ast: dbFreeze(ast), params: state.params };
        }

        function insertCellExpr(val, nextParams) {
            if (val === null) {
                return dbFreeze({ __proto__: null, kind: "null" });
            }
            return toValueExprAst(val, nextParams);
        }

        const builder = {
            __proto__: null,
            __vaelDbKind: "insert_builder",
            __hasReturning: () => state.returning.length > 0,
            __toAstParams: buildAstAndParams,
            __bind: (nextTarget) => makeInsertBuilder(nextTarget, state),
            values(rowOrRows) {
                if (opIsProxy(rowOrRows)) {
                    throw new DbError("INVALID_PARAM", "insert row must be a plain object or array");
                }
                const inputRows = dbIsArray(rowOrRows) ? rowOrRows : [rowOrRows];
                if (inputRows.length === 0) {
                    throw new DbError(
                        "DATABASE",
                        "insert values() requires at least one row",
                        "InvalidArgument",
                        "InsertArityMismatch",
                    );
                }
                const nextParams = cloneArray(state.params);
                let columns = state.columns.length > 0 ? cloneArray(state.columns) : null;
                let colSet = columns ? new dbSet(columns) : null;
                const nextRows = cloneArray(state.rows);

                for (let r = 0; r < inputRows.length; r++) {
                    const rowObj = inputRows[r];
                    const entries = readOwnDataEntries(
                        rowObj,
                        "insert row must be a plain object",
                    );
                    const rowMap = new dbMap();
                    const rowCols = [];
                    for (let e = 0; e < entries.length; e++) {
                        const [k, v] = entries[e];
                        if (v === undefined) continue;
                        rowMap.set(k, v);
                        rowCols.push(k);
                    }
                    if (rowCols.length === 0) {
                        throw new DbError(
                            "DATABASE",
                            "insert row must define at least one non-undefined column",
                            "InvalidArgument",
                            "InsertArityMismatch",
                        );
                    }
                    if (columns === null) {
                        columns = rowCols;
                        colSet = new dbSet(columns);
                    } else {
                        if (rowCols.length !== columns.length) {
                            throw new DbError(
                                "DATABASE",
                                "multi-row insert columns do not match",
                                "InvalidArgument",
                                "InsertArityMismatch",
                            );
                        }
                        for (let c = 0; c < rowCols.length; c++) {
                            if (!colSet.has(rowCols[c])) {
                                throw new DbError(
                                    "DATABASE",
                                    "multi-row insert columns do not match",
                                    "InvalidArgument",
                                    "InsertArityMismatch",
                                );
                            }
                        }
                    }
                    const compiledRow = new Array(columns.length);
                    for (let c = 0; c < columns.length; c++) {
                        compiledRow[c] = insertCellExpr(rowMap.get(columns[c]), nextParams);
                    }
                    nextRows.push(dbFreeze(compiledRow));
                }

                return cloneWith({
                    columns: dbFreeze(columns),
                    rows: dbFreeze(nextRows),
                    params: dbFreeze(nextParams),
                });
            },
            upsert(conflictTarget, updateColumns) {
                return builder.onConflict(conflictTarget, {
                    action: "update",
                    columns: updateColumns,
                });
            },
            onConflict(conflictTarget, config) {
                if (!isPlainArray(conflictTarget)) {
                    throw new DbError("INVALID_PARAM", "conflictTarget must be an array of column names");
                }
                const targetCols = [];
                for (let i = 0; i < conflictTarget.length; i++) {
                    if (typeof conflictTarget[i] !== "string") {
                        throw new DbError("INVALID_PARAM", "conflictTarget column must be a string");
                    }
                    targetCols.push(conflictTarget[i]);
                }
                const cfgEntries = readOwnDataEntries(
                    config,
                    "onConflict config must be a plain object",
                );
                let action;
                let updateCols;
                let setObj;
                for (let i = 0; i < cfgEntries.length; i++) {
                    const [k, v] = cfgEntries[i];
                    if (k === "action") action = v;
                    else if (k === "columns") updateCols = v;
                    else if (k === "set") setObj = v;
                    else throw new DbError("INVALID_PARAM", "unknown onConflict config property");
                }
                if (action === "ignore") {
                    return cloneWith({
                        onConflict: dbFreeze({
                            __proto__: null,
                            mode: "ignore",
                            target: dbFreeze(targetCols),
                        }),
                    });
                }
                if (action === "update") {
                    const nextParams = cloneArray(state.params);
                    const colsOut = [];
                    if (updateCols !== undefined) {
                        if (!dbIsArray(updateCols)) {
                            throw new DbError("INVALID_PARAM", "onConflict columns must be an array");
                        }
                        for (let i = 0; i < updateCols.length; i++) {
                            if (typeof updateCols[i] !== "string") {
                                throw new DbError("INVALID_PARAM", "onConflict column must be a string");
                            }
                            colsOut.push(updateCols[i]);
                        }
                    }
                    const oc = {
                        __proto__: null,
                        mode: "update",
                        target: dbFreeze(targetCols),
                        columns: dbFreeze(colsOut),
                    };
                    if (setObj !== undefined) {
                        const setEntries = readOwnDataEntries(
                            setObj,
                            "onConflict.set must be a plain object",
                        );
                        const setAst = dbCreate(null);
                        for (let i = 0; i < setEntries.length; i++) {
                            const [colName, val] = setEntries[i];
                            if (val === undefined) continue;
                            setAst[colName] =
                                val === null
                                    ? dbFreeze({ __proto__: null, kind: "null" })
                                    : toValueExprAst(val, nextParams);
                        }
                        oc.set = dbFreeze(setAst);
                    }
                    return cloneWith({
                        onConflict: dbFreeze(oc),
                        params: dbFreeze(nextParams),
                    });
                }
                throw new DbError("INVALID_PARAM", "onConflict action must be ignore or update");
            },
            insertIgnore() {
                return cloneWith({
                    onConflict: dbFreeze({ __proto__: null, mode: "insertIgnore" }),
                });
            },
            onDuplicateKeyUpdate(assignments) {
                const nextParams = cloneArray(state.params);
                const oc = { __proto__: null, mode: "onDuplicateKeyUpdate" };
                if (isPlainArray(assignments)) {
                    const cols = [];
                    for (let i = 0; i < assignments.length; i++) {
                        if (typeof assignments[i] !== "string") {
                            throw new DbError("INVALID_PARAM", "onDuplicateKeyUpdate column must be a string");
                        }
                        cols.push(assignments[i]);
                    }
                    oc.columns = dbFreeze(cols);
                } else {
                    const entries = readOwnDataEntries(
                        assignments,
                        "onDuplicateKeyUpdate assignments must be a plain object or column array",
                    );
                    const setAst = dbCreate(null);
                    for (let i = 0; i < entries.length; i++) {
                        const [colName, val] = entries[i];
                        if (val === undefined) continue;
                        setAst[colName] =
                            val === null
                                ? dbFreeze({ __proto__: null, kind: "null" })
                                : toValueExprAst(val, nextParams);
                    }
                    oc.set = dbFreeze(setAst);
                }
                return cloneWith({
                    onConflict: dbFreeze(oc),
                    params: dbFreeze(nextParams),
                });
            },
            returning(...args) {
                const nextParams = cloneArray(state.params);
                const items = parseReturningItems(args, nextParams);
                return cloneWith({
                    returning: dbFreeze(items),
                    params: dbFreeze(nextParams),
                });
            },
            returningAll() {
                return cloneWith({
                    returning: dbFreeze([dbFreeze({ __proto__: null, kind: "star" })]),
                });
            },
            options(opts) {
                return cloneWith({ options: normalizeOptions(opts) });
            },
            toSql(dialect) {
                const d = resolveDialectForToSql(target, dialect);
                const { ast, params } = buildAstAndParams();
                return unwrap(opQueryToSql(d, ast, params)).value;
            },
            async execute() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await opQueryExecute(t.id, t.isTx, ast, params, state.options)).value;
            },
            async all() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await opQueryAll(t.id, t.isTx, ast, params, state.options)).value;
            },
            async first() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await opQueryFirst(t.id, t.isTx, ast, params, state.options)).value;
            },
            async one() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await opQueryStrictOne(t.id, t.isTx, ast, params, state.options)).value;
            },
        };
        return dbFreeze(builder);
    }

    function initialInsertState(tbl) {
        return dbFreeze({
            __proto__: null,
            table: normalizeTableRef(tbl),
            columns: dbFreeze([]),
            rows: dbFreeze([]),
            onConflict: null,
            returning: dbFreeze([]),
            params: dbFreeze([]),
            options: undefined,
        });
    }

    function makeUpdateBuilder(target, state) {
        function cloneWith(patch) {
            const nextState = {
                __proto__: null,
                table: state.table,
                assignments: state.assignments,
                where: state.where,
                unfiltered: state.unfiltered,
                returning: state.returning,
                params: state.params,
                options: state.options,
            };
            const keys = dbKeys(patch);
            for (let i = 0; i < keys.length; i++) {
                const k = keys[i];
                nextState[k] = patch[k];
            }
            return makeUpdateBuilder(target, dbFreeze(nextState));
        }

        function buildAstAndParams() {
            const ast = {
                __proto__: null,
                kind: "update",
                table: tableRefToAst(state.table),
                assignments: state.assignments,
                unfiltered: state.unfiltered,
                returning: state.returning,
            };
            if (state.where !== null) ast.where = state.where;
            return { __proto__: null, ast: dbFreeze(ast), params: state.params };
        }

        function addWhere(mode, args) {
            const nextParams = cloneArray(state.params);
            const pred = resolvePredicateExpr(args, nextParams);
            return cloneWith({
                where: combineWhere(state.where, pred, mode, nextParams),
                params: dbFreeze(nextParams),
            });
        }

        function addSimpleWhere(expr) {
            const nextParams = cloneArray(state.params);
            const pred = appendSubParams(nextParams, expr.params, expr.ast);
            return cloneWith({
                where: combineWhere(state.where, pred, "and", nextParams),
                params: dbFreeze(nextParams),
            });
        }

        const builder = {
            __proto__: null,
            __vaelDbKind: "update_builder",
            __hasReturning: () => state.returning.length > 0,
            __toAstParams: buildAstAndParams,
            __bind: (nextTarget) => makeUpdateBuilder(nextTarget, state),
            set(colOrObj, maybeVal) {
                const nextParams = cloneArray(state.params);
                const nextAssignments = cloneArray(state.assignments);
                if (typeof colOrObj === "string") {
                    if (maybeVal === undefined) {
                        return builder;
                    }
                    const valueAst =
                        maybeVal === null
                            ? dbFreeze({ __proto__: null, kind: "null" })
                            : toValueExprAst(maybeVal, nextParams);
                    nextAssignments.push(
                        dbFreeze({ __proto__: null, column: colOrObj, value: valueAst }),
                    );
                } else {
                    const entries = readOwnDataEntries(
                        colOrObj,
                        "update set() requires a column name or plain object",
                    );
                    for (let i = 0; i < entries.length; i++) {
                        const [colName, val] = entries[i];
                        if (val === undefined) continue;
                        const valueAst =
                            val === null
                                ? dbFreeze({ __proto__: null, kind: "null" })
                                : toValueExprAst(val, nextParams);
                        nextAssignments.push(
                            dbFreeze({ __proto__: null, column: colName, value: valueAst }),
                        );
                    }
                }
                return cloneWith({
                    assignments: dbFreeze(nextAssignments),
                    params: dbFreeze(nextParams),
                });
            },
            where(...args) {
                return addWhere("and", args);
            },
            orWhere(...args) {
                return addWhere("or", args);
            },
            whereIn(column, values) {
                return addSimpleWhere(exprBuilder.inList(column, values));
            },
            whereNotIn(column, values) {
                return addSimpleWhere(exprBuilder.notInList(column, values));
            },
            whereNull(column) {
                return addSimpleWhere(exprBuilder.isNull(column));
            },
            whereNotNull(column) {
                return addSimpleWhere(exprBuilder.isNotNull(column));
            },
            whereBetween(column, low, high) {
                return addSimpleWhere(exprBuilder.between(column, low, high));
            },
            whereLike(column, pattern) {
                return addSimpleWhere(exprBuilder.like(column, pattern));
            },
            whereILike(column, pattern) {
                return addSimpleWhere(exprBuilder.iLike(column, pattern));
            },
            when(condition, fn) {
                if (typeof fn !== "function") {
                    throw new dbTypeError("when() callback must be a function");
                }
                return condition ? fn(builder) : builder;
            },
            unfiltered() {
                return cloneWith({ unfiltered: true });
            },
            returning(...args) {
                const nextParams = cloneArray(state.params);
                const items = parseReturningItems(args, nextParams);
                return cloneWith({
                    returning: dbFreeze(items),
                    params: dbFreeze(nextParams),
                });
            },
            returningAll() {
                return cloneWith({
                    returning: dbFreeze([dbFreeze({ __proto__: null, kind: "star" })]),
                });
            },
            options(opts) {
                return cloneWith({ options: normalizeOptions(opts) });
            },
            toSql(dialect) {
                const d = resolveDialectForToSql(target, dialect);
                const { ast, params } = buildAstAndParams();
                return unwrap(opQueryToSql(d, ast, params)).value;
            },
            async execute() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await opQueryExecute(t.id, t.isTx, ast, params, state.options)).value;
            },
            async all() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await opQueryAll(t.id, t.isTx, ast, params, state.options)).value;
            },
            async first() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await opQueryFirst(t.id, t.isTx, ast, params, state.options)).value;
            },
            async one() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await opQueryStrictOne(t.id, t.isTx, ast, params, state.options)).value;
            },
        };
        return dbFreeze(builder);
    }

    function initialUpdateState(tbl) {
        return dbFreeze({
            __proto__: null,
            table: normalizeTableRef(tbl),
            assignments: dbFreeze([]),
            where: null,
            unfiltered: false,
            returning: dbFreeze([]),
            params: dbFreeze([]),
            options: undefined,
        });
    }

    function makeDeleteBuilder(target, state) {
        function cloneWith(patch) {
            const nextState = {
                __proto__: null,
                table: state.table,
                where: state.where,
                unfiltered: state.unfiltered,
                returning: state.returning,
                params: state.params,
                options: state.options,
            };
            const keys = dbKeys(patch);
            for (let i = 0; i < keys.length; i++) {
                const k = keys[i];
                nextState[k] = patch[k];
            }
            return makeDeleteBuilder(target, dbFreeze(nextState));
        }

        function buildAstAndParams() {
            const ast = {
                __proto__: null,
                kind: "delete",
                table: tableRefToAst(state.table),
                unfiltered: state.unfiltered,
                returning: state.returning,
            };
            if (state.where !== null) ast.where = state.where;
            return { __proto__: null, ast: dbFreeze(ast), params: state.params };
        }

        function addWhere(mode, args) {
            const nextParams = cloneArray(state.params);
            const pred = resolvePredicateExpr(args, nextParams);
            return cloneWith({
                where: combineWhere(state.where, pred, mode, nextParams),
                params: dbFreeze(nextParams),
            });
        }

        function addSimpleWhere(expr) {
            const nextParams = cloneArray(state.params);
            const pred = appendSubParams(nextParams, expr.params, expr.ast);
            return cloneWith({
                where: combineWhere(state.where, pred, "and", nextParams),
                params: dbFreeze(nextParams),
            });
        }

        const builder = {
            __proto__: null,
            __vaelDbKind: "delete_builder",
            __hasReturning: () => state.returning.length > 0,
            __toAstParams: buildAstAndParams,
            __bind: (nextTarget) => makeDeleteBuilder(nextTarget, state),
            where(...args) {
                return addWhere("and", args);
            },
            orWhere(...args) {
                return addWhere("or", args);
            },
            whereIn(column, values) {
                return addSimpleWhere(exprBuilder.inList(column, values));
            },
            whereNotIn(column, values) {
                return addSimpleWhere(exprBuilder.notInList(column, values));
            },
            whereNull(column) {
                return addSimpleWhere(exprBuilder.isNull(column));
            },
            whereNotNull(column) {
                return addSimpleWhere(exprBuilder.isNotNull(column));
            },
            whereBetween(column, low, high) {
                return addSimpleWhere(exprBuilder.between(column, low, high));
            },
            whereLike(column, pattern) {
                return addSimpleWhere(exprBuilder.like(column, pattern));
            },
            whereILike(column, pattern) {
                return addSimpleWhere(exprBuilder.iLike(column, pattern));
            },
            when(condition, fn) {
                if (typeof fn !== "function") {
                    throw new dbTypeError("when() callback must be a function");
                }
                return condition ? fn(builder) : builder;
            },
            unfiltered() {
                return cloneWith({ unfiltered: true });
            },
            returning(...args) {
                const nextParams = cloneArray(state.params);
                const items = parseReturningItems(args, nextParams);
                return cloneWith({
                    returning: dbFreeze(items),
                    params: dbFreeze(nextParams),
                });
            },
            returningAll() {
                return cloneWith({
                    returning: dbFreeze([dbFreeze({ __proto__: null, kind: "star" })]),
                });
            },
            options(opts) {
                return cloneWith({ options: normalizeOptions(opts) });
            },
            toSql(dialect) {
                const d = resolveDialectForToSql(target, dialect);
                const { ast, params } = buildAstAndParams();
                return unwrap(opQueryToSql(d, ast, params)).value;
            },
            async execute() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await opQueryExecute(t.id, t.isTx, ast, params, state.options)).value;
            },
            async all() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await opQueryAll(t.id, t.isTx, ast, params, state.options)).value;
            },
            async first() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await opQueryFirst(t.id, t.isTx, ast, params, state.options)).value;
            },
            async one() {
                const t = requireBoundTarget(target);
                const { ast, params } = buildAstAndParams();
                return unwrap(await opQueryStrictOne(t.id, t.isTx, ast, params, state.options)).value;
            },
        };
        return dbFreeze(builder);
    }

    function initialDeleteState(tbl) {
        return dbFreeze({
            __proto__: null,
            table: normalizeTableRef(tbl),
            where: null,
            unfiltered: false,
            returning: dbFreeze([]),
            params: dbFreeze([]),
            options: undefined,
        });
    }

    function makeBoundSqlRunner(target, frag, opts) {
        const ast = dbFreeze({ __proto__: null, kind: "sql_fragment", segments: frag.segments });
        const runner = {
            __proto__: null,
            options(nextOpts) {
                return makeBoundSqlRunner(target, frag, normalizeOptions(nextOpts));
            },
            toSql(dialect) {
                const d = resolveDialectForToSql(target, dialect);
                return unwrap(opQueryToSql(d, ast, frag.params)).value;
            },
            async execute() {
                target.ensureOpen();
                return unwrap(await opQueryExecute(target.id, target.isTx, ast, frag.params, opts)).value;
            },
            async all() {
                target.ensureOpen();
                return unwrap(await opQueryAll(target.id, target.isTx, ast, frag.params, opts)).value;
            },
            async first() {
                target.ensureOpen();
                return unwrap(await opQueryFirst(target.id, target.isTx, ast, frag.params, opts)).value;
            },
            async one() {
                target.ensureOpen();
                return unwrap(await opQueryStrictOne(target.id, target.isTx, ast, frag.params, opts)).value;
            },
        };
        return dbFreeze(runner);
    }

    function select(tbl) {
        return makeSelectBuilder(null, initialSelectState(tbl));
    }

    function insertInto(tbl) {
        return makeInsertBuilder(null, initialInsertState(tbl));
    }

    function update(tbl) {
        return makeUpdateBuilder(null, initialUpdateState(tbl));
    }

    function deleteFrom(tbl) {
        return makeDeleteBuilder(null, initialDeleteState(tbl));
    }

    function attachAsyncDispose(handle, closeFn) {
        if (dbAsyncDispose !== null) {
            dbDefineProperty(handle, dbAsyncDispose, {
                __proto__: null,
                value: closeFn,
                enumerable: false,
                writable: false,
                configurable: false,
            });
        }
        return dbFreeze(handle);
    }

    function addHandleBuilderMethods(handleObj, target, rawExecOp, rawQueryOp, rawQueryOneOp) {
        function executeBoundBuilder(kind, q, opts) {
            const bound = q.__bind(target);
            const eff = opts !== undefined ? bound.options(opts) : bound;
            if (kind === "select_builder") return eff.all();
            if (q.__hasReturning()) return eff.all();
            return eff.execute();
        }

        handleObj.dialect = target.dialect;

        handleObj.from = (tbl) => makeSelectBuilder(target, initialSelectState(tbl));
        handleObj.insertInto = (tbl) => makeInsertBuilder(target, initialInsertState(tbl));
        handleObj.update = (tbl) => makeUpdateBuilder(target, initialUpdateState(tbl));
        handleObj.deleteFrom = (tbl) => makeDeleteBuilder(target, initialDeleteState(tbl));

        handleObj.sql = (strings, ...values) => {
            target.ensureOpen();
            const frag = sql(strings, ...values);
            return makeBoundSqlRunner(target, frag, undefined);
        };

        handleObj.run = async (queryOrFrag, opts) => {
            target.ensureOpen();
            const kind = getKind(queryOrFrag);
            if (
                kind === "select_builder" ||
                kind === "insert_builder" ||
                kind === "update_builder" ||
                kind === "delete_builder"
            ) {
                return executeBoundBuilder(kind, queryOrFrag, opts);
            }
            if (kind === "sql_fragment") {
                return makeBoundSqlRunner(target, queryOrFrag, normalizeOptions(opts)).all();
            }
            throw new DbError("INVALID_PARAM", "run() requires a query builder or sql fragment");
        };

        handleObj.execute = async (sqlOrQuery, paramsOrOpts, maybeOpts) => {
            target.ensureOpen();
            const kind = getKind(sqlOrQuery);
            if (kind === "sql_fragment") {
                return makeBoundSqlRunner(
                    target,
                    sqlOrQuery,
                    normalizeOptions(paramsOrOpts),
                ).execute();
            }
            if (
                kind === "insert_builder" ||
                kind === "update_builder" ||
                kind === "delete_builder"
            ) {
                const bound = sqlOrQuery.__bind(target);
                return (paramsOrOpts !== undefined ? bound.options(paramsOrOpts) : bound).execute();
            }
            if (kind === "select_builder") {
                throw new DbError("INVALID_PARAM", "execute() cannot be called on a SelectBuilder");
            }
            if (typeof sqlOrQuery !== "string") {
                throw new dbTypeError("sql must be a string, sql fragment, or mutation builder");
            }
            return unwrap(
                await rawExecOp(target.id, sqlOrQuery, paramsOrOpts, normalizeOptions(maybeOpts)),
            ).value;
        };

        handleObj.query = async (sqlOrQuery, paramsOrOpts, maybeOpts) => {
            target.ensureOpen();
            const kind = getKind(sqlOrQuery);
            if (kind === "sql_fragment") {
                return makeBoundSqlRunner(
                    target,
                    sqlOrQuery,
                    normalizeOptions(paramsOrOpts),
                ).all();
            }
            if (
                kind === "select_builder" ||
                kind === "insert_builder" ||
                kind === "update_builder" ||
                kind === "delete_builder"
            ) {
                const bound = sqlOrQuery.__bind(target);
                return (paramsOrOpts !== undefined ? bound.options(paramsOrOpts) : bound).all();
            }
            if (typeof sqlOrQuery !== "string") {
                throw new dbTypeError("sql must be a string, sql fragment, or query builder");
            }
            return unwrap(
                await rawQueryOp(target.id, sqlOrQuery, paramsOrOpts, normalizeOptions(maybeOpts)),
            ).value;
        };

        handleObj.queryOne = async (sqlOrQuery, paramsOrOpts, maybeOpts) => {
            target.ensureOpen();
            const kind = getKind(sqlOrQuery);
            if (kind === "sql_fragment") {
                const ast = dbFreeze({
                    __proto__: null,
                    kind: "sql_fragment",
                    segments: sqlOrQuery.segments,
                });
                return unwrap(
                    await opQueryOneCardinality(
                        target.id,
                        target.isTx,
                        ast,
                        sqlOrQuery.params,
                        normalizeOptions(paramsOrOpts),
                    ),
                ).value;
            }
            if (
                kind === "select_builder" ||
                kind === "insert_builder" ||
                kind === "update_builder" ||
                kind === "delete_builder"
            ) {
                const sub =
                    kind === "select_builder"
                        ? sqlOrQuery.__toSubquery()
                        : sqlOrQuery.__toAstParams();
                return unwrap(
                    await opQueryOneCardinality(
                        target.id,
                        target.isTx,
                        sub.ast,
                        sub.params,
                        normalizeOptions(paramsOrOpts),
                    ),
                ).value;
            }
            if (typeof sqlOrQuery !== "string") {
                throw new dbTypeError("sql must be a string, sql fragment, or query builder");
            }
            return unwrap(
                await rawQueryOneOp(target.id, sqlOrQuery, paramsOrOpts, normalizeOptions(maybeOpts)),
            ).value;
        };
    }

    function makeTxDatabase(txId, isClosed, dialect) {
        function ensureOpen() {
            if (isClosed()) {
                throw new DbError("CLOSED", "database transaction is closed");
            }
        }

        const target = dbFreeze({
            __proto__: null,
            id: txId,
            isTx: true,
            dialect,
            ensureOpen,
        });

        async function savepoint(name, fn) {
            ensureOpen();
            if (typeof name !== "string") {
                throw new DbError(
                    "INVALID_PARAM",
                    "savepoint name must be a string",
                    "InvalidArgument",
                    "InvalidIdentifier",
                );
            }
            if (typeof fn !== "function") {
                throw new dbTypeError("savepoint callback must be a function");
            }
            unwrap(await opTxSavepoint(txId, "enter", name));
            let spClosed = false;
            const sp = makeTxDatabase(txId, () => spClosed || isClosed(), dialect);
            let result;
            try {
                result = await fn(sp);
            } catch (error) {
                spClosed = true;
                try {
                    await opTxSavepoint(txId, "rollback", name);
                    await opTxSavepoint(txId, "release", name);
                } catch {
                    // Preserve original callback error.
                }
                throw error;
            }
            spClosed = true;
            unwrap(await opTxSavepoint(txId, "release", name));
            return result;
        }

        async function transaction() {
            ensureOpen();
            throw new DbError("SQL", "nested transactions are not supported");
        }

        async function close() {
            ensureOpen();
            throw new DbError("SQL", "cannot close a transaction handle directly");
        }

        const handle = {
            savepoint,
            transaction,
            close,
        };
        addHandleBuilderMethods(handle, target, opTxExecute, opTxQuery, opTxQueryOne);
        return attachAsyncDispose(handle, close);
    }

    function makeDatabase(id, dialect) {
        let closed = false;

        function ensureOpen() {
            if (closed) {
                throw new DbError("CLOSED", "database handle is closed");
            }
        }

        const target = dbFreeze({
            __proto__: null,
            id,
            isTx: false,
            dialect,
            ensureOpen,
        });

        async function transaction(fn) {
            ensureOpen();
            if (typeof fn !== "function") {
                throw new dbTypeError("transaction callback must be a function");
            }
            const beginOutcome = unwrap(await opTxBegin(id));
            const txId = beginOutcome.id;
            const txDialect = beginOutcome.dialect || dialect;
            let txClosed = false;
            const tx = makeTxDatabase(txId, () => txClosed, txDialect);
            let result;
            try {
                result = await fn(tx);
            } catch (error) {
                txClosed = true;
                try {
                    await opTxRollback(txId);
                } catch {
                    // Preserve the original callback error.
                }
                throw error;
            }
            txClosed = true;
            unwrap(await opTxCommit(txId));
            return result;
        }

        async function close() {
            if (closed) return;
            closed = true;
            unwrap(opClose(id));
        }

        const handle = {
            transaction,
            close,
        };
        addHandleBuilderMethods(handle, target, opExecute, opQuery, opQueryOne);
        const frozenHandle = attachAsyncDispose(handle, close);
        if (internalBridge && typeof internalBridge.registerHandle === "function") {
            internalBridge.registerHandle(frozenHandle, { id, isClosed: () => closed });
        }
        return frozenHandle;
    }

    async function open(config) {
        let configJson;
        if (typeof config === "string") {
            configJson = config;
        } else if (config !== null && typeof config === "object" && !opIsProxy(config) && !dbIsArray(config)) {
            try {
                configJson = dbJsonStringify(config);
            } catch {
                throw new DbError("CONFIG", "configuration could not be serialized to JSON");
            }
            if (typeof configJson !== "string") {
                throw new DbError("CONFIG", "configuration must be a JSON object or string");
            }
        } else {
            throw new DbError("CONFIG", "configuration must be a JSON object or string");
        }
        const outcome = unwrap(await opOpen(configJson));
        return makeDatabase(outcome.id, outcome.dialect);
    }

    async function openSqlite(database) {
        const target = database === undefined ? ":memory:" : database;
        if (typeof target !== "string") {
            throw new DbError("CONFIG", "database must be a string");
        }
        const outcome = unwrap(await opOpenSqlite(target));
        return makeDatabase(outcome.id, outcome.dialect);
    }

    return dbFreeze({
        DbError,
        open,
        openSqlite,
        sql,
        table,
        col,
        func,
        select,
        insertInto,
        update,
        deleteFrom,
    });
})
