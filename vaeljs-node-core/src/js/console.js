    // Bounded table rendering (NCONS-08/16/17): rows and columns are
    // capped, every cell is routed through the safe inspector (never raw
    // strings), widths use display width, and Map/Set/iterator inputs
    // produce Node's `(iteration index)` layouts. All reads are
    // descriptor-based: getters and proxy traps are never invoked.
    const TABLE_MAX_ROWS = 10000;
    const TABLE_MAX_COLS = 1000;
    // Total-output budgets (Audit H-2): rendered cells and characters
    // are capped per `console.table` call so a wide/deep table can
    // never allocate unbounded memory (rows*cols cells of padded text).
    const TABLE_MAX_CELLS = 100000;
    const TABLE_MAX_CHARS = 4194304;
    const TABLE_MAX_CELL_CHARS = 10000;
    // Bounded index scan for the `properties` argument (R3 Security H1):
    // at most this many leading indices are ever examined, so a sparse
    // `2**32 - 1` length or a 10^7-element duplicate array cannot force
    // an unbounded scan (or fire element getters).
    const TABLE_MAX_PROPERTY_SCAN = TABLE_MAX_COLS * 4;
    const TABLE_HEX_DIGITS = "0123456789ABCDEF";
    // Boot object facade (deps `Object`) prototype identity, captured
    // from the frozen facade rather than any live global lookup.
    const tableObjectPrototype = Object.prototype;
    // C-scanned shape tests (via the boot-captured RegExp test intrinsic)
    // keep wide-table rendering linear in engine time on Lite instead of
    // one bound `charCodeAt` call per character.
    const TABLE_ASCII_RE = /^[\x00-\x7f]*$/;
    const TABLE_NEEDS_ESCAPE_RE = /[\x00-\x1f\x7f-\x9f\u061c\u200e\u200f\u2028\u2029\u202a-\u202e\u2066-\u2069]/;
    const TABLE_SIMPLE_CELL_RE = /^(?:[^"'`\\$\x00-\x1f\x7f-\x9f\u061c\u200e\u200f\u2028\u2029\u202a-\u202e\u2066-\u2069\ud800-\udfff]|\$(?!\{))*$/;

    function tableSpaces(count) {
        if (count <= 0) return "";
        return bootProtos.stringRepeatIntrinsic(" ", count);
    }

    function tableRepeatChar(ch, count) {
        if (count <= 0) return "";
        return bootProtos.stringRepeatIntrinsic(ch, count);
    }

    function tableChargeCell(budget) {
        if (!budget) return;
        budget.cells += 1;
        if (budget.cells > TABLE_MAX_CELLS) budget.stop = true;
    }

    function tableChargeText(budget, text) {
        if (!budget) return text;
        budget.chars += text.length;
        let out = text;
        if (out.length > TABLE_MAX_CELL_CHARS) {
            out = stringSlice(out, 0, TABLE_MAX_CELL_CHARS - 3) + "...";
            budget.truncated = true;
        }
        if (budget.chars > TABLE_MAX_CHARS) budget.stop = true;
        return out;
    }

    function tableBudgetStop(budget) {
        return !!budget && budget.stop;
    }

    function tableIsWideCodePoint(cp) {
        return (cp >= 0x1100 && cp <= 0x115f)
            || (cp >= 0x2329 && cp <= 0x232a)
            || (cp >= 0x2e80 && cp <= 0xa4cf && cp !== 0x303f)
            || (cp >= 0xac00 && cp <= 0xd7a3)
            || (cp >= 0xf900 && cp <= 0xfaff)
            || (cp >= 0xfe10 && cp <= 0xfe19)
            || (cp >= 0xfe30 && cp <= 0xfe6f)
            || (cp >= 0xff00 && cp <= 0xff60)
            || (cp >= 0xffe0 && cp <= 0xffe6)
            || (cp >= 0x1f300 && cp <= 0x1faff)
            || (cp >= 0x1f000 && cp <= 0x1f02f)
            || (cp >= 0x20000 && cp <= 0x2fffd)
            || (cp >= 0x30000 && cp <= 0x3fffd);
    }

    function tableIsZeroWidthCodePoint(cp) {
        return (cp >= 0x0300 && cp <= 0x036f)
            || (cp >= 0x0483 && cp <= 0x0489)
            || (cp >= 0x0591 && cp <= 0x05bd)
            || cp === 0x200b || cp === 0x200d || (cp >= 0xfe00 && cp <= 0xfe0f)
            || (cp >= 0xfe20 && cp <= 0xfe2f);
    }

    function tableDisplayWidth(str) {
        if (bootProtos.regExpTest(TABLE_ASCII_RE, str)) return str.length;
        let width = 0;
        for (let i = 0; i < str.length;) {
            const cp = bootStringCharCodeAt(str, i);
            if (cp >= 0xd800 && cp <= 0xdbff && i + 1 < str.length) {
                const next = bootStringCharCodeAt(str, i + 1);
                if (next >= 0xdc00 && next <= 0xdfff) {
                    const joined = ((cp - 0xd800) << 10) + (next - 0xdc00) + 0x10000;
                    width += tableIsWideCodePoint(joined) ? 2 : 1;
                    i += 2;
                    continue;
                }
            }
            if (!tableIsZeroWidthCodePoint(cp)) width += tableIsWideCodePoint(cp) ? 2 : 1;
            i += 1;
        }
        return width;
    }

    function padCell(str, width) {
        const displayLen = tableDisplayWidth(str);
        return displayLen >= width ? str : str + tableSpaces(width - displayLen);
    }

    function isTableProxy(value) {
        try {
            return typeof host.utilIsProxy === "function" && Boolean(host.utilIsProxy(value));
        } catch {
            return false;
        }
    }

    function readOwnData(obj, key) {
        if (obj === null || (typeof obj !== "object" && typeof obj !== "function")) return undefined;
        if (isTableProxy(obj)) return undefined;
        let desc;
        try {
            desc = getOwnPropertyDescriptor(obj, key);
        } catch {
            return undefined;
        }
        if (desc === undefined || !hasOwn(desc, "value")) return undefined;
        return desc.value;
    }

    // Same descriptor read for a row already proven non-proxy by the
    // caller: avoids a host brand call per cell on wide tables.
    function readOwnDataKnownNonProxy(obj, key) {
        let desc;
        try {
            desc = getOwnPropertyDescriptor(obj, key);
        } catch {
            return undefined;
        }
        if (desc === undefined || !hasOwn(desc, "value")) return undefined;
        return desc.value;
    }

    function ownDataKeys(obj, maxKeys) {
        if (isTableProxy(obj)) return [];
        const cap = maxKeys === undefined ? Infinity : maxKeys;
        let keys;
        try {
            keys = objectKeys(obj);
        } catch {
            return [];
        }
        const out = [];
        for (let i = 0; i < keys.length && out.length < cap; i++) {
            const key = keys[i];
            let desc;
            try {
                desc = getOwnPropertyDescriptor(obj, key);
            } catch {
                continue;
            }
            if (desc !== undefined && hasOwn(desc, "value")) bootProtos.arrayPushIntrinsic(out, key);
        }
        return out;
    }

    function tableHexEscape(code) {
        if (code < 0x100) {
            return "\\x" + stringSlice(TABLE_HEX_DIGITS, (code >> 4) & 15, ((code >> 4) & 15) + 1)
                + stringSlice(TABLE_HEX_DIGITS, code & 15, (code & 15) + 1);
        }
        return "\\u"
            + stringSlice(TABLE_HEX_DIGITS, (code >> 12) & 15, ((code >> 12) & 15) + 1)
            + stringSlice(TABLE_HEX_DIGITS, (code >> 8) & 15, ((code >> 8) & 15) + 1)
            + stringSlice(TABLE_HEX_DIGITS, (code >> 4) & 15, ((code >> 4) & 15) + 1)
            + stringSlice(TABLE_HEX_DIGITS, code & 15, (code & 15) + 1);
    }

    function tableNeedsEscape(code) {
        return code < 0x20 || code === 0x7f || (code >= 0x80 && code <= 0x9f)
            || code === 0x2028 || code === 0x2029
            || code === 0x061c || code === 0x200e || code === 0x200f
            || (code >= 0x202a && code <= 0x202e)
            || (code >= 0x2066 && code <= 0x2069);
    }

    function escapeTableControls(text) {
        const input = stringCoerce(text);
        if (!bootProtos.regExpTest(TABLE_NEEDS_ESCAPE_RE, input)) return input;
        const parts = [];
        let segStart = 0;
        for (let i = 0; i < input.length; i++) {
            const code = bootStringCharCodeAt(input, i);
            if (tableNeedsEscape(code)) {
                if (i > segStart) bootProtos.arrayPushIntrinsic(parts, stringSlice(input, segStart, i));
                bootProtos.arrayPushIntrinsic(parts, tableHexEscape(code));
                segStart = i + 1;
            }
        }
        if (segStart < input.length) bootProtos.arrayPushIntrinsic(parts, stringSlice(input, segStart));
        if (parts.length === 0) return "";
        if (parts.length === 1) return parts[0];
        return bootProtos.arrayJoinIntrinsic(parts, "");
    }

    function formatTableCell(value, budget) {
        if (value === undefined) {
            tableChargeCell(budget);
            return "";
        }
        // Primitive fast paths: exact `inspect` renderings without the
        // full inspector machinery per cell (Lite tables stay linear).
        if (value === null) {
            tableChargeCell(budget);
            return tableChargeText(budget, "null");
        }
        const valueType = typeof value;
        if (valueType === "number") {
            tableChargeCell(budget);
            const numText = (value === 0 && 1 / value === -Infinity) ? "-0" : stringCoerce(value);
            return tableChargeText(budget, numText);
        }
        if (valueType === "boolean") {
            tableChargeCell(budget);
            return tableChargeText(budget, value ? "true" : "false");
        }
        if (valueType === "bigint") {
            tableChargeCell(budget);
            return tableChargeText(budget, stringCoerce(value) + "n");
        }
        if (valueType === "string" && value.length <= TABLE_MAX_CELL_CHARS) {
            if (bootProtos.regExpTest(TABLE_SIMPLE_CELL_RE, value)) {
                tableChargeCell(budget);
                return tableChargeText(budget, "'" + value + "'");
            }
        }
        let rendered = "";
        try {
            rendered = inspectFn(value, {
                depth: 1,
                breakLength: Infinity,
                colors: false,
                customInspect: false,
                getters: false,
                // Explicit caps (R3 Security H1): a tampered
                // `inspect.defaultOptions.maxStringLength = Infinity`
                // can never bypass the table budgets.
                maxStringLength: TABLE_MAX_CELL_CHARS,
                maxArrayLength: 100,
            });
        } catch {
            rendered = "";
        }
        tableChargeCell(budget);
        return tableChargeText(budget, escapeTableControls(rendered));
    }

    // Empty-row and non-tabular fallbacks must not run custom inspect hooks, and
    // must not write the raw C0/C1/DEL/ESC bytes those hooks (or RegExp sources)
    // would otherwise return.
    function inspectTableFallback(value) {
        let rendered = "";
        try {
            rendered = inspectFn(value, {
                depth: 1,
                breakLength: Infinity,
                colors: false,
                customInspect: false,
                getters: false,
                maxStringLength: TABLE_MAX_CELL_CHARS,
                maxArrayLength: 100,
            });
        } catch {
            rendered = "";
        }
        let escaped = escapeTableControls(rendered);
        if (escaped.length > TABLE_MAX_CHARS) escaped = stringSlice(escaped, 0, TABLE_MAX_CHARS);
        return escaped;
    }

    function escapeTableHeader(text) {
        const rendered = inspectFn(stringCoerce(text), {
            depth: 0,
            breakLength: Infinity,
            colors: false,
            customInspect: false,
            getters: false,
            maxStringLength: TABLE_MAX_CELL_CHARS,
            maxArrayLength: 100,
        });
        if (
            rendered.length >= 2 &&
            bootStringCharCodeAt(rendered, 0) === 39 &&
            bootStringCharCodeAt(rendered, rendered.length - 1) === 39
        ) {
            return stringSlice(rendered, 1, -1);
        }
        if (
            rendered.length >= 2 &&
            bootStringCharCodeAt(rendered, 0) === 34 &&
            bootStringCharCodeAt(rendered, rendered.length - 1) === 34
        ) {
            return stringSlice(rendered, 1, -1);
        }
        return rendered;
    }

    function renderConsoleTableLines(cols, rows, budget) {
        let truncated = !!(budget && (budget.stop || budget.truncated));
        const limitedCols = bootProtos.arraySliceIntrinsic(cols, 0);
        let limitedRows = rows;
        if (limitedCols.length > 0) {
            const maxRowsByCells = mathFloor(TABLE_MAX_CELLS / limitedCols.length);
            if (limitedRows.length > maxRowsByCells) {
                limitedRows = bootProtos.arraySliceIntrinsic(limitedRows, 0, maxRowsByCells);
                truncated = true;
            }
        }
        const widths = [];
        for (let c = 0; c < limitedCols.length; c++) bootProtos.arrayPushIntrinsic(widths, tableDisplayWidth(limitedCols[c]));
        for (let r = 0; r < limitedRows.length; r++) {
            for (let c = 0; c < limitedCols.length; c++) {
                const cellText = limitedRows[r][c];
                const w = cellText === undefined ? 0 : tableDisplayWidth(cellText);
                if (w > widths[c]) widths[c] = w;
            }
        }
        let sumWidths = 0;
        for (let c = 0; c < widths.length; c++) sumWidths += widths[c];
        const estimateChars = () => {
            const perLine = sumWidths + 4 * limitedCols.length + 4;
            return perLine * (limitedRows.length + 4) + (truncated ? perLine : 0);
        };
        while (limitedRows.length > 0 && estimateChars() > TABLE_MAX_CHARS) {
            limitedRows.length -= 1;
            truncated = true;
        }
        while (limitedCols.length > 1 && estimateChars() > TABLE_MAX_CHARS) {
            sumWidths -= widths[widths.length - 1];
            widths.length -= 1;
            limitedCols.length -= 1;
            truncated = true;
        }
        const border = (left, mid, right) => {
            let out = left;
            for (let c = 0; c < widths.length; c++) {
                if (c > 0) out += mid;
                out += tableRepeatChar("\u2500", widths[c] + 2);
            }
            return out + right;
        };
        const formatRow = (cells) => {
            let out = "\u2502 ";
            for (let c = 0; c < limitedCols.length; c++) {
                if (c > 0) out += " \u2502 ";
                out += padCell(cells[c] === undefined ? "" : cells[c], widths[c]);
            }
            return out + " \u2502";
        };
        const lines = [
            border("\u250c", "\u252c", "\u2510"),
            formatRow(limitedCols),
            border("\u251c", "\u253c", "\u2524"),
        ];
        for (let r = 0; r < limitedRows.length; r++) bootProtos.arrayPushIntrinsic(lines, formatRow(limitedRows[r]));
        if (truncated) {
            const marker = [];
            for (let c = 0; c < limitedCols.length; c++) bootProtos.arrayPushIntrinsic(marker, c === 0 ? "..." : "");
            bootProtos.arrayPushIntrinsic(lines, formatRow(marker));
        }
        bootProtos.arrayPushIntrinsic(lines, border("\u2514", "\u2534", "\u2518"));
        return bootProtos.arrayJoinIntrinsic(lines, "\n");
    }

    function isConsoleMapValue(value) {
        try {
            bootProtos.mapSizeGet(value);
            return true;
        } catch {
            return false;
        }
    }

    function isConsoleSetValue(value) {
        try {
            bootProtos.setSizeGet(value);
            return true;
        } catch {
            return false;
        }
    }

    // A Map-iterator item is an entries pair only when it is a non-proxy
    // array whose own data `length` is exactly 2 with own data entries
    // at `"0"`/`"1"` (R3 Security M4). Proxy/revoked-proxy keys and
    // getter-backed pairs stay Values items: no traps, no getters, and
    // no `Array.isArray` TypeError from a revoked proxy.
    function tableEntryPair(item) {
        if (item === null || typeof item !== "object") return null;
        if (isTableProxy(item)) return null;
        if (!arrayIsArray(item)) return null;
        let lenDesc;
        let zeroDesc;
        let oneDesc;
        try {
            lenDesc = getOwnPropertyDescriptor(item, "length");
            zeroDesc = getOwnPropertyDescriptor(item, "0");
            oneDesc = getOwnPropertyDescriptor(item, "1");
        } catch {
            return null;
        }
        if (lenDesc === undefined || !hasOwn(lenDesc, "value") || lenDesc.value !== 2) return null;
        if (zeroDesc === undefined || !hasOwn(zeroDesc, "value")) return null;
        if (oneDesc === undefined || !hasOwn(oneDesc, "value")) return null;
        return [zeroDesc.value, oneDesc.value];
    }

    function formatConsoleTable(tabularData, properties) {
        if (tabularData === null || typeof tabularData !== "object" || isTableProxy(tabularData)) {
            return inspectTableFallback(tabularData);
        }
        const budget = { cells: 0, chars: 0, stop: false, truncated: false };

        // Map tables: `(iteration index) | Key | Values`.
        if (isConsoleMapValue(tabularData)) {
            const cols = ["(iteration index)", "Key", "Values"];
            for (let c = 0; c < cols.length; c++) {
                tableChargeCell(budget);
                cols[c] = tableChargeText(budget, escapeTableControls(escapeTableHeader(cols[c])));
            }
            const rows = [];
            const iter = bootProtos.mapEntriesIntrinsic(tabularData);
            let index = 0;
            for (;;) {
                if (index >= TABLE_MAX_ROWS || tableBudgetStop(budget)) {
                    if (tableBudgetStop(budget)) budget.truncated = true;
                    break;
                }
                const step = bootProtos.mapIterProtoNext(iter);
                if (step.done) break;
                tableChargeCell(budget);
                bootProtos.arrayPushIntrinsic(rows, [
                    tableChargeText(budget, escapeTableControls(escapeTableHeader(stringCoerce(index)))),
                    formatTableCell(step.value[0], budget),
                    formatTableCell(step.value[1], budget),
                ]);
                index += 1;
            }
            return renderConsoleTableLines(cols, rows, budget);
        }

        // Set tables: `(iteration index) | Values`.
        if (isConsoleSetValue(tabularData)) {
            const cols = ["(iteration index)", "Values"];
            for (let c = 0; c < cols.length; c++) {
                tableChargeCell(budget);
                cols[c] = tableChargeText(budget, escapeTableControls(escapeTableHeader(cols[c])));
            }
            const rows = [];
            const iter = bootProtos.setValuesIntrinsic(tabularData);
            let index = 0;
            for (;;) {
                if (index >= TABLE_MAX_ROWS || tableBudgetStop(budget)) {
                    if (tableBudgetStop(budget)) budget.truncated = true;
                    break;
                }
                const step = bootProtos.setIterProtoNext(iter);
                if (step.done) break;
                tableChargeCell(budget);
                bootProtos.arrayPushIntrinsic(rows, [
                    tableChargeText(budget, escapeTableControls(escapeTableHeader(stringCoerce(index)))),
                    formatTableCell(step.value, budget),
                ]);
                index += 1;
            }
            return renderConsoleTableLines(cols, rows, budget);
        }

        // Map/Set iterators.
        let iteratorKind = null;
        try {
            if (typeof host.utilIsMapIterator === "function" && host.utilIsMapIterator(tabularData)) iteratorKind = "map";
            else if (typeof host.utilIsSetIterator === "function" && host.utilIsSetIterator(tabularData)) iteratorKind = "set";
        } catch {
            iteratorKind = null;
        }
        if (iteratorKind !== null) {
            const items = [];
            const nextFn = iteratorKind === "map" ? bootProtos.mapIterProtoNext : bootProtos.setIterProtoNext;
            for (;;) {
                if (items.length >= TABLE_MAX_ROWS) break;
                const step = nextFn(tabularData);
                if (step.done) break;
                bootProtos.arrayPushIntrinsic(items, step.value);
            }
            // Entries iterators yield [k, v] pairs; keys/values
            // iterators may coincidentally yield 2-element arrays. Only
            // treat the iterator as entries when EVERY item is a
            // 2-element array (a `Map.keys()` whose keys include a
            // non-pair such as `[1,2]` and `null` stays a Values table).
            const itemPairs = [];
            for (let i = 0; i < items.length; i++) bootProtos.arrayPushIntrinsic(itemPairs, tableEntryPair(items[i]));
            let withKey = false;
            if (iteratorKind === "map") {
                if (items.length === 0) {
                    withKey = true;
                } else {
                    withKey = true;
                    for (let i = 0; i < items.length; i++) {
                        if (itemPairs[i] === null) {
                            withKey = false;
                            break;
                        }
                    }
                }
            }
            const cols = withKey ? ["(iteration index)", "Key", "Values"] : ["(iteration index)", "Values"];
            for (let c = 0; c < cols.length; c++) {
                tableChargeCell(budget);
                cols[c] = tableChargeText(budget, escapeTableControls(escapeTableHeader(cols[c])));
            }
            const rows = [];
            for (let i = 0; i < items.length; i++) {
                if (tableBudgetStop(budget)) { budget.truncated = true; break; }
                tableChargeCell(budget);
                if (withKey) {
                    bootProtos.arrayPushIntrinsic(rows, [
                        tableChargeText(budget, escapeTableControls(escapeTableHeader(stringCoerce(i)))),
                        formatTableCell(itemPairs[i][0], budget),
                        formatTableCell(itemPairs[i][1], budget),
                    ]);
                } else {
                    bootProtos.arrayPushIntrinsic(rows, [
                        tableChargeText(budget, escapeTableControls(escapeTableHeader(stringCoerce(i)))),
                        formatTableCell(items[i], budget),
                    ]);
                }
            }
            return renderConsoleTableLines(cols, rows, budget);
        }

        // Arrays and objects keyed by their own enumerable data keys
        // (`Object.keys` semantics: holes are skipped, extra array
        // properties become rows).
        const entries = [];
        const entryKeys = ownDataKeys(tabularData, TABLE_MAX_ROWS);
        for (let i = 0; i < entryKeys.length && entries.length < TABLE_MAX_ROWS; i++) {
            bootProtos.arrayPushIntrinsic(entries, [entryKeys[i], readOwnData(tabularData, entryKeys[i])]);
        }

        let requestedCols = null;
        if (!isTableProxy(properties) && arrayIsArray(properties)) {
            // Bounded own-data index scan (R3 Security H1): present
            // indices only, read via descriptors, at most
            // TABLE_MAX_PROPERTY_SCAN probes regardless of `length`.
            requestedCols = [];
            const seenRequested = new makeSet();
            let propertiesLength = 0;
            const lenDesc = (() => {
                try {
                    return getOwnPropertyDescriptor(properties, "length");
                } catch {
                    return undefined;
                }
            })();
            if (lenDesc !== undefined && hasOwn(lenDesc, "value")
                && typeof lenDesc.value === "number" && lenDesc.value >= 0) {
                propertiesLength = lenDesc.value;
            }
            const scanLimit = propertiesLength < TABLE_MAX_PROPERTY_SCAN ? propertiesLength : TABLE_MAX_PROPERTY_SCAN;
            for (let i = 0; i < scanLimit && requestedCols.length < TABLE_MAX_COLS; i++) {
                let desc;
                try {
                    desc = getOwnPropertyDescriptor(properties, stringCoerce(i));
                } catch {
                    continue;
                }
                if (desc === undefined || !hasOwn(desc, "value")) continue;
                const colName = stringCoerce(desc.value);
                if (bootProtos.setHasIntrinsic(seenRequested, colName)) continue;
                bootProtos.setAddIntrinsic(seenRequested, colName);
                bootProtos.arrayPushIntrinsic(requestedCols, colName);
            }
        }

        if (entries.length === 0) {
            // Plain empty arrays/objects render a header-only table (Node
            // parity); other objects with no data entries (RegExp, Date,
            // class instances) fall back to safe inspection, never raw.
            let plainContainer = arrayIsArray(tabularData);
            if (!plainContainer) {
                let proto = null;
                try { proto = getPrototypeOf(tabularData); } catch { proto = null; }
                plainContainer = proto === null || proto === tableObjectPrototype;
            }
            if (!plainContainer) return inspectTableFallback(tabularData);
            const cols = [escapeTableControls(escapeTableHeader("(index)"))];
            tableChargeCell(budget);
            tableChargeText(budget, cols[0]);
            if (requestedCols !== null) {
                for (let i = 0; i < requestedCols.length; i++) {
                    tableChargeCell(budget);
                    bootProtos.arrayPushIntrinsic(cols, tableChargeText(budget, escapeTableControls(escapeTableHeader(requestedCols[i]))));
                    if (tableBudgetStop(budget)) { budget.truncated = true; break; }
                }
            }
            return renderConsoleTableLines(cols, [], budget);
        }

        let hasValuesCol = false;
        const discoveredCols = [];
        if (requestedCols === null) {
            const seenCols = new makeSet();
            let colsFull = false;
            for (let i = 0; i < entries.length; i++) {
                const row = entries[i][1];
                if (row !== null && typeof row === "object" && !isTableProxy(row)) {
                    if (colsFull) continue;
                    const rowKeys = ownDataKeys(row, TABLE_MAX_COLS);
                    for (let j = 0; j < rowKeys.length; j++) {
                        if (bootProtos.setHasIntrinsic(seenCols, rowKeys[j])) continue;
                        if (discoveredCols.length >= TABLE_MAX_COLS) {
                            // Stop discovering (and stop growing the
                            // seen set) once capped; later rows are
                            // still scanned above for `hasValuesCol`.
                            colsFull = true;
                            break;
                        }
                        bootProtos.setAddIntrinsic(seenCols, rowKeys[j]);
                        bootProtos.arrayPushIntrinsic(discoveredCols, rowKeys[j]);
                    }
                } else {
                    hasValuesCol = true;
                }
            }
        }

        const activeCols = requestedCols !== null ? requestedCols : discoveredCols;
        // Build `cols` incrementally (R4 Security H1): a header is pushed
        // only after it has been escaped and budget-charged, and the loop
        // stops (with `budget.truncated` set) as soon as the budget trips.
        // No raw/unescaped/untruncated header can therefore remain in
        // `cols` past the stop point and reach `renderConsoleTableLines`.
        const cols = [];
        tableChargeCell(budget);
        bootProtos.arrayPushIntrinsic(cols, tableChargeText(budget, escapeTableControls(escapeTableHeader("(index)"))));
        if (tableBudgetStop(budget)) {
            budget.truncated = true;
        } else {
            let headersStopped = false;
            for (let i = 0; i < activeCols.length; i++) {
                tableChargeCell(budget);
                bootProtos.arrayPushIntrinsic(cols, tableChargeText(budget, escapeTableControls(escapeTableHeader(activeCols[i]))));
                if (tableBudgetStop(budget)) { budget.truncated = true; headersStopped = true; break; }
            }
            if (!headersStopped && hasValuesCol) {
                tableChargeCell(budget);
                bootProtos.arrayPushIntrinsic(cols, tableChargeText(budget, escapeTableControls(escapeTableHeader("Values"))));
                if (tableBudgetStop(budget)) budget.truncated = true;
            }
        }

        const rows = [];
        for (let i = 0; i < entries.length; i++) {
            if (tableBudgetStop(budget)) { budget.truncated = true; break; }
            const idx = entries[i][0];
            const val = entries[i][1];
            tableChargeCell(budget);
            const rowCells = [tableChargeText(budget, escapeTableControls(escapeTableHeader(idx)))];
            const rowIsObject = val !== null && typeof val === "object" && !isTableProxy(val);
            for (let c = 0; c < activeCols.length; c++) {
                if (rowIsObject) {
                    bootProtos.arrayPushIntrinsic(rowCells, formatTableCell(readOwnDataKnownNonProxy(val, activeCols[c]), budget));
                } else {
                    tableChargeCell(budget);
                    bootProtos.arrayPushIntrinsic(rowCells, "");
                }
                if (tableBudgetStop(budget)) break;
            }
            if (hasValuesCol && !tableBudgetStop(budget)) {
                tableChargeCell(budget);
                bootProtos.arrayPushIntrinsic(rowCells, rowIsObject ? "" : formatTableCell(val, budget));
            } else if (hasValuesCol) {
                bootProtos.arrayPushIntrinsic(rowCells, "");
            }
            bootProtos.arrayPushIntrinsic(rows, rowCells);
            if (tableBudgetStop(budget)) { budget.truncated = true; break; }
        }
        return renderConsoleTableLines(cols, rows, budget);
    }

    function consoleFindDescriptor(obj, key) {
        let cur = obj;
        let guard = 0;
        while (cur !== null && (typeof cur === "object" || typeof cur === "function") && guard++ < 64) {
            if (isTableProxy(cur)) return undefined;
            let desc;
            try {
                desc = getOwnPropertyDescriptor(cur, key);
            } catch {
                return undefined;
            }
            if (desc !== undefined) return desc;
            try {
                cur = getPrototypeOf(cur);
            } catch {
                return undefined;
            }
        }
        return undefined;
    }

    function consoleReceivedText(value) {
        if (typeof value === "string") return "'" + value + "'";
        if (value === null || value === undefined || typeof value === "number" || typeof value === "boolean" || typeof value === "bigint") {
            return stringCoerce(value);
        }
        return typeof value;
    }


    // Defines an own data property through a null-prototype descriptor so an
    // inherited `Object.prototype` setter cannot intercept the write.
    function defineOwnData(target, key, value, enumerable) {
        const desc = objectCreate(null);
        desc.value = value;
        desc.writable = true;
        desc.enumerable = enumerable;
        desc.configurable = true;
        objectDefineProperty(target, key, desc);
    }

    function isVaelConsoleMethod(name) {
        return name === "log" || name === "info" || name === "warn" || name === "error" || name === "debug";
    }

    const CONSOLE_MAX_LABELS = 4096;
    const CONSOLE_MAX_GROUP_DEPTH = 1000;
    const CONSOLE_MAX_GROUP_INDENT_CHARS = 10000;
    const consoleNumberToFixed = bootProtos.numberToFixedIntrinsic;

    function consoleLabelKey(label) {
        if (typeof label === "symbol") {
            throw new makeTypeError("Cannot convert a Symbol value to a string");
        }
        return stringCoerce(label);
    }

    function emitConsoleWarning(message) {
        try {
            const proc = typeof processMod !== "undefined" ? processMod : null;
            if (proc !== null && proc !== undefined && typeof proc.emitWarning === "function") {
                proc.emitWarning(message);
                return;
            }
        } catch {
            // Fall through to a stderr write via the caller-visible warn path.
        }
        try {
            processMod.stderr.write("Warning: " + message + "\n");
        } catch {
            // Diagnostics must never break logging.
        }
    }

    function copyConsoleOwnData(target, source) {
        if (source === null || (typeof source !== "object" && typeof source !== "function")) return target;
        if (isTableProxy(source)) return target;
        let keys;
        try {
            keys = objectKeys(source);
        } catch {
            return target;
        }
        for (let i = 0; i < keys.length; i++) {
            const key = keys[i];
            let desc;
            try {
                desc = getOwnPropertyDescriptor(source, key);
            } catch {
                continue;
            }
            if (desc !== undefined && hasOwn(desc, "value")) {
                try {
                    defineOwnData(target, key, desc.value, true);
                } catch {
                    // Read-only targets keep earlier values.
                }
            }
        }
        return target;
    }

    function consoleStreamHasDataMethod(stream, name) {
        const desc = consoleFindDescriptor(stream, name);
        return desc !== undefined && hasOwn(desc, "value") && typeof desc.value === "function";
    }

    function callConsoleStreamWrite(stream, args) {
        const desc = consoleFindDescriptor(stream, "write");
        if (desc !== undefined && hasOwn(desc, "value") && typeof desc.value === "function") {
            return reflectApplyIntrinsic(desc.value, stream, args);
        }
        if (desc !== undefined && typeof desc.get === "function") {
            const writeFn = reflectApplyIntrinsic(desc.get, stream, []);
            if (typeof writeFn === "function") return reflectApplyIntrinsic(writeFn, stream, args);
        }
        // No descriptor found in the chain (plain object streams whose
        // `write` was installed as a prototype accessor elsewhere):
        // fall back to a direct read, matching historical behaviour.
        return reflectApplyIntrinsic(stream.write, stream, args);
    }

    function resolveConsoleColorMode(colorMode, stream) {
        if (colorMode === true) return true;
        if (colorMode === false) return false;
        if (colorMode === "auto") {
            try {
                if (typeof ttyHasColors === "function") return !!ttyHasColors(stream);
            } catch {
                // Fall through to the isTTY probe below.
            }
            const desc = consoleFindDescriptor(stream, "isTTY");
            if (desc !== undefined && hasOwn(desc, "value")) return desc.value === true;
            try {
                return stream.isTTY === true;
            } catch {
                return false;
            }
        }
        return false;
    }

    function formatConsoleTime(elapsedMs) {
        if (elapsedMs < 1000) return consoleNumberToFixed(elapsedMs, 3) + "ms";
        if (elapsedMs < 60000) return consoleNumberToFixed(elapsedMs / 1000, 3) + "s";
        const pad2 = (text) => (text.length < 2 ? "0" + text : text);
        if (elapsedMs < 3600000) {
            const minutes = mathFloor(elapsedMs / 60000);
            const secondsText = consoleNumberToFixed((elapsedMs - minutes * 60000) / 1000, 3);
            return stringCoerce(minutes) + ":" + pad2(secondsText);
        }
        const hours = mathFloor(elapsedMs / 3600000);
        const minutes = mathFloor((elapsedMs - hours * 3600000) / 60000);
        const secondsText = consoleNumberToFixed((elapsedMs - hours * 3600000 - minutes * 60000) / 1000, 3);
        return stringCoerce(hours) + ":" + pad2(stringCoerce(minutes)) + ":" + pad2(secondsText);
    }

    // diagnostics_channel publishing (NCONS-25), resolved lazily and
    // cached once per channel name. Any failure is silent: publishing
    // must never break logging.
    let consoleChannelCache = null;
    function getConsoleChannel(name) {
        if (consoleChannelCache !== null && hasOwn(consoleChannelCache, name)) {
            return consoleChannelCache[name];
        }
        let mod = null;
        try {
            if (typeof diagnosticsChannelMod !== "undefined" && diagnosticsChannelMod !== null
                && typeof diagnosticsChannelMod.channel === "function") {
                mod = diagnosticsChannelMod;
            } else if (typeof deps !== "undefined" && deps !== null && typeof deps._getBuiltin === "function") {
                mod = deps._getBuiltin("node:diagnostics_channel");
            }
        } catch {
            mod = null;
        }
        let channel = null;
        if (mod !== null && mod !== undefined && typeof mod.channel === "function") {
            try {
                channel = mod.channel(name);
            } catch {
                channel = null;
            }
        }
        if (consoleChannelCache === null) consoleChannelCache = objectCreate(null);
        try {
            defineOwnData(consoleChannelCache, name, channel, true);
        } catch {
            // Cache is best-effort.
        }
        return channel;
    }

    function publishConsoleChannel(kind, args) {
        try {
            const channel = getConsoleChannel("console." + kind);
            if (channel !== null && channel !== undefined && channel.hasSubscribers) {
                const copy = [];
                for (let i = 0; i < args.length; i++) bootProtos.arrayPushIntrinsic(copy, args[i]);
                channel.publish(copy);
            }
        } catch {
            // Subscriber failures are isolated from the log write path in
            // diagnostics_channel itself; this guard covers resolution.
        }
    }

    // Stream detection that never reads an inherited `write` from
    // `Object.prototype` (R3 Security M3): a planted
    // `Object.prototype.write` must not turn an options object into a
    // supposed stream (hijacking this constructor and the lazy default
    // console). Walks descriptors only, stopping before
    // `tableObjectPrototype`.
    function consoleObjectHasStreamWrite(obj) {
        let cur = obj;
        let guard = 0;
        while (cur !== null && cur !== tableObjectPrototype && guard++ < 64) {
            let desc;
            try {
                desc = getOwnPropertyDescriptor(cur, "write");
            } catch {
                return false;
            }
            if (desc !== undefined) {
                if (hasOwn(desc, "value")) return typeof desc.value === "function";
                return typeof desc.get === "function";
            }
            try {
                cur = getPrototypeOf(cur);
            } catch {
                return false;
            }
        }
        return false;
    }

    function consoleIsOptionsArgument(value) {
        if (!value || typeof value !== "object") return false;
        if (hasOwn(value, "stdout") || hasOwn(value, "stderr")
            || hasOwn(value, "ignoreErrors") || hasOwn(value, "groupIndentation")
            || hasOwn(value, "inspectOptions") || hasOwn(value, "colorMode")) {
            return true;
        }
        return !consoleObjectHasStreamWrite(value);
    }

    class Console {
        constructor(stdoutOrOpts, stderr, ignoreErrors) {
            let out;
            let err;
            let ignoreErr = true;
            let groupIndent = 2;
            let inspectOpts = objectCreate(null);
            let stderrInspectOpts = null;
            let colorMode;

            if (consoleIsOptionsArgument(stdoutOrOpts)) {
                // Options-object form. Presence (not truthiness) decides
                // defaults so explicit `null` values fail validation the
                // way Node's does (NCONS-24).
                out = ownOpt(stdoutOrOpts, "stdout");
                const errField = ownOpt(stdoutOrOpts, "stderr");
                err = errField === undefined ? out : errField;
                if (ownOpt(stdoutOrOpts, "ignoreErrors") !== undefined) {
                    ignoreErr = Boolean(ownOpt(stdoutOrOpts, "ignoreErrors"));
                }
                const gi = ownOpt(stdoutOrOpts, "groupIndentation");
                if (gi !== undefined) {
                    if (typeof gi !== "number" || !numberIsInteger(gi) || gi < 0 || gi > 1000) {
                        throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "groupIndentation must be an integer in 0..=1000");
                    }
                    groupIndent = gi;
                }
                const io = ownOpt(stdoutOrOpts, "inspectOptions");
                if (io !== undefined) {
                    if (io === null || typeof io !== "object" || arrayIsArray(io)) {
                        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                            `The "options.inspectOptions" property must be of type object.${formatArgTypeReceived(io)}`);
                    }
                    if (isConsoleMapValue(io)) {
                        const forOut = bootProtos.mapGetIntrinsic(io, out);
                        copyConsoleOwnData(inspectOpts, forOut);
                        stderrInspectOpts = objectCreate(null);
                        copyConsoleOwnData(stderrInspectOpts, bootProtos.mapGetIntrinsic(io, err));
                    } else {
                        copyConsoleOwnData(inspectOpts, io);
                    }
                }
                const cm = ownOpt(stdoutOrOpts, "colorMode");
                if (cm !== undefined) {
                    if (cm !== "auto" && cm !== true && cm !== false) {
                        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE",
                            `The argument 'colorMode' must be one of: 'auto', true, false. Received ${consoleReceivedText(cm)}`);
                    }
                    const ioIsMap = io !== undefined && io !== null && typeof io === "object" && isConsoleMapValue(io);
                    if (!ioIsMap && io !== undefined && io !== null && typeof io === "object" && hasOwn(io, "colors")) {
                        throw makeNodeError(makeTypeError, "ERR_INCOMPATIBLE_OPTION_PAIR",
                            'Option "options.inspectOptions.color" cannot be used in combination with option "colorMode"');
                    }
                    colorMode = cm;
                }
            } else {
                out = stdoutOrOpts;
                err = stderr === undefined ? out : stderr;
                if (ignoreErrors !== undefined) {
                    ignoreErr = Boolean(ignoreErrors);
                }
            }

            if (!out || !consoleObjectHasStreamWrite(out)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_CONSOLE_WRITABLE_STREAM",
                    "Console expects a writable stream instance for stdout",
                );
            }
            if (err !== out && (!err || !consoleObjectHasStreamWrite(err))) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_CONSOLE_WRITABLE_STREAM",
                    "Console expects a writable stream instance for stderr",
                );
            }
            if (stderrInspectOpts === null) stderrInspectOpts = inspectOpts;
            if (colorMode !== undefined) {
                defineOwnData(inspectOpts, "colors", resolveConsoleColorMode(colorMode, out), true);
                if (stderrInspectOpts !== inspectOpts) {
                    defineOwnData(stderrInspectOpts, "colors", resolveConsoleColorMode(colorMode, err), true);
                } else {
                    // Shared object: stdout resolution already applied; the
                    // stderr stream only differs when it carries its own
                    // inspect options object.
                    const shared = objectCreate(null);
                    copyConsoleOwnData(shared, inspectOpts);
                    defineOwnData(shared, "colors", resolveConsoleColorMode(colorMode, err), true);
                    stderrInspectOpts = shared;
                }
            }

            // Own data properties (non-enumerable internals, matching
            // Node). Assignment would invoke an inherited setter planted
            // on `Object.prototype` before `defaultConsole` is built, so
            // every field goes through `defineOwnData`.
            defineOwnData(this, "_stdout", out, false);
            defineOwnData(this, "_stderr", err, false);
            defineOwnData(this, "_ignoreErrors", ignoreErr, false);
            defineOwnData(this, "_groupIndent", groupIndent, false);
            defineOwnData(this, "_groupDepth", 0, false);
            defineOwnData(this, "_groupIndentString", "", false);
            defineOwnData(this, "_inspectOpts", inspectOpts, false);
            defineOwnData(this, "_stderrInspectOpts", stderrInspectOpts, false);
            defineOwnData(this, "_colorMode", colorMode, false);
            defineOwnData(this, "_times", new Map(), false);
            defineOwnData(this, "_counts", new Map(), false);

            // Bind every Console method to this instance (NCONS-10), in
            // Node's own-key order, so destructured methods keep working.
            const boundMethodNames = [
                "log", "info", "debug", "warn", "error", "dir", "time", "timeEnd",
                "timeLog", "trace", "assert", "clear", "count", "countReset",
                "group", "groupEnd", "table", "dirxml", "groupCollapsed",
            ];
            for (let i = 0; i < boundMethodNames.length; i++) {
                const methodName = boundMethodNames[i];
                const methodFn = this[methodName];
                if (typeof methodFn === "function") {
                    defineOwnData(this, methodName, bootFnBind(methodFn, this), true);
                }
            }
        }

        _stderrOpts() {
            const opts = this._stderrInspectOpts;
            return opts !== null && opts !== undefined ? opts : this._inspectOpts;
        }

        _write(stream, text) {
            let line = text;
            const indent = typeof this._groupIndentString === "string" ? this._groupIndentString : "";
            if (indent.length > 0 && line.length > 0) {
                let out = "";
                let start = 0;
                for (let i = 0; i < line.length; i++) {
                    if (bootStringCharCodeAt(line, i) === 10) {
                        out += indent + stringSlice(line, start, i + 1);
                        start = i + 1;
                    }
                }
                out += indent + stringSlice(line, start);
                line = out;
            }
            const ignore = this._ignoreErrors !== false;
            let tempErrorListener = null;
            const removeTempListener = () => {
                if (tempErrorListener !== null) {
                    try {
                        if (stream !== null && stream !== undefined && typeof stream.removeListener === "function") {
                            stream.removeListener("error", tempErrorListener);
                        }
                    } catch {
                        // Listener cleanup is best-effort.
                    }
                    tempErrorListener = null;
                }
            };
            if (ignore && stream !== null && (typeof stream === "object" || typeof stream === "function")
                && !isTableProxy(stream)
                && consoleStreamHasDataMethod(stream, "once")
                && consoleStreamHasDataMethod(stream, "removeListener")) {
                // Swallow asynchronous stream 'error' events for the
                // duration of this write when the stream has no error
                // listener of its own (NCONS-19), mirroring Node's
                // temporary noop listener + write callback pair.
                let errorCount = 0;
                if (consoleStreamHasDataMethod(stream, "listenerCount")) {
                    try {
                        errorCount = stream.listenerCount("error");
                    } catch {
                        errorCount = 0;
                    }
                }
                if (!errorCount) {
                    try {
                        tempErrorListener = () => {};
                        stream.once("error", tempErrorListener);
                    } catch {
                        tempErrorListener = null;
                    }
                }
            }
            try {
                if (tempErrorListener !== null) {
                    callConsoleStreamWrite(stream, [
                        line + "\n",
                        () => { removeTempListener(); },
                    ]);
                } else {
                    callConsoleStreamWrite(stream, [line + "\n"]);
                }
            } catch (e) {
                removeTempListener();
                if (!ignore) throw e;
            }
        }

        log(...args) {
            publishConsoleChannel("log", args);
            this._write(this._stdout, formatWithOptions(this._inspectOpts, ...args));
        }

        info(...args) {
            publishConsoleChannel("info", args);
            this._write(this._stdout, formatWithOptions(this._inspectOpts, ...args));
        }

        debug(...args) {
            publishConsoleChannel("debug", args);
            this._write(this._stdout, formatWithOptions(this._inspectOpts, ...args));
        }

        warn(...args) {
            publishConsoleChannel("warn", args);
            this._write(this._stderr, formatWithOptions(this._stderrOpts(), ...args));
        }

        error(...args) {
            publishConsoleChannel("error", args);
            this._write(this._stderr, formatWithOptions(this._stderrOpts(), ...args));
        }

        dir(obj, options) {
            const opts = objectCreate(null);
            defineOwnData(opts, "customInspect", false, true);
            copyConsoleOwnData(opts, this._inspectOpts);
            if (options !== null && options !== undefined && typeof options === "object") {
                copyConsoleOwnData(opts, options);
            }
            // Node's dir() merges { customInspect: false, ...inspectOpts, ...options }.
            this._write(this._stdout, inspectFn(obj, opts));
        }

        assert(value, ...args) {
            if (value) return;
            let msg;
            if (args.length === 0) {
                msg = "Assertion failed";
            } else if (typeof args[0] === "string") {
                msg = "Assertion failed: " + formatWithOptions(this._stderrOpts(), ...args);
            } else {
                msg = formatWithOptions(this._stderrOpts(), "Assertion failed", ...args);
            }
            this._write(this._stderr, msg);
        }

        clear() {
            let isTTY = false;
            try {
                const desc = consoleFindDescriptor(this._stdout, "isTTY");
                if (desc !== undefined && hasOwn(desc, "value")) isTTY = desc.value === true;
                else if (desc !== undefined && typeof desc.get === "function") {
                    isTTY = reflectApplyIntrinsic(desc.get, this._stdout, []) === true;
                }
            } catch {
                isTTY = false;
            }
            if (!isTTY) return;
            try {
                const proc = typeof processMod !== "undefined" ? processMod : null;
                const env = proc !== null && proc !== undefined ? ownOpt(proc, "env") : undefined;
                if (env !== null && env !== undefined && ownOpt(env, "TERM") === "dumb") return;
            } catch {
                // TERM probing must not break clear().
            }
            try {
                callConsoleStreamWrite(this._stdout, ["\x1b[1;1H\x1b[0J"]);
            } catch (e) {
                if (!this._ignoreErrors) throw e;
            }
        }

        count(label = "default") {
            const key = consoleLabelKey(label);
            const existing = bootProtos.mapGetIntrinsic(this._counts, key);
            if (existing === undefined && bootProtos.mapSizeGet(this._counts) >= CONSOLE_MAX_LABELS) {
                emitConsoleWarning("Console count label limit (" + CONSOLE_MAX_LABELS + ") exceeded");
                return;
            }
            const next = (existing === undefined ? 0 : existing) + 1;
            bootProtos.mapSetIntrinsic(this._counts, key, next);
            this._write(this._stdout, `${key}: ${next}`);
        }

        countReset(label = "default") {
            const key = consoleLabelKey(label);
            if (!bootProtos.mapDeleteIntrinsic(this._counts, key)) {
                emitConsoleWarning(`Count for '${key}' does not exist`);
            }
        }

        _refreshGroupIndent() {
            const targetLength = this._groupDepth * this._groupIndent;
            const capped = targetLength > CONSOLE_MAX_GROUP_INDENT_CHARS ? CONSOLE_MAX_GROUP_INDENT_CHARS : targetLength;
            let current = typeof this._groupIndentString === "string" ? this._groupIndentString : "";
            if (current.length > capped) current = stringSlice(current, 0, capped);
            while (current.length < capped) current += " ";
            this._groupIndentString = current;
        }

        group(...args) {
            if (args.length > 0) {
                this.log(...args);
            }
            if (this._groupDepth < CONSOLE_MAX_GROUP_DEPTH) {
                this._groupDepth += 1;
                this._refreshGroupIndent();
            }
        }

        groupCollapsed(...args) {
            this.group(...args);
        }

        groupEnd() {
            if (this._groupDepth > 0) {
                this._groupDepth -= 1;
                this._refreshGroupIndent();
            }
        }

        table(tabularData, properties) {
            if (tabularData === null || (typeof tabularData !== "object" && typeof tabularData !== "function")) {
                this.log(tabularData);
                return;
            }
            this._write(this._stdout, formatConsoleTable(tabularData, properties));
        }

        time(label = "default") {
            const key = consoleLabelKey(label);
            if (bootProtos.mapHasIntrinsic(this._times, key)) {
                emitConsoleWarning(`Label '${key}' already exists for console.time()`);
                return;
            }
            if (bootProtos.mapSizeGet(this._times) >= CONSOLE_MAX_LABELS) {
                emitConsoleWarning("Console timer label limit (" + CONSOLE_MAX_LABELS + ") exceeded");
                return;
            }
            bootProtos.mapSetIntrinsic(this._times, key, BigInt(host.processHrtimeNanos()));
        }

        timeLog(label = "default", ...args) {
            const key = consoleLabelKey(label);
            const start = bootProtos.mapGetIntrinsic(this._times, key);
            if (start === undefined) {
                emitConsoleWarning(`No such label '${key}' for console.timeLog()`);
                return;
            }
            const elapsedMs = bootProtos.NativeNumber(BigInt(host.processHrtimeNanos()) - start) / 1e6;
            const formatted = formatConsoleTime(elapsedMs);
            const suffix = args.length > 0 ? " " + formatWithOptions(this._inspectOpts, ...args) : "";
            this._write(this._stdout, `${key}: ${formatted}${suffix}`);
        }

        timeEnd(label = "default") {
            const key = consoleLabelKey(label);
            const start = bootProtos.mapGetIntrinsic(this._times, key);
            if (start === undefined) {
                emitConsoleWarning(`No such label '${key}' for console.timeEnd()`);
                return;
            }
            bootProtos.mapDeleteIntrinsic(this._times, key);
            const elapsedMs = bootProtos.NativeNumber(BigInt(host.processHrtimeNanos()) - start) / 1e6;
            this._write(this._stdout, `${key}: ${formatConsoleTime(elapsedMs)}`);
        }

        trace(message, ...args) {
            const body = message !== undefined
                ? ": " + formatWithOptions(this._stderrOpts(), message, ...args)
                : "";
            let stackBody = "";
            let captured = false;
            try {
                if (bootErrorCaptureStackTrace !== null && bootErrorCaptureStackTrace !== undefined) {
                    const holder = objectCreate(null);
                    bootErrorCaptureStackTrace(holder, Console.prototype.trace);
                    const rawStack = hasOwn(holder, "stack") ? holder.stack : undefined;
                    if (typeof rawStack === "string") {
                        const lines = bootProtos.stringSplitIntrinsic(rawStack, "\n");
                        const kept = [];
                        for (let i = 1; i < lines.length; i++) bootProtos.arrayPushIntrinsic(kept, lines[i]);
                        if (kept.length > 0) stackBody = "\n" + bootProtos.arrayJoinIntrinsic(kept, "\n");
                        captured = true;
                    }
                }
            } catch {
                captured = false;
            }
            if (!captured) {
                const err = new makeError();
                err.name = "Trace";
                const rawStack = typeof err.stack === "string" ? err.stack : "";
                const lines = bootProtos.stringSplitIntrinsic(rawStack, "\n");
                const kept = [];
                for (let i = 1; i < lines.length; i++) {
                    if (i === 1 && stringIndexOf(lines[i], "Console.trace") !== -1) continue;
                    bootProtos.arrayPushIntrinsic(kept, lines[i]);
                }
                if (kept.length > 0) stackBody = "\n" + bootProtos.arrayJoinIntrinsic(kept, "\n");
            }
            this.error(`Trace${body}${stackBody}`);
        }
    }

    // `dirxml` is an alias of `log` (NCONS-11), exactly as in Node.
    defineOwnData(Console.prototype, "dirxml", Console.prototype.log, false);

    // Null-prototype options (R3 Security M3): a planted
    // `Object.prototype.write` setter/value must not hijack the lazy
    // default-console construction on first `node:console` import.
    const defaultConsoleOptions = objectCreate(null);
    defineOwnData(defaultConsoleOptions, "stdout", processMod.stdout, true);
    defineOwnData(defaultConsoleOptions, "stderr", processMod.stderr, true);
    const defaultConsole = new Console(defaultConsoleOptions);

    // Bootstrap capture from `node_compat.js` (eager) or `coreDeps` (lazy groups).
    const bindFn = (fn, target) => bootFnBind(fn, target);

    function consoleProfileNoop() {}
    function consoleTimeStampNoop() {}

    function consoleCreateTaskFn(name) {
        void name;
        const task = {};
        defineOwnData(task, "run", (callback, ...args) => {
            if (typeof callback !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The callback argument must be of type function");
            }
            return reflectApplyIntrinsic(callback, undefined, args);
        }, true);
        return task;
    }

    function consoleContextFn(label) {
        void label;
        const ctx = {};
        const names = [
            "log", "info", "debug", "warn", "error", "dir", "time", "timeEnd",
            "timeLog", "trace", "assert", "clear", "count", "countReset",
            "group", "groupEnd", "table", "groupCollapsed",
        ];
        for (let i = 0; i < names.length; i++) {
            defineOwnData(ctx, names[i], bindFn(Console.prototype[names[i]], defaultConsole), true);
        }
        defineOwnData(ctx, "dirXml", bindFn(Console.prototype.dirxml, defaultConsole), true);
        defineOwnData(ctx, "profile", consoleProfileNoop, true);
        defineOwnData(ctx, "profileEnd", consoleProfileNoop, true);
        defineOwnData(ctx, "timeStamp", consoleTimeStampNoop, true);
        return ctx;
    }

    const consoleMod = objectFreeze({
        Console,
        assert: bindFn(Console.prototype.assert, defaultConsole),
        clear: bindFn(Console.prototype.clear, defaultConsole),
        context: consoleContextFn,
        count: bindFn(Console.prototype.count, defaultConsole),
        countReset: bindFn(Console.prototype.countReset, defaultConsole),
        createTask: consoleCreateTaskFn,
        debug: bindFn(Console.prototype.debug, defaultConsole),
        dir: bindFn(Console.prototype.dir, defaultConsole),
        dirxml: bindFn(Console.prototype.dirxml, defaultConsole),
        error: bindFn(Console.prototype.error, defaultConsole),
        group: bindFn(Console.prototype.group, defaultConsole),
        groupCollapsed: bindFn(Console.prototype.groupCollapsed, defaultConsole),
        groupEnd: bindFn(Console.prototype.groupEnd, defaultConsole),
        info: bindFn(Console.prototype.info, defaultConsole),
        log: bindFn(Console.prototype.log, defaultConsole),
        profile: consoleProfileNoop,
        profileEnd: consoleProfileNoop,
        table: bindFn(Console.prototype.table, defaultConsole),
        time: bindFn(Console.prototype.time, defaultConsole),
        timeEnd: bindFn(Console.prototype.timeEnd, defaultConsole),
        timeLog: bindFn(Console.prototype.timeLog, defaultConsole),
        timeStamp: consoleTimeStampNoop,
        trace: bindFn(Console.prototype.trace, defaultConsole),
        warn: bindFn(Console.prototype.warn, defaultConsole),
    });

    // `import "node:console"` default, `process.getBuiltinModule`, and
    // `Vael.getBuiltInModule` must be the installed console. The five
    // `vael:console` methods stay the bootstrap-captured own functions: a
    // script that overwrites them on the installed object before the first
    // import must not replace the trusted methods, and must not be treated as
    // the `consoleMod` export. Every other `consoleMod` key is installed
    // unconditionally and non-enumerably, replacing a spoofed own property,
    // so `Object.keys(console)` stays the five logging methods.
    const nodeConsoleExport = (() => {
        // Bootstrap snapshots passed on the frozen deps bag. The eager factory
        // does not declare those bindings; `typeof` on an undeclared name is safe.
        const installed = typeof bootstrapConsole === "undefined" ? undefined : bootstrapConsole;
        if (installed === null || (typeof installed !== "object" && typeof installed !== "function")) {
            return consoleMod;
        }
        const captured = typeof bootstrapConsoleMethods === "undefined" ? undefined : bootstrapConsoleMethods;
        const names = objectKeys(consoleMod);
        for (let i = 0; i < names.length; i++) {
            const name = names[i];
            try {
                if (isVaelConsoleMethod(name)) {
                    const trusted = captured !== null
                        && captured !== undefined
                        && (typeof captured === "object" || typeof captured === "function")
                        ? readOwnData(captured, name)
                        : undefined;
                    if (typeof trusted === "function") {
                        defineOwnData(installed, name, trusted, true);
                    }
                    continue;
                }
                defineOwnData(installed, name, readOwnData(consoleMod, name), false);
            } catch {
                return consoleMod;
            }
        }
        return installed;
    })();
