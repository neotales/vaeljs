function installVaelDb(host) {
    "use strict";

    if (!host || typeof host !== "object") {
        throw new TypeError("vael:db host must be an object");
    }

    const dbOps =
        host.ops !== null && typeof host.ops === "object" ? host.ops : host;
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
    const opIsProxy =
        typeof host.isProxy === "function"
            ? host.isProxy
            : dbOps.op_vael_db_is_proxy;
    const opQueryToSql = dbOps.op_vael_db_query_to_sql;
    const opQueryExecute = dbOps.op_vael_db_query_execute;
    const opQueryAll = dbOps.op_vael_db_query_all;
    const opQueryFirst = dbOps.op_vael_db_query_first;
    const opQueryStrictOne = dbOps.op_vael_db_query_strict_one;
    const opQueryOneCardinality = dbOps.op_vael_db_query_one_cardinality;
    const opQueryExists = dbOps.op_vael_db_query_exists;
    const registerHandle =
        typeof host.registerHandle === "function" ? host.registerHandle : null;

    const dbError = Error;
    const dbTypeError = TypeError;
    const dbFreeze = typeof host.objectFreeze === "function" ? host.objectFreeze : Object.freeze;
    const dbCreate = Object.create;
    const dbDefineProperty = Object.defineProperty;
    const dbHasOwn = Object.hasOwn;
    const dbKeys = Object.keys;
    const dbGetOwnPropDesc = Object.getOwnPropertyDescriptor;
    const dbGetProto = Object.getPrototypeOf;
    const dbObjectProto = Object.prototype;
    const dbIsArray = Array.isArray;
    const dbJsonStringify = JSON.stringify;
    const dbMap = Map;
    const dbSet = Set;
    const dbWeakMap = typeof host.WeakMap === "function" ? host.WeakMap : WeakMap;
    const dbWeakMapGet =
        typeof host.weakMapGet === "function"
            ? host.weakMapGet
            : Function.prototype.call.bind(WeakMap.prototype.get);
    const dbWeakMapSet =
        typeof host.weakMapSet === "function"
            ? host.weakMapSet
            : Function.prototype.call.bind(WeakMap.prototype.set);
    const dbAsyncDispose =
        typeof Symbol.asyncDispose === "symbol" ? Symbol.asyncDispose : null;

    const dbBrandMap = new dbWeakMap();
    const MAX_JS_COMPILE_DEPTH = 512;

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

    function setBrand(obj, meta) {
        dbWeakMapSet(dbBrandMap, obj, meta);
        return obj;
    }

    function getBrand(val) {
        if (val === null || typeof val !== "object" || opIsProxy(val)) return undefined;
        return dbWeakMapGet(dbBrandMap, val);
    }

    function getKind(val) {
        const b = getBrand(val);
        return b === undefined ? null : b.kind;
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
        const entries = new Array(keys.length);
        for (let i = 0; i < keys.length; i++) {
            const key = keys[i];
            const desc = dbGetOwnPropDesc(obj, key);
            if (!desc || !dbHasOwn(desc, "value") || dbHasOwn(desc, "get") || dbHasOwn(desc, "set")) {
                throw new DbError("INVALID_PARAM", errMsg);
            }
            entries[i] = [key, desc.value];
        }
        return entries;
    }

    function readDenseArrayElement(arr, idx, errMsg) {
        const desc = dbGetOwnPropDesc(arr, idx);
        if (!desc || !dbHasOwn(desc, "value") || dbHasOwn(desc, "get") || dbHasOwn(desc, "set")) {
            throw new DbError("INVALID_PARAM", errMsg);
        }
        return desc.value;
    }

    function readDenseArray(arr, errMsg) {
        if (!isPlainArray(arr)) {
            throw new DbError("INVALID_PARAM", errMsg);
        }
        const out = new Array(arr.length);
        for (let i = 0; i < arr.length; i++) {
            out[i] = readDenseArrayElement(arr, i, errMsg);
        }
        return out;
    }

    function readOwnRowValue(row, colName) {
        if (row === null || typeof row !== "object" || !dbHasOwn(row, colName)) {
            throw new DbError(
                "INVALID_PARAM",
                "requested column or alias is not present in query result",
            );
        }
        const desc = dbGetOwnPropDesc(row, colName);
        if (!desc || !dbHasOwn(desc, "value") || dbHasOwn(desc, "get") || dbHasOwn(desc, "set")) {
            throw new DbError("INVALID_PARAM", "invalid query result property");
        }
        return desc.value;
    }

    function pushChain(prev, value) {
        return dbFreeze({ __proto__: null, prev, value });
    }

    function flattenChain(node) {
        let len = 0;
        let cur = node;
        while (cur !== null) {
            len++;
            cur = cur.prev;
        }
        const out = new Array(len);
        cur = node;
        for (let i = len - 1; i >= 0; i--) {
            out[i] = cur.value;
            cur = cur.prev;
        }
        return out;
    }

    function normalizeTableRef(t) {
        if (typeof t === "string") {
            return dbFreeze({ __proto__: null, name: t });
        }
        const brand = getBrand(t);
        if (brand !== undefined && brand.kind === "table") {
            return brand.ast;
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
        const out = { __proto__: null, name };
        if (schema !== undefined) out.schema = schema;
        if (as !== undefined) out.as = as;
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
        const ast = { __proto__: null, name };
        if (schema !== undefined) ast.schema = schema;
        if (as !== undefined) ast.as = as;
        dbFreeze(ast);
        const out = { __proto__: null, name };
        if (schema !== undefined) out.schema = schema;
        if (as !== undefined) out.as = as;
        return setBrand(dbFreeze(out), dbFreeze({ __proto__: null, kind: "table", ast }));
    }

    function col(tableOrColumn, column) {
        if (column === undefined) {
            if (typeof tableOrColumn !== "string") {
                throw new DbError("INVALID_PARAM", "column name must be a string");
            }
            const out = dbFreeze({ __proto__: null, column: tableOrColumn });
            return setBrand(
                out,
                dbFreeze({ __proto__: null, kind: "column", table: undefined, column: tableOrColumn }),
            );
        }
        if (typeof tableOrColumn !== "string" || typeof column !== "string") {
            throw new DbError("INVALID_PARAM", "table and column names must be strings");
        }
        const out = dbFreeze({ __proto__: null, table: tableOrColumn, column });
        return setBrand(
            out,
            dbFreeze({ __proto__: null, kind: "column", table: tableOrColumn, column }),
        );
    }

    function makeExpr(recipe) {
        const obj = dbFreeze({ __proto__: null });
        return setBrand(obj, dbFreeze({ __proto__: null, kind: "expr", recipe }));
    }

    function toColumnExprRecipe(item) {
        if (typeof item === "string") {
            return dbFreeze({ __proto__: null, tag: "col", table: undefined, column: item });
        }
        const brand = getBrand(item);
        if (brand !== undefined) {
            if (brand.kind === "column") {
                return dbFreeze({ __proto__: null, tag: "col", table: brand.table, column: brand.column });
            }
            if (brand.kind === "expr") {
                return brand.recipe;
            }
            if (brand.kind === "sql_fragment") {
                return dbFreeze({ __proto__: null, tag: "sql_fragment", fragBrand: brand });
            }
        }
        throw new DbError("INVALID_PARAM", "expected column name, column ref, or expression");
    }

    function toValueExprRecipe(val) {
        const brand = getBrand(val);
        if (brand !== undefined) {
            if (brand.kind === "column") {
                return dbFreeze({ __proto__: null, tag: "col", table: brand.table, column: brand.column });
            }
            if (brand.kind === "expr") {
                return brand.recipe;
            }
            if (brand.kind === "sql_fragment") {
                return dbFreeze({ __proto__: null, tag: "sql_fragment", fragBrand: brand });
            }
        }
        return dbFreeze({ __proto__: null, tag: "val", value: val });
    }

    function emitFragmentSegments(fragBrand, targetParams, previewOut) {
        const segments = [];
        const stack = [[fragBrand.parts, 0]];
        while (stack.length > 0) {
            const frame = stack[stack.length - 1];
            const parts = frame[0];
            const idx = frame[1];
            if (idx >= parts.length) {
                stack.pop();
                continue;
            }
            frame[1] = idx + 1;
            const part = parts[idx];
            if (part.kind === "frag") {
                stack.push([part.fragBrand.parts, 0]);
                continue;
            }
            if (part.kind === "text") {
                segments.push(dbFreeze({ __proto__: null, kind: "text", text: part.text }));
                if (previewOut !== null) previewOut.push(part.text);
            } else if (part.kind === "ident") {
                const seg = { __proto__: null, kind: "ident", column: part.column };
                if (part.table !== undefined) seg.table = part.table;
                segments.push(dbFreeze(seg));
                if (previewOut !== null) {
                    previewOut.push(
                        part.table !== undefined
                            ? `"${part.table}"."${part.column}"`
                            : `"${part.column}"`,
                    );
                }
            } else if (part.kind === "param") {
                const pIdx = targetParams.length;
                targetParams.push(part.value);
                segments.push(dbFreeze({ __proto__: null, kind: "param", index: pIdx }));
                if (previewOut !== null) previewOut.push("?");
            } else if (part.kind === "raw") {
                const rawParams = part.rawParams;
                const paramIndices = new Array(rawParams.length);
                for (let j = 0; j < rawParams.length; j++) {
                    paramIndices[j] = targetParams.length;
                    targetParams.push(rawParams[j]);
                }
                segments.push(
                    dbFreeze({
                        __proto__: null,
                        kind: "raw",
                        sql: part.sql,
                        paramIndices: dbFreeze(paramIndices),
                    }),
                );
                if (previewOut !== null) previewOut.push(part.sql);
            }
        }
        return dbFreeze(segments);
    }

    function compileFragment(fragBrand) {
        if (fragBrand.compiled !== null) {
            return fragBrand.compiled;
        }
        const params = [];
        const segments = emitFragmentSegments(fragBrand, params, null);
        fragBrand.compiled = dbFreeze({
            __proto__: null,
            segments,
            params: dbFreeze(params),
        });
        return fragBrand.compiled;
    }

    function computeFragmentPreviewSql(fragBrand) {
        if (fragBrand.previewSql !== null) {
            return fragBrand.previewSql;
        }
        const previewOut = [];
        const stack = [[fragBrand.parts, 0]];
        while (stack.length > 0) {
            const frame = stack[stack.length - 1];
            const parts = frame[0];
            const idx = frame[1];
            if (idx >= parts.length) {
                stack.pop();
                continue;
            }
            frame[1] = idx + 1;
            const part = parts[idx];
            if (part.kind === "frag") {
                stack.push([part.fragBrand.parts, 0]);
            } else if (part.kind === "text") {
                previewOut.push(part.text);
            } else if (part.kind === "ident") {
                previewOut.push(
                    part.table !== undefined ? `"${part.table}"."${part.column}"` : `"${part.column}"`,
                );
            } else if (part.kind === "param") {
                previewOut.push("?");
            } else if (part.kind === "raw") {
                previewOut.push(part.sql);
            }
        }
        fragBrand.previewSql = previewOut.join("");
        return fragBrand.previewSql;
    }

    function compileRecipe(recipe, params, depth) {
        if (depth > MAX_JS_COMPILE_DEPTH) {
            throw new DbError(
                "INVALID_PARAM",
                "query AST exceeds maximum nesting depth",
                "InvalidArgument",
                "ExpressionTooDeep",
            );
        }
        switch (recipe.tag) {
            case "col": {
                const out = { __proto__: null, kind: "col", column: recipe.column };
                if (recipe.table !== undefined) out.table = recipe.table;
                return dbFreeze(out);
            }
            case "val": {
                const index = params.length;
                params.push(recipe.value);
                return dbFreeze({ __proto__: null, kind: "param", index });
            }
            case "null":
                return dbFreeze({ __proto__: null, kind: "null" });
            case "wildcard":
                return dbFreeze({ __proto__: null, kind: "wildcard" });
            case "excluded":
                return dbFreeze({ __proto__: null, kind: "excluded", column: recipe.column });
            case "binary":
                return dbFreeze({
                    __proto__: null,
                    kind: "binary",
                    op: recipe.op,
                    left: compileRecipe(recipe.left, params, depth + 1),
                    right: compileRecipe(recipe.right, params, depth + 1),
                });
            case "nary": {
                const src = recipe.items;
                const items = new Array(src.length);
                for (let i = 0; i < src.length; i++) {
                    items[i] = compileRecipe(src[i], params, depth + 1);
                }
                return dbFreeze({ __proto__: null, kind: recipe.kind, items: dbFreeze(items) });
            }
            case "unary":
                return dbFreeze({
                    __proto__: null,
                    kind: recipe.kind,
                    expr: compileRecipe(recipe.expr, params, depth + 1),
                });
            case "in": {
                const expr = compileRecipe(recipe.expr, params, depth + 1);
                const src = recipe.list;
                const list = new Array(src.length);
                for (let i = 0; i < src.length; i++) {
                    list[i] = compileRecipe(src[i], params, depth + 1);
                }
                return dbFreeze({
                    __proto__: null,
                    kind: recipe.negated ? "notIn" : "in",
                    expr,
                    list: dbFreeze(list),
                });
            }
            case "inSubquery": {
                const expr = compileRecipe(recipe.expr, params, depth + 1);
                const query = recipe.subBrand.compileInto(params);
                return dbFreeze({
                    __proto__: null,
                    kind: recipe.negated ? "notInSubquery" : "inSubquery",
                    expr,
                    query,
                });
            }
            case "between":
                return dbFreeze({
                    __proto__: null,
                    kind: "between",
                    expr: compileRecipe(recipe.expr, params, depth + 1),
                    low: compileRecipe(recipe.low, params, depth + 1),
                    high: compileRecipe(recipe.high, params, depth + 1),
                    negated: recipe.negated,
                });
            case "func": {
                const src = recipe.args;
                const args = new Array(src.length);
                for (let i = 0; i < src.length; i++) {
                    args[i] = compileRecipe(src[i], params, depth + 1);
                }
                return dbFreeze({
                    __proto__: null,
                    kind: "func",
                    name: recipe.name,
                    args: dbFreeze(args),
                    distinct: recipe.distinct,
                });
            }
            case "case": {
                const src = recipe.arms;
                const whenThen = new Array(src.length);
                for (let i = 0; i < src.length; i++) {
                    const arm = src[i];
                    whenThen[i] = dbFreeze({
                        __proto__: null,
                        when: compileRecipe(arm[0], params, depth + 1),
                        then: compileRecipe(arm[1], params, depth + 1),
                    });
                }
                const out = { __proto__: null, kind: "case", whenThen: dbFreeze(whenThen) };
                if (recipe.elseRecipe !== undefined) {
                    out.elseExpr = compileRecipe(recipe.elseRecipe, params, depth + 1);
                }
                return dbFreeze(out);
            }
            case "subquery":
                return dbFreeze({
                    __proto__: null,
                    kind: "subquery",
                    query: recipe.subBrand.compileInto(params),
                });
            case "exists":
                return dbFreeze({
                    __proto__: null,
                    kind: "exists",
                    query: recipe.subBrand.compileInto(params),
                });
            case "sql_fragment": {
                const segments = emitFragmentSegments(recipe.fragBrand, params, null);
                return dbFreeze({ __proto__: null, kind: "sql_fragment", segments });
            }
            case "byDialect": {
                const overrides = new Array(recipe.overrides.length);
                const out = { __proto__: null, kind: "byDialect", overrides: null };
                if (recipe.defaultRecipe !== undefined) {
                    out.default = compileRecipe(recipe.defaultRecipe, params, depth + 1);
                }
                for (let i = 0; i < recipe.overrides.length; i++) {
                    const [dialectName, exprRecipe] = recipe.overrides[i];
                    overrides[i] = dbFreeze({
                        __proto__: null,
                        dialect: dialectName,
                        expr: compileRecipe(exprRecipe, params, depth + 1),
                    });
                }
                out.overrides = dbFreeze(overrides);
                return dbFreeze(out);
            }
            default:
                throw new DbError("INVALID_PARAM", "unknown expression recipe");
        }
    }

    function makeFuncExpr(name, args, distinct) {
        if (typeof name !== "string") {
            throw new DbError("INVALID_PARAM", "SQL function name must be a string");
        }
        const compiledArgs = new Array(args.length);
        const isCount = name.toUpperCase() === "COUNT";
        for (let i = 0; i < args.length; i++) {
            const arg = args[i];
            if (isCount && arg === "*") {
                compiledArgs[i] = dbFreeze({ __proto__: null, tag: "wildcard" });
            } else {
                compiledArgs[i] = toValueExprRecipe(arg);
            }
        }
        return makeExpr(
            dbFreeze({ __proto__: null, tag: "func", name, args: dbFreeze(compiledArgs), distinct }),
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

    function makeSqlFragment(parts) {
        const fragBrand = {
            __proto__: null,
            kind: "sql_fragment",
            parts: dbFreeze(parts),
            compiled: null,
            previewSql: null,
        };
        const frag = {
            __proto__: null,
            toSql(dialect) {
                if (typeof dialect !== "string") {
                    throw new DbError(
                        "INVALID_PARAM",
                        "dialect is required when calling toSql() on a standalone sql fragment",
                    );
                }
                const compiled = compileFragment(fragBrand);
                const ast = { __proto__: null, kind: "sql_fragment", segments: compiled.segments };
                return unwrap(opQueryToSql(dialect, ast, compiled.params)).value;
            },
        };
        dbDefineProperty(frag, "sql", {
            __proto__: null,
            get: () => computeFragmentPreviewSql(fragBrand),
            enumerable: true,
            configurable: false,
        });
        dbDefineProperty(frag, "params", {
            __proto__: null,
            get: () => compileFragment(fragBrand).params,
            enumerable: true,
            configurable: false,
        });
        return setBrand(dbFreeze(frag), fragBrand);
    }

    function appendFragmentPart(parts, val) {
        const brand = getBrand(val);
        if (brand !== undefined) {
            if (brand.kind === "sql_fragment") {
                parts.push(dbFreeze({ __proto__: null, kind: "frag", fragBrand: brand }));
                return;
            }
            if (brand.kind === "column") {
                parts.push(
                    dbFreeze({
                        __proto__: null,
                        kind: "ident",
                        table: brand.table,
                        column: brand.column,
                    }),
                );
                return;
            }
            if (brand.kind === "table") {
                parts.push(
                    dbFreeze({
                        __proto__: null,
                        kind: "ident",
                        table: brand.ast.schema,
                        column: brand.ast.name,
                    }),
                );
                return;
            }
        }
        parts.push(dbFreeze({ __proto__: null, kind: "param", value: val }));
    }

    function sql(strings, ...values) {
        if (!isPlainArray(strings) || strings.length === 0) {
            throw new DbError("INVALID_PARAM", "sql must be called as a tagged template literal");
        }
        const parts = [];
        for (let i = 0; i < strings.length; i++) {
            const text = readDenseArrayElement(
                strings,
                i,
                "sql template strings must be a dense string array",
            );
            if (typeof text !== "string") {
                throw new DbError("INVALID_PARAM", "sql template strings must be strings");
            }
            if (text.length > 0) {
                parts.push(dbFreeze({ __proto__: null, kind: "text", text }));
            }
            if (i < values.length) {
                appendFragmentPart(parts, values[i]);
            }
        }
        return makeSqlFragment(parts);
    }

    function makeTypedParam(type, value) {
        const obj = dbFreeze({
            __proto__: null,
            __vaelDbKind: "typed_param",
            type,
            value,
        });
        return setBrand(obj, dbFreeze({ __proto__: null, kind: "typed_param" }));
    }

    dbDefineProperty(sql, "ident", {
        __proto__: null,
        value: (name) => {
            if (typeof name !== "string") {
                throw new DbError("INVALID_PARAM", "sql.ident name must be a string");
            }
            return col(name);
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
            const params =
                rawParams === undefined
                    ? dbFreeze([])
                    : dbFreeze(readDenseArray(rawParams, "sql.raw params must be a dense data array"));
            return makeSqlFragment([
                dbFreeze({
                    __proto__: null,
                    kind: "raw",
                    sql: text,
                    rawParams: params,
                }),
            ]);
        },
        enumerable: true,
        writable: false,
        configurable: false,
    });
    dbDefineProperty(sql, "join", {
        __proto__: null,
        value: (parts, separator = ", ") => {
            const rawParts = readDenseArray(parts, "sql.join parts must be a dense data array");
            if (typeof separator !== "string") {
                throw new DbError("INVALID_PARAM", "sql.join separator must be a string");
            }
            const outParts = [];
            for (let i = 0; i < rawParts.length; i++) {
                if (i > 0 && separator.length > 0) {
                    outParts.push(dbFreeze({ __proto__: null, kind: "text", text: separator }));
                }
                appendFragmentPart(outParts, rawParts[i]);
            }
            return makeSqlFragment(outParts);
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

    function makeBinaryRecipe(op, lhs, rhs, lhsIsColumn = true, rhsIsColumn = false) {
        return dbFreeze({
            __proto__: null,
            tag: "binary",
            op,
            left: lhsIsColumn ? toColumnExprRecipe(lhs) : toValueExprRecipe(lhs),
            right: rhsIsColumn ? toColumnExprRecipe(rhs) : toValueExprRecipe(rhs),
        });
    }

    function makeNaryRecipe(kind, predicates) {
        const items = new Array(predicates.length);
        for (let i = 0; i < predicates.length; i++) {
            items[i] = toColumnExprRecipe(predicates[i]);
        }
        return dbFreeze({ __proto__: null, tag: "nary", kind, items: dbFreeze(items) });
    }

    function makeInRecipe(lhs, valuesOrSubquery, negated) {
        const expr = toColumnExprRecipe(lhs);
        const brand = getBrand(valuesOrSubquery);
        if (brand !== undefined && brand.kind === "select_builder") {
            return dbFreeze({
                __proto__: null,
                tag: "inSubquery",
                expr,
                subBrand: brand,
                negated,
            });
        }
        const rawVals = readDenseArray(
            valuesOrSubquery,
            "inList values must be a dense data array or SelectBuilder",
        );
        const list = new Array(rawVals.length);
        for (let i = 0; i < rawVals.length; i++) {
            list[i] = toValueExprRecipe(rawVals[i]);
        }
        return dbFreeze({
            __proto__: null,
            tag: "in",
            expr,
            list: dbFreeze(list),
            negated,
        });
    }

    const exprBuilder = dbFreeze({
        __proto__: null,
        col: (a, b) => {
            const c = col(a, b);
            const brand = getBrand(c);
            return makeExpr(
                dbFreeze({ __proto__: null, tag: "col", table: brand.table, column: brand.column }),
            );
        },
        lit: (v) => makeExpr(dbFreeze({ __proto__: null, tag: "val", value: v })),
        val: (v) => makeExpr(dbFreeze({ __proto__: null, tag: "val", value: v })),
        null: () => makeExpr(dbFreeze({ __proto__: null, tag: "null" })),
        excluded: (column) => {
            if (typeof column !== "string") {
                throw new DbError("INVALID_PARAM", "excluded column must be a string");
            }
            return makeExpr(dbFreeze({ __proto__: null, tag: "excluded", column }));
        },
        eq: (lhs, rhs) => makeExpr(makeBinaryRecipe("eq", lhs, rhs)),
        ne: (lhs, rhs) => makeExpr(makeBinaryRecipe("ne", lhs, rhs)),
        lt: (lhs, rhs) => makeExpr(makeBinaryRecipe("lt", lhs, rhs)),
        lte: (lhs, rhs) => makeExpr(makeBinaryRecipe("lte", lhs, rhs)),
        le: (lhs, rhs) => makeExpr(makeBinaryRecipe("lte", lhs, rhs)),
        gt: (lhs, rhs) => makeExpr(makeBinaryRecipe("gt", lhs, rhs)),
        gte: (lhs, rhs) => makeExpr(makeBinaryRecipe("gte", lhs, rhs)),
        ge: (lhs, rhs) => makeExpr(makeBinaryRecipe("gte", lhs, rhs)),
        like: (lhs, pattern) => makeExpr(makeBinaryRecipe("like", lhs, pattern)),
        notLike: (lhs, pattern) => makeExpr(makeBinaryRecipe("notLike", lhs, pattern)),
        iLike: (lhs, pattern) => makeExpr(makeBinaryRecipe("ilike", lhs, pattern)),
        ilike: (lhs, pattern) => makeExpr(makeBinaryRecipe("ilike", lhs, pattern)),
        notILike: (lhs, pattern) => makeExpr(makeBinaryRecipe("notIlike", lhs, pattern)),
        notIlike: (lhs, pattern) => makeExpr(makeBinaryRecipe("notIlike", lhs, pattern)),
        inList: (lhs, values) => makeExpr(makeInRecipe(lhs, values, false)),
        in: (lhs, values) => makeExpr(makeInRecipe(lhs, values, false)),
        notInList: (lhs, values) => makeExpr(makeInRecipe(lhs, values, true)),
        notIn: (lhs, values) => makeExpr(makeInRecipe(lhs, values, true)),
        isNull: (lhs) =>
            makeExpr(dbFreeze({ __proto__: null, tag: "unary", kind: "isNull", expr: toColumnExprRecipe(lhs) })),
        isNotNull: (lhs) =>
            makeExpr(
                dbFreeze({ __proto__: null, tag: "unary", kind: "isNotNull", expr: toColumnExprRecipe(lhs) }),
            ),
        between: (lhs, low, high) =>
            makeExpr(
                dbFreeze({
                    __proto__: null,
                    tag: "between",
                    expr: toColumnExprRecipe(lhs),
                    low: toValueExprRecipe(low),
                    high: toValueExprRecipe(high),
                    negated: false,
                }),
            ),
        notBetween: (lhs, low, high) =>
            makeExpr(
                dbFreeze({
                    __proto__: null,
                    tag: "between",
                    expr: toColumnExprRecipe(lhs),
                    low: toValueExprRecipe(low),
                    high: toValueExprRecipe(high),
                    negated: true,
                }),
            ),
        and: (...predicates) => makeExpr(makeNaryRecipe("and", predicates)),
        or: (...predicates) => makeExpr(makeNaryRecipe("or", predicates)),
        not: (predicate) =>
            makeExpr(
                dbFreeze({ __proto__: null, tag: "unary", kind: "not", expr: toColumnExprRecipe(predicate) }),
            ),
        add: (lhs, rhs) => makeExpr(makeBinaryRecipe("add", lhs, rhs, false)),
        sub: (lhs, rhs) => makeExpr(makeBinaryRecipe("sub", lhs, rhs, false)),
        mul: (lhs, rhs) => makeExpr(makeBinaryRecipe("mul", lhs, rhs, false)),
        div: (lhs, rhs) => makeExpr(makeBinaryRecipe("div", lhs, rhs, false)),
        neg: (exprVal) =>
            makeExpr(dbFreeze({ __proto__: null, tag: "unary", kind: "neg", expr: toValueExprRecipe(exprVal) })),
        func: (name, ...args) => func(name, ...args),
        countAll: () => func("COUNT", "*"),
        count: (exprVal) => (exprVal === undefined ? func("COUNT", "*") : func("COUNT", exprVal)),
        sum: (exprVal) => func("SUM", exprVal),
        avg: (exprVal) => func("AVG", exprVal),
        min: (exprVal) => func("MIN", exprVal),
        max: (exprVal) => func("MAX", exprVal),
        coalesce: (...args) => func("COALESCE", ...args),
        caseWhen: (arms, elseVal) => {
            const rawArms = readDenseArray(arms, "caseWhen arms must be a dense array");
            const compiledArms = new Array(rawArms.length);
            for (let i = 0; i < rawArms.length; i++) {
                const arm = rawArms[i];
                let w;
                let t;
                if (isPlainArray(arm) && arm.length === 2) {
                    w = readDenseArrayElement(arm, 0, "caseWhen arm must be a dense [when, then]");
                    t = readDenseArrayElement(arm, 1, "caseWhen arm must be a dense [when, then]");
                } else if (isPlainObject(arm)) {
                    if (!dbHasOwn(arm, "when") || !dbHasOwn(arm, "then")) {
                        throw new DbError("INVALID_PARAM", "caseWhen arm requires when and then");
                    }
                    w = readOwnProp(arm, "when", "caseWhen arm requires when");
                    t = readOwnProp(arm, "then", "caseWhen arm requires then");
                } else {
                    throw new DbError("INVALID_PARAM", "caseWhen arm must be [when, then] or { when, then }");
                }
                compiledArms[i] = [toColumnExprRecipe(w), toValueExprRecipe(t)];
            }
            const recipe = { __proto__: null, tag: "case", arms: dbFreeze(compiledArms) };
            if (elseVal !== undefined) {
                recipe.elseRecipe = toValueExprRecipe(elseVal);
            }
            return makeExpr(dbFreeze(recipe));
        },
        exists: (subqueryBuilder) => {
            const subBrand = getBrand(subqueryBuilder);
            if (subBrand === undefined || subBrand.kind !== "select_builder") {
                throw new DbError("INVALID_PARAM", "exists() requires a SelectBuilder");
            }
            return makeExpr(dbFreeze({ __proto__: null, tag: "exists", subBrand }));
        },
        subquery: (subqueryBuilder) => {
            const subBrand = getBrand(subqueryBuilder);
            if (subBrand === undefined || subBrand.kind !== "select_builder") {
                throw new DbError("INVALID_PARAM", "subquery() requires a SelectBuilder");
            }
            return makeExpr(dbFreeze({ __proto__: null, tag: "subquery", subBrand }));
        },
        raw: (fragmentOrSql, rawParams) => {
            const existing = getBrand(fragmentOrSql);
            const frag =
                existing !== undefined && existing.kind === "sql_fragment"
                    ? fragmentOrSql
                    : sql.raw(fragmentOrSql, rawParams);
            return makeExpr(
                dbFreeze({ __proto__: null, tag: "sql_fragment", fragBrand: getBrand(frag) }),
            );
        },
        byDialect: (defaultExpr, overridesObj) => {
            const recipe = { __proto__: null, tag: "byDialect", overrides: dbFreeze([]) };
            if (defaultExpr !== undefined && defaultExpr !== null) {
                recipe.defaultRecipe = toValueExprRecipe(defaultExpr);
            }
            if (overridesObj !== undefined) {
                const entries = readOwnDataEntries(
                    overridesObj,
                    "byDialect overrides must be a plain object",
                );
                const overrides = new Array(entries.length);
                for (let i = 0; i < entries.length; i++) {
                    overrides[i] = [entries[i][0], toValueExprRecipe(entries[i][1])];
                }
                recipe.overrides = dbFreeze(overrides);
            }
            return makeExpr(dbFreeze(recipe));
        },
    });

    function resolvePredicateRecipe(args) {
        if (args.length === 1) {
            const arg = args[0];
            if (typeof arg === "function") {
                return toColumnExprRecipe(arg(exprBuilder));
            }
            const k = getKind(arg);
            if (k === "expr" || k === "sql_fragment" || k === "column") {
                return toColumnExprRecipe(arg);
            }
            if (isPlainObject(arg)) {
                const entries = readOwnDataEntries(arg, "where criteria must be a plain object");
                const items = [];
                for (let i = 0; i < entries.length; i++) {
                    const [colName, val] = entries[i];
                    if (val === undefined) continue;
                    items.push(makeBinaryRecipe("eq", colName, val));
                }
                if (items.length === 0) return null;
                if (items.length === 1) return items[0];
                return dbFreeze({ __proto__: null, tag: "nary", kind: "and", items: dbFreeze(items) });
            }
            throw new DbError("INVALID_PARAM", "invalid where predicate");
        }
        if (args.length === 2) {
            return makeBinaryRecipe("eq", args[0], args[1]);
        }
        if (args.length === 3) {
            return makeBinaryRecipe(mapCompareOp(args[1]), args[0], args[2]);
        }
        throw new DbError("INVALID_PARAM", "invalid where() arguments");
    }

    function buildWhereAst(whereChain, params) {
        if (whereChain === null) return null;
        const entries = flattenChain(whereChain);
        let current = null;
        let groupKind = null;
        let groupItems = null;
        for (let i = 0; i < entries.length; i++) {
            const entry = entries[i];
            if (entry.pred === null) continue;
            const compiled = compileRecipe(entry.pred, params, 0);
            if (current === null && groupItems === null) {
                current = compiled;
            } else if (groupItems === null) {
                groupKind = entry.mode;
                groupItems = [current, compiled];
                current = null;
            } else if (groupKind === entry.mode) {
                groupItems.push(compiled);
            } else {
                current = dbFreeze({
                    __proto__: null,
                    kind: groupKind,
                    items: dbFreeze(groupItems),
                });
                groupKind = entry.mode;
                groupItems = [current, compiled];
                current = null;
            }
        }
        if (groupItems !== null) {
            return dbFreeze({
                __proto__: null,
                kind: groupKind,
                items: dbFreeze(groupItems),
            });
        }
        return current;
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

    function mergeOptions(baseOpts, overrideOpts) {
        const normOverride = normalizeOptions(overrideOpts);
        if (baseOpts === undefined) return normOverride;
        if (normOverride === undefined) return baseOpts;
        const merged = { __proto__: null };
        if (dbHasOwn(baseOpts, "maxRows")) merged.maxRows = baseOpts.maxRows;
        if (dbHasOwn(baseOpts, "maxBytes")) merged.maxBytes = baseOpts.maxBytes;
        if (dbHasOwn(baseOpts, "timeoutMs")) merged.timeoutMs = baseOpts.timeoutMs;
        if (dbHasOwn(normOverride, "maxRows")) merged.maxRows = normOverride.maxRows;
        if (dbHasOwn(normOverride, "maxBytes")) merged.maxBytes = normOverride.maxBytes;
        if (dbHasOwn(normOverride, "timeoutMs")) merged.timeoutMs = normOverride.timeoutMs;
        return dbFreeze(merged);
    }

    function parseReturningNodes(args) {
        if (args.length === 1 && opIsProxy(args[0])) {
            throw new DbError("INVALID_PARAM", "returning list must not be a Proxy");
        }
        const list =
            args.length === 1 && dbIsArray(args[0])
                ? readDenseArray(args[0], "returning list must be a dense data array")
                : args;
        const items = new Array(list.length);
        for (let i = 0; i < list.length; i++) {
            items[i] = dbFreeze({ __proto__: null, kind: "expr", recipe: toColumnExprRecipe(list[i]) });
        }
        return items;
    }

    function compileReturningAst(itemNodes, params) {
        if (itemNodes.length === 0) return dbFreeze([]);
        const out = new Array(itemNodes.length);
        for (let i = 0; i < itemNodes.length; i++) {
            const node = itemNodes[i];
            if (node.kind === "star") {
                out[i] = dbFreeze({ __proto__: null, kind: "star" });
            } else {
                out[i] = dbFreeze({
                    __proto__: null,
                    kind: "expr",
                    expr: compileRecipe(node.recipe, params, 0),
                });
            }
        }
        return dbFreeze(out);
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

    function buildSelectColAst(colArg) {
        if (typeof colArg === "string") {
            return dbFreeze({ __proto__: null, kind: "col", column: colArg });
        }
        const brand = getBrand(colArg);
        if (brand !== undefined && brand.kind === "column") {
            const out = { __proto__: null, kind: "col", column: brand.column };
            if (brand.table !== undefined) out.table = brand.table;
            return dbFreeze(out);
        }
        throw new DbError("INVALID_PARAM", "column argument must be a column name or col()");
    }

    function makeSelectBuilder(target, state) {
        function cloneWith(patch) {
            const nextState = {
                __proto__: null,
                cteChain: state.cteChain,
                distinct: state.distinct,
                hasExplicitSelect: state.hasExplicitSelect,
                itemChain: state.itemChain,
                from: state.from,
                joinChain: state.joinChain,
                whereChain: state.whereChain,
                groupByChain: state.groupByChain,
                havingChain: state.havingChain,
                orderByChain: state.orderByChain,
                limit: state.limit,
                offset: state.offset,
                lock: state.lock,
                setOpChain: state.setOpChain,
                options: state.options,
            };
            const keys = dbKeys(patch);
            for (let i = 0; i < keys.length; i++) {
                const k = keys[i];
                nextState[k] = patch[k];
            }
            return makeSelectBuilder(target, dbFreeze(nextState));
        }

        function compileInto(params, overrideItems, overrideLimit) {
            const cteNodes = flattenChain(state.cteChain);
            const ctes = new Array(cteNodes.length);
            for (let i = 0; i < cteNodes.length; i++) {
                const c = cteNodes[i];
                ctes[i] = dbFreeze({
                    __proto__: null,
                    name: c.name,
                    recursive: c.recursive,
                    query: c.subBrand.compileInto(params),
                });
            }

            let items;
            if (overrideItems !== undefined) {
                items = overrideItems;
            } else if (state.hasExplicitSelect) {
                const itemNodes = flattenChain(state.itemChain);
                items = new Array(itemNodes.length);
                for (let i = 0; i < itemNodes.length; i++) {
                    const n = itemNodes[i];
                    if (n.kind === "star") {
                        items[i] = dbFreeze({ __proto__: null, kind: "star" });
                    } else if (n.kind === "tableStar") {
                        items[i] = dbFreeze({ __proto__: null, kind: "tableStar", table: n.table });
                    } else {
                        const compiled = {
                            __proto__: null,
                            kind: "expr",
                            expr: compileRecipe(n.recipe, params, 0),
                        };
                        if (n.alias !== undefined) compiled.alias = n.alias;
                        items[i] = dbFreeze(compiled);
                    }
                }
                items = dbFreeze(items);
            } else {
                items = dbFreeze([dbFreeze({ __proto__: null, kind: "star" })]);
            }

            const joinNodes = flattenChain(state.joinChain);
            const joins = new Array(joinNodes.length);
            for (let i = 0; i < joinNodes.length; i++) {
                const j = joinNodes[i];
                const joinAst = { __proto__: null, kind: j.kind, table: j.table };
                if (j.onRecipe !== undefined) {
                    joinAst.on = compileRecipe(j.onRecipe, params, 0);
                }
                joins[i] = dbFreeze(joinAst);
            }

            const whereAst = buildWhereAst(state.whereChain, params);

            const gbNodes = flattenChain(state.groupByChain);
            const groupBy = new Array(gbNodes.length);
            for (let i = 0; i < gbNodes.length; i++) {
                groupBy[i] = compileRecipe(gbNodes[i], params, 0);
            }

            const havingAst = buildWhereAst(state.havingChain, params);

            const obNodes = flattenChain(state.orderByChain);
            const orderBy = new Array(obNodes.length);
            for (let i = 0; i < obNodes.length; i++) {
                const ob = obNodes[i];
                const obAst = {
                    __proto__: null,
                    expr: compileRecipe(ob.exprRecipe, params, 0),
                    dir: ob.dir,
                };
                if (ob.nulls !== undefined) obAst.nulls = ob.nulls;
                orderBy[i] = dbFreeze(obAst);
            }

            const setOpNodes = flattenChain(state.setOpChain);
            const setOps = new Array(setOpNodes.length);
            for (let i = 0; i < setOpNodes.length; i++) {
                const so = setOpNodes[i];
                setOps[i] = dbFreeze({
                    __proto__: null,
                    op: so.op,
                    query: so.subBrand.compileInto(params),
                });
            }

            const ast = {
                __proto__: null,
                kind: "select",
                ctes: dbFreeze(ctes),
                distinct: state.distinct,
                items,
                joins: dbFreeze(joins),
                groupBy: dbFreeze(groupBy),
                orderBy: dbFreeze(orderBy),
                setOps: dbFreeze(setOps),
            };
            if (state.from !== null) ast.from = state.from;
            if (whereAst !== null) ast.where = whereAst;
            if (havingAst !== null) ast.having = havingAst;
            const limit = overrideLimit !== undefined ? overrideLimit : state.limit;
            if (limit !== undefined) ast.limit = limit;
            if (state.offset !== undefined) ast.offset = state.offset;
            if (state.lock !== undefined) ast.lock = state.lock;
            return dbFreeze(ast);
        }

        function buildAstAndParams(overrideItems, overrideLimit) {
            const params = [];
            const ast = compileInto(params, overrideItems, overrideLimit);
            return { __proto__: null, ast, params: dbFreeze(params) };
        }

        function addJoin(joinKind, tbl, onArgs) {
            const tableAst = normalizeTableRef(tbl);
            let onRecipe;
            if (joinKind !== "cross") {
                if (onArgs.length === 1) {
                    const onArg = onArgs[0];
                    onRecipe =
                        typeof onArg === "function"
                            ? toColumnExprRecipe(onArg(exprBuilder))
                            : toColumnExprRecipe(onArg);
                } else if (onArgs.length === 2) {
                    onRecipe = makeBinaryRecipe("eq", onArgs[0], onArgs[1], true, true);
                } else {
                    throw new DbError("INVALID_PARAM", "join requires an ON predicate");
                }
            } else if (onArgs.length > 0) {
                throw new DbError("INVALID_PARAM", "crossJoin does not accept an ON predicate");
            }
            return cloneWith({
                joinChain: pushChain(
                    state.joinChain,
                    dbFreeze({ __proto__: null, kind: joinKind, table: tableAst, onRecipe }),
                ),
            });
        }

        function addWhere(mode, args) {
            const pred = resolvePredicateRecipe(args);
            if (pred === null) return builder;
            return cloneWith({
                whereChain: pushChain(state.whereChain, dbFreeze({ __proto__: null, mode, pred })),
            });
        }

        function addSimpleWhere(expr) {
            const pred = getBrand(expr).recipe;
            return cloneWith({
                whereChain: pushChain(
                    state.whereChain,
                    dbFreeze({ __proto__: null, mode: "and", pred }),
                ),
            });
        }

        function extractSingleColName(colArg) {
            if (typeof colArg === "string") return colArg;
            const brand = getBrand(colArg);
            if (brand !== undefined && brand.kind === "column") return brand.column;
            throw new DbError("INVALID_PARAM", "column argument must be a column name or col()");
        }

        function addWith(name, cteQuery, recursive) {
            if (typeof name !== "string") {
                throw new DbError("INVALID_PARAM", "CTE name must be a string");
            }
            const subBrand = getBrand(cteQuery);
            if (subBrand === undefined || subBrand.kind !== "select_builder") {
                throw new DbError("INVALID_PARAM", "CTE query must be a SelectBuilder");
            }
            return cloneWith({
                cteChain: pushChain(
                    state.cteChain,
                    dbFreeze({ __proto__: null, name, recursive, subBrand }),
                ),
            });
        }

        function addSetOp(op, other) {
            const subBrand = getBrand(other);
            if (subBrand === undefined || subBrand.kind !== "select_builder") {
                throw new DbError("INVALID_PARAM", `${op}() requires a SelectBuilder`);
            }
            return cloneWith({
                setOpChain: pushChain(
                    state.setOpChain,
                    dbFreeze({ __proto__: null, op, subBrand }),
                ),
            });
        }

        const builder = {
            __proto__: null,
            from(tbl) {
                return cloneWith({ from: normalizeTableRef(tbl) });
            },
            with(name, cteQuery) {
                return addWith(name, cteQuery, false);
            },
            withRecursive(name, cteQuery) {
                return addWith(name, cteQuery, true);
            },
            distinct() {
                return cloneWith({ distinct: true });
            },
            select(...args) {
                let chain = state.hasExplicitSelect ? state.itemChain : null;
                if (args.length === 1 && opIsProxy(args[0])) {
                    throw new DbError("INVALID_PARAM", "select columns must not be a Proxy");
                }
                if (args.length === 1 && dbIsArray(args[0])) {
                    const arr = readDenseArray(args[0], "select columns must be a dense data array");
                    for (let i = 0; i < arr.length; i++) {
                        chain = pushChain(
                            chain,
                            dbFreeze({ __proto__: null, kind: "expr", recipe: toColumnExprRecipe(arr[i]) }),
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
                        chain = pushChain(
                            chain,
                            dbFreeze({
                                __proto__: null,
                                kind: "expr",
                                recipe: toColumnExprRecipe(exprVal),
                                alias,
                            }),
                        );
                    }
                } else {
                    for (let i = 0; i < args.length; i++) {
                        chain = pushChain(
                            chain,
                            dbFreeze({ __proto__: null, kind: "expr", recipe: toColumnExprRecipe(args[i]) }),
                        );
                    }
                }
                return cloneWith({
                    hasExplicitSelect: true,
                    itemChain: chain,
                });
            },
            selectAll() {
                const chain = state.hasExplicitSelect ? state.itemChain : null;
                return cloneWith({
                    hasExplicitSelect: true,
                    itemChain: pushChain(chain, dbFreeze({ __proto__: null, kind: "star" })),
                });
            },
            selectTableAll(tbl) {
                if (typeof tbl !== "string") {
                    throw new DbError("INVALID_PARAM", "selectTableAll requires a table name string");
                }
                const chain = state.hasExplicitSelect ? state.itemChain : null;
                return cloneWith({
                    hasExplicitSelect: true,
                    itemChain: pushChain(
                        chain,
                        dbFreeze({ __proto__: null, kind: "tableStar", table: tbl }),
                    ),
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
                const list =
                    args.length === 1 && dbIsArray(args[0])
                        ? readDenseArray(args[0], "groupBy list must be a dense data array")
                        : args;
                let chain = state.groupByChain;
                for (let i = 0; i < list.length; i++) {
                    chain = pushChain(chain, toColumnExprRecipe(list[i]));
                }
                return cloneWith({ groupByChain: chain });
            },
            having(...args) {
                const pred = resolvePredicateRecipe(args);
                if (pred === null) return builder;
                return cloneWith({
                    havingChain: pushChain(
                        state.havingChain,
                        dbFreeze({ __proto__: null, mode: "and", pred }),
                    ),
                });
            },
            orderBy(column, dirOrOpts, maybeOpts) {
                const exprRecipe = toColumnExprRecipe(column);
                let dir = "asc";
                let nulls;
                if (typeof dirOrOpts === "string") {
                    dir = dirOrOpts;
                    if (maybeOpts !== undefined) {
                        const entries = readOwnDataEntries(
                            maybeOpts,
                            "orderBy options must be plain object",
                        );
                        for (let i = 0; i < entries.length; i++) {
                            const [k, v] = entries[i];
                            if (k === "nulls" && v !== undefined) nulls = v;
                            else if (v !== undefined) {
                                throw new DbError("INVALID_PARAM", "unknown orderBy option");
                            }
                        }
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
                const node = { __proto__: null, exprRecipe, dir };
                if (nulls !== undefined) node.nulls = nulls;
                return cloneWith({
                    orderByChain: pushChain(state.orderByChain, dbFreeze(node)),
                });
            },
            orderAsc(column, opts) {
                return builder.orderBy(column, "asc", opts);
            },
            orderDesc(column, opts) {
                return builder.orderBy(column, "desc", opts);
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
                return addSetOp("union", other);
            },
            unionAll(other) {
                return addSetOp("unionAll", other);
            },
            intersect(other) {
                return addSetOp("intersect", other);
            },
            except(other) {
                return addSetOp("except", other);
            },
            options(opts) {
                return cloneWith({ options: mergeOptions(state.options, opts) });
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
                const effLimit = state.limit === 0 ? 0 : 1;
                const useSingleColProjection =
                    !state.hasExplicitSelect && state.setOpChain === null && !state.distinct;
                const overrideItems = useSingleColProjection
                    ? dbFreeze([
                          dbFreeze({ __proto__: null, kind: "expr", expr: buildSelectColAst(column) }),
                      ])
                    : undefined;
                const { ast, params } = buildAstAndParams(overrideItems, effLimit);
                const row = unwrap(await opQueryFirst(t.id, t.isTx, ast, params, state.options)).value;
                return row === null ? null : readOwnRowValue(row, colName);
            },
            async pluck(column) {
                const t = requireBoundTarget(target);
                const colName = extractSingleColName(column);
                const useSingleColProjection =
                    !state.hasExplicitSelect && state.setOpChain === null && !state.distinct;
                const overrideItems = useSingleColProjection
                    ? dbFreeze([
                          dbFreeze({ __proto__: null, kind: "expr", expr: buildSelectColAst(column) }),
                      ])
                    : undefined;
                const { ast, params } = buildAstAndParams(overrideItems, undefined);
                const rows = unwrap(await opQueryAll(t.id, t.isTx, ast, params, state.options)).value;
                const out = new Array(rows.length);
                for (let i = 0; i < rows.length; i++) {
                    const row = readDenseArrayElement(rows, i, "invalid query result row");
                    out[i] = readOwnRowValue(row, colName);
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
                    state.cteChain !== null ||
                    state.groupByChain !== null ||
                    state.havingChain !== null ||
                    state.orderByChain !== null ||
                    state.setOpChain !== null ||
                    state.limit !== undefined ||
                    state.offset !== undefined ||
                    state.lock !== undefined
                ) {
                    throw new DbError(
                        "INVALID_PARAM",
                        "count() cannot be combined with explicit projection, distinct, CTEs, groupBy, having, orderBy, setOps, limit, offset, or lock",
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
                return readOwnRowValue(row, "count");
            },
        };
        const frozenBuilder = dbFreeze(builder);
        return setBrand(
            frozenBuilder,
            dbFreeze({
                __proto__: null,
                kind: "select_builder",
                compileInto: (params) => compileInto(params, undefined, undefined),
                toSubquery: () => buildAstAndParams(undefined, undefined),
                toAstParams: () => buildAstAndParams(undefined, undefined),
                bind: (nextTarget) => makeSelectBuilder(nextTarget, state),
                getOptions: () => state.options,
            }),
        );
    }

    function initialSelectState(tbl) {
        return dbFreeze({
            __proto__: null,
            cteChain: null,
            distinct: false,
            hasExplicitSelect: false,
            itemChain: null,
            from: tbl === undefined ? null : normalizeTableRef(tbl),
            joinChain: null,
            whereChain: null,
            groupByChain: null,
            havingChain: null,
            orderByChain: null,
            limit: undefined,
            offset: undefined,
            lock: undefined,
            setOpChain: null,
            options: undefined,
        });
    }

    function makeInsertBuilder(target, state) {
        function cloneWith(patch) {
            const nextState = {
                __proto__: null,
                table: state.table,
                columns: state.columns,
                colSet: state.colSet,
                rowChunks: state.rowChunks,
                onConflict: state.onConflict,
                returningNodes: state.returningNodes,
                options: state.options,
            };
            const keys = dbKeys(patch);
            for (let i = 0; i < keys.length; i++) {
                const k = keys[i];
                nextState[k] = patch[k];
            }
            return makeInsertBuilder(target, dbFreeze(nextState));
        }

        function insertCellRecipe(val) {
            if (val === null) {
                return dbFreeze({ __proto__: null, tag: "null" });
            }
            return toValueExprRecipe(val);
        }

        function buildAstAndParams() {
            const params = [];
            const chunks = flattenChain(state.rowChunks);
            let totalRows = 0;
            for (let c = 0; c < chunks.length; c++) {
                totalRows += chunks[c].length;
            }
            const rows = new Array(totalRows);
            let rowOutIdx = 0;
            for (let c = 0; c < chunks.length; c++) {
                const chunk = chunks[c];
                for (let r = 0; r < chunk.length; r++) {
                    const rowRecipes = chunk[r];
                    const compiledRow = new Array(rowRecipes.length);
                    for (let k = 0; k < rowRecipes.length; k++) {
                        compiledRow[k] = compileRecipe(rowRecipes[k], params, 0);
                    }
                    rows[rowOutIdx++] = dbFreeze(compiledRow);
                }
            }

            let onConflictAst;
            if (state.onConflict !== null) {
                const oc = state.onConflict;
                if (oc.mode === "ignore") {
                    onConflictAst = dbFreeze({ __proto__: null, mode: "ignore", target: oc.target });
                } else if (oc.mode === "insertIgnore") {
                    onConflictAst = dbFreeze({ __proto__: null, mode: "insertIgnore" });
                } else if (oc.mode === "update") {
                    const out = {
                        __proto__: null,
                        mode: "update",
                        target: oc.target,
                        columns: oc.columns,
                    };
                    if (oc.setEntries !== undefined) {
                        const setAst = dbCreate(null);
                        for (let i = 0; i < oc.setEntries.length; i++) {
                            const [colName, valRecipe] = oc.setEntries[i];
                            setAst[colName] = compileRecipe(valRecipe, params, 0);
                        }
                        out.set = dbFreeze(setAst);
                    }
                    onConflictAst = dbFreeze(out);
                } else if (oc.mode === "onDuplicateKeyUpdate") {
                    const out = { __proto__: null, mode: "onDuplicateKeyUpdate" };
                    if (oc.columns !== undefined) out.columns = oc.columns;
                    if (oc.setEntries !== undefined) {
                        const setAst = dbCreate(null);
                        for (let i = 0; i < oc.setEntries.length; i++) {
                            const [colName, valRecipe] = oc.setEntries[i];
                            setAst[colName] = compileRecipe(valRecipe, params, 0);
                        }
                        out.set = dbFreeze(setAst);
                    }
                    onConflictAst = dbFreeze(out);
                }
            }

            const returning = compileReturningAst(state.returningNodes, params);
            const ast = {
                __proto__: null,
                kind: "insert",
                table: state.table,
                columns: state.columns,
                rows: dbFreeze(rows),
                returning,
            };
            if (onConflictAst !== undefined) ast.onConflict = onConflictAst;
            return { __proto__: null, ast: dbFreeze(ast), params: dbFreeze(params) };
        }

        const builder = {
            __proto__: null,
            values(rowOrRows) {
                if (opIsProxy(rowOrRows)) {
                    throw new DbError("INVALID_PARAM", "insert row must be a plain object or array");
                }
                const inputRows = dbIsArray(rowOrRows)
                    ? readDenseArray(rowOrRows, "insert rows must be a dense data array")
                    : [rowOrRows];
                if (inputRows.length === 0) {
                    throw new DbError(
                        "DATABASE",
                        "insert values() requires at least one row",
                        "InvalidArgument",
                        "InsertArityMismatch",
                    );
                }
                let columns = state.columns;
                let colSet = state.colSet;
                const chunk = new Array(inputRows.length);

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
                    if (columns.length === 0) {
                        columns = dbFreeze(rowCols);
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
                        compiledRow[c] = insertCellRecipe(rowMap.get(columns[c]));
                    }
                    chunk[r] = dbFreeze(compiledRow);
                }

                return cloneWith({
                    columns,
                    colSet,
                    rowChunks: pushChain(state.rowChunks, dbFreeze(chunk)),
                });
            },
            upsert(conflictTarget, updateColumns) {
                return builder.onConflict(conflictTarget, {
                    action: "update",
                    columns: updateColumns,
                });
            },
            onConflict(conflictTarget, config) {
                const rawTargets = readDenseArray(
                    conflictTarget,
                    "conflictTarget must be an array of column names",
                );
                for (let i = 0; i < rawTargets.length; i++) {
                    if (typeof rawTargets[i] !== "string") {
                        throw new DbError("INVALID_PARAM", "conflictTarget column must be a string");
                    }
                }
                const targetCols = dbFreeze(rawTargets);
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
                            target: targetCols,
                        }),
                    });
                }
                if (action === "update") {
                    let colsOut = dbFreeze([]);
                    if (updateCols !== undefined) {
                        const rawCols = readDenseArray(updateCols, "onConflict columns must be an array");
                        for (let i = 0; i < rawCols.length; i++) {
                            if (typeof rawCols[i] !== "string") {
                                throw new DbError("INVALID_PARAM", "onConflict column must be a string");
                            }
                        }
                        colsOut = dbFreeze(rawCols);
                    }
                    const oc = {
                        __proto__: null,
                        mode: "update",
                        target: targetCols,
                        columns: colsOut,
                    };
                    if (setObj !== undefined) {
                        const setEntries = readOwnDataEntries(
                            setObj,
                            "onConflict.set must be a plain object",
                        );
                        const saved = [];
                        for (let i = 0; i < setEntries.length; i++) {
                            const [colName, val] = setEntries[i];
                            if (val === undefined) continue;
                            saved.push([colName, insertCellRecipe(val)]);
                        }
                        oc.setEntries = dbFreeze(saved);
                    }
                    return cloneWith({ onConflict: dbFreeze(oc) });
                }
                throw new DbError("INVALID_PARAM", "onConflict action must be ignore or update");
            },
            insertIgnore() {
                return cloneWith({
                    onConflict: dbFreeze({ __proto__: null, mode: "insertIgnore" }),
                });
            },
            onDuplicateKeyUpdate(assignments) {
                const oc = { __proto__: null, mode: "onDuplicateKeyUpdate" };
                if (isPlainArray(assignments)) {
                    const cols = readDenseArray(
                        assignments,
                        "onDuplicateKeyUpdate column must be a string",
                    );
                    for (let i = 0; i < cols.length; i++) {
                        if (typeof cols[i] !== "string") {
                            throw new DbError("INVALID_PARAM", "onDuplicateKeyUpdate column must be a string");
                        }
                    }
                    oc.columns = dbFreeze(cols);
                } else {
                    const entries = readOwnDataEntries(
                        assignments,
                        "onDuplicateKeyUpdate assignments must be a plain object or column array",
                    );
                    const saved = [];
                    for (let i = 0; i < entries.length; i++) {
                        const [colName, val] = entries[i];
                        if (val === undefined) continue;
                        saved.push([colName, insertCellRecipe(val)]);
                    }
                    oc.setEntries = dbFreeze(saved);
                }
                return cloneWith({ onConflict: dbFreeze(oc) });
            },
            returning(...args) {
                return cloneWith({
                    returningNodes: dbFreeze(parseReturningNodes(args)),
                });
            },
            returningAll() {
                return cloneWith({
                    returningNodes: dbFreeze([dbFreeze({ __proto__: null, kind: "star" })]),
                });
            },
            options(opts) {
                return cloneWith({ options: mergeOptions(state.options, opts) });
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
        const frozenBuilder = dbFreeze(builder);
        return setBrand(
            frozenBuilder,
            dbFreeze({
                __proto__: null,
                kind: "insert_builder",
                hasReturning: () => state.returningNodes.length > 0,
                toAstParams: buildAstAndParams,
                bind: (nextTarget) => makeInsertBuilder(nextTarget, state),
                getOptions: () => state.options,
            }),
        );
    }

    function initialInsertState(tbl) {
        return dbFreeze({
            __proto__: null,
            table: normalizeTableRef(tbl),
            columns: dbFreeze([]),
            colSet: null,
            rowChunks: null,
            onConflict: null,
            returningNodes: dbFreeze([]),
            options: undefined,
        });
    }

    function makeUpdateBuilder(target, state) {
        function cloneWith(patch) {
            const nextState = {
                __proto__: null,
                table: state.table,
                assignChain: state.assignChain,
                whereChain: state.whereChain,
                unfiltered: state.unfiltered,
                returningNodes: state.returningNodes,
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
            const params = [];
            const assignNodes = flattenChain(state.assignChain);
            const assignments = new Array(assignNodes.length);
            for (let i = 0; i < assignNodes.length; i++) {
                const a = assignNodes[i];
                assignments[i] = dbFreeze({
                    __proto__: null,
                    column: a.column,
                    value: compileRecipe(a.valueRecipe, params, 0),
                });
            }
            const whereAst = buildWhereAst(state.whereChain, params);
            const returning = compileReturningAst(state.returningNodes, params);
            const ast = {
                __proto__: null,
                kind: "update",
                table: state.table,
                assignments: dbFreeze(assignments),
                unfiltered: state.unfiltered,
                returning,
            };
            if (whereAst !== null) ast.where = whereAst;
            return { __proto__: null, ast: dbFreeze(ast), params: dbFreeze(params) };
        }

        function addWhere(mode, args) {
            const pred = resolvePredicateRecipe(args);
            if (pred === null) return builder;
            return cloneWith({
                whereChain: pushChain(state.whereChain, dbFreeze({ __proto__: null, mode, pred })),
            });
        }

        function addSimpleWhere(expr) {
            const pred = getBrand(expr).recipe;
            return cloneWith({
                whereChain: pushChain(
                    state.whereChain,
                    dbFreeze({ __proto__: null, mode: "and", pred }),
                ),
            });
        }

        const builder = {
            __proto__: null,
            set(colOrObj, maybeVal) {
                let chain = state.assignChain;
                if (typeof colOrObj === "string") {
                    if (maybeVal === undefined) {
                        return builder;
                    }
                    const valueRecipe =
                        maybeVal === null
                            ? dbFreeze({ __proto__: null, tag: "null" })
                            : toValueExprRecipe(maybeVal);
                    chain = pushChain(
                        chain,
                        dbFreeze({ __proto__: null, column: colOrObj, valueRecipe }),
                    );
                } else {
                    const entries = readOwnDataEntries(
                        colOrObj,
                        "update set() requires a column name or plain object",
                    );
                    for (let i = 0; i < entries.length; i++) {
                        const [colName, val] = entries[i];
                        if (val === undefined) continue;
                        const valueRecipe =
                            val === null
                                ? dbFreeze({ __proto__: null, tag: "null" })
                                : toValueExprRecipe(val);
                        chain = pushChain(
                            chain,
                            dbFreeze({ __proto__: null, column: colName, valueRecipe }),
                        );
                    }
                }
                return cloneWith({ assignChain: chain });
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
                return cloneWith({
                    returningNodes: dbFreeze(parseReturningNodes(args)),
                });
            },
            returningAll() {
                return cloneWith({
                    returningNodes: dbFreeze([dbFreeze({ __proto__: null, kind: "star" })]),
                });
            },
            options(opts) {
                return cloneWith({ options: mergeOptions(state.options, opts) });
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
        const frozenBuilder = dbFreeze(builder);
        return setBrand(
            frozenBuilder,
            dbFreeze({
                __proto__: null,
                kind: "update_builder",
                hasReturning: () => state.returningNodes.length > 0,
                toAstParams: buildAstAndParams,
                bind: (nextTarget) => makeUpdateBuilder(nextTarget, state),
                getOptions: () => state.options,
            }),
        );
    }

    function initialUpdateState(tbl) {
        return dbFreeze({
            __proto__: null,
            table: normalizeTableRef(tbl),
            assignChain: null,
            whereChain: null,
            unfiltered: false,
            returningNodes: dbFreeze([]),
            options: undefined,
        });
    }

    function makeDeleteBuilder(target, state) {
        function cloneWith(patch) {
            const nextState = {
                __proto__: null,
                table: state.table,
                whereChain: state.whereChain,
                unfiltered: state.unfiltered,
                returningNodes: state.returningNodes,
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
            const params = [];
            const whereAst = buildWhereAst(state.whereChain, params);
            const returning = compileReturningAst(state.returningNodes, params);
            const ast = {
                __proto__: null,
                kind: "delete",
                table: state.table,
                unfiltered: state.unfiltered,
                returning,
            };
            if (whereAst !== null) ast.where = whereAst;
            return { __proto__: null, ast: dbFreeze(ast), params: dbFreeze(params) };
        }

        function addWhere(mode, args) {
            const pred = resolvePredicateRecipe(args);
            if (pred === null) return builder;
            return cloneWith({
                whereChain: pushChain(state.whereChain, dbFreeze({ __proto__: null, mode, pred })),
            });
        }

        function addSimpleWhere(expr) {
            const pred = getBrand(expr).recipe;
            return cloneWith({
                whereChain: pushChain(
                    state.whereChain,
                    dbFreeze({ __proto__: null, mode: "and", pred }),
                ),
            });
        }

        const builder = {
            __proto__: null,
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
                return cloneWith({
                    returningNodes: dbFreeze(parseReturningNodes(args)),
                });
            },
            returningAll() {
                return cloneWith({
                    returningNodes: dbFreeze([dbFreeze({ __proto__: null, kind: "star" })]),
                });
            },
            options(opts) {
                return cloneWith({ options: mergeOptions(state.options, opts) });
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
        const frozenBuilder = dbFreeze(builder);
        return setBrand(
            frozenBuilder,
            dbFreeze({
                __proto__: null,
                kind: "delete_builder",
                hasReturning: () => state.returningNodes.length > 0,
                toAstParams: buildAstAndParams,
                bind: (nextTarget) => makeDeleteBuilder(nextTarget, state),
                getOptions: () => state.options,
            }),
        );
    }

    function initialDeleteState(tbl) {
        return dbFreeze({
            __proto__: null,
            table: normalizeTableRef(tbl),
            whereChain: null,
            unfiltered: false,
            returningNodes: dbFreeze([]),
            options: undefined,
        });
    }

    function makeBoundSqlRunner(target, fragBrand, opts) {
        function compiledAstAndParams() {
            const compiled = compileFragment(fragBrand);
            return {
                __proto__: null,
                ast: dbFreeze({ __proto__: null, kind: "sql_fragment", segments: compiled.segments }),
                params: compiled.params,
            };
        }
        const runner = {
            __proto__: null,
            options(nextOpts) {
                return makeBoundSqlRunner(target, fragBrand, mergeOptions(opts, nextOpts));
            },
            toSql(dialect) {
                const d = resolveDialectForToSql(target, dialect);
                const { ast, params } = compiledAstAndParams();
                return unwrap(opQueryToSql(d, ast, params)).value;
            },
            async execute() {
                target.ensureOpen();
                const { ast, params } = compiledAstAndParams();
                return unwrap(await opQueryExecute(target.id, target.isTx, ast, params, opts)).value;
            },
            async all() {
                target.ensureOpen();
                const { ast, params } = compiledAstAndParams();
                return unwrap(await opQueryAll(target.id, target.isTx, ast, params, opts)).value;
            },
            async first() {
                target.ensureOpen();
                const { ast, params } = compiledAstAndParams();
                return unwrap(await opQueryFirst(target.id, target.isTx, ast, params, opts)).value;
            },
            async one() {
                target.ensureOpen();
                const { ast, params } = compiledAstAndParams();
                return unwrap(await opQueryStrictOne(target.id, target.isTx, ast, params, opts)).value;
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
        function executeBoundBuilder(brand, opts) {
            const bound = brand.bind(target);
            const eff = opts !== undefined ? bound.options(opts) : bound;
            if (brand.kind === "select_builder") return eff.all();
            if (brand.hasReturning()) return eff.all();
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
            return makeBoundSqlRunner(target, getBrand(frag), undefined);
        };

        handleObj.run = async (queryOrFrag, opts) => {
            target.ensureOpen();
            const brand = getBrand(queryOrFrag);
            if (brand !== undefined) {
                if (
                    brand.kind === "select_builder" ||
                    brand.kind === "insert_builder" ||
                    brand.kind === "update_builder" ||
                    brand.kind === "delete_builder"
                ) {
                    return executeBoundBuilder(brand, opts);
                }
                if (brand.kind === "sql_fragment") {
                    return makeBoundSqlRunner(target, brand, normalizeOptions(opts)).all();
                }
            }
            throw new DbError("INVALID_PARAM", "run() requires a query builder or sql fragment");
        };

        handleObj.execute = async (sqlOrQuery, paramsOrOpts, maybeOpts) => {
            target.ensureOpen();
            const brand = getBrand(sqlOrQuery);
            if (brand !== undefined) {
                if (brand.kind === "sql_fragment") {
                    return makeBoundSqlRunner(
                        target,
                        brand,
                        normalizeOptions(paramsOrOpts),
                    ).execute();
                }
                if (
                    brand.kind === "insert_builder" ||
                    brand.kind === "update_builder" ||
                    brand.kind === "delete_builder"
                ) {
                    const bound = brand.bind(target);
                    return (paramsOrOpts !== undefined ? bound.options(paramsOrOpts) : bound).execute();
                }
                if (brand.kind === "select_builder") {
                    throw new DbError("INVALID_PARAM", "execute() cannot be called on a SelectBuilder");
                }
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
            const brand = getBrand(sqlOrQuery);
            if (brand !== undefined) {
                if (brand.kind === "sql_fragment") {
                    return makeBoundSqlRunner(
                        target,
                        brand,
                        normalizeOptions(paramsOrOpts),
                    ).all();
                }
                if (
                    brand.kind === "select_builder" ||
                    brand.kind === "insert_builder" ||
                    brand.kind === "update_builder" ||
                    brand.kind === "delete_builder"
                ) {
                    const bound = brand.bind(target);
                    return (paramsOrOpts !== undefined ? bound.options(paramsOrOpts) : bound).all();
                }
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
            const brand = getBrand(sqlOrQuery);
            if (brand !== undefined) {
                if (brand.kind === "sql_fragment") {
                    const compiled = compileFragment(brand);
                    const ast = dbFreeze({
                        __proto__: null,
                        kind: "sql_fragment",
                        segments: compiled.segments,
                    });
                    return unwrap(
                        await opQueryOneCardinality(
                            target.id,
                            target.isTx,
                            ast,
                            compiled.params,
                            normalizeOptions(paramsOrOpts),
                        ),
                    ).value;
                }
                if (
                    brand.kind === "select_builder" ||
                    brand.kind === "insert_builder" ||
                    brand.kind === "update_builder" ||
                    brand.kind === "delete_builder"
                ) {
                    const sub = brand.toAstParams();
                    const effOpts = mergeOptions(brand.getOptions(), paramsOrOpts);
                    return unwrap(
                        await opQueryOneCardinality(
                            target.id,
                            target.isTx,
                            sub.ast,
                            sub.params,
                            effOpts,
                        ),
                    ).value;
                }
            }
            if (typeof sqlOrQuery !== "string") {
                throw new dbTypeError("sql must be a string, sql fragment, or query builder");
            }
            return unwrap(
                await rawQueryOneOp(target.id, sqlOrQuery, paramsOrOpts, normalizeOptions(maybeOpts)),
            ).value;
        };
    }

    function makeTxDatabase(txId, isClosed, dialect, txState) {
        let activeSavepoint = false;

        function ensureOpen() {
            if (isClosed()) {
                throw new DbError("CLOSED", "database transaction is closed");
            }
            if (txState.poisoned) {
                throw new DbError(
                    "SQL",
                    "transaction is poisoned after a failed savepoint operation",
                );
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
            if (activeSavepoint) {
                throw new DbError(
                    "SQL",
                    "concurrent savepoints on the same transaction handle are not supported",
                );
            }
            activeSavepoint = true;
            let spClosed = false;
            try {
                unwrap(await opTxSavepoint(txId, "enter", name));
                const sp = makeTxDatabase(txId, () => spClosed || isClosed(), dialect, txState);
                let result;
                try {
                    result = await fn(sp);
                } catch (error) {
                    spClosed = true;
                    try {
                        unwrap(await opTxSavepoint(txId, "rollback", name));
                        unwrap(await opTxSavepoint(txId, "release", name));
                    } catch {
                        txState.poisoned = true;
                    }
                    throw error;
                }
                spClosed = true;
                try {
                    unwrap(await opTxSavepoint(txId, "release", name));
                } catch (releaseErr) {
                    txState.poisoned = true;
                    throw releaseErr;
                }
                return result;
            } finally {
                spClosed = true;
                activeSavepoint = false;
            }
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
            __proto__: null,
            savepoint,
            transaction,
            close,
        };
        addHandleBuilderMethods(handle, target, opTxExecute, opTxQuery, opTxQueryOne);
        return attachAsyncDispose(handle, async () => {});
    }

    function makeDatabase(id, dialect) {
        let closed = false;
        let closePromise = null;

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
            const txState = { __proto__: null, poisoned: false };
            const tx = makeTxDatabase(txId, () => txClosed, txDialect, txState);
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
            if (txState.poisoned) {
                try {
                    await opTxRollback(txId);
                } catch {
                    // Preserve poisoned error.
                }
                throw new DbError(
                    "SQL",
                    "transaction is poisoned after a failed savepoint operation",
                );
            }
            unwrap(await opTxCommit(txId));
            return result;
        }

        async function close() {
            if (closePromise !== null) return closePromise;
            closed = true;
            closePromise = (async () => {
                unwrap(await opClose(id));
            })();
            return closePromise;
        }

        const handle = {
            __proto__: null,
            transaction,
            close,
        };
        addHandleBuilderMethods(handle, target, opExecute, opQuery, opQueryOne);
        const frozenHandle = attachAsyncDispose(handle, close);
        if (registerHandle !== null) {
            registerHandle(frozenHandle, { id, isClosed: () => closed });
        }
        return frozenHandle;
    }

    async function open(config) {
        const outcome = unwrap(await opOpen(config));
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
}
