    // -------------------------------------------------------------------------
    // node:console (Shared: V8 & Lite)
    // -------------------------------------------------------------------------
    function padCell(str, width) {
        const len = str.length;
        return len >= width ? str : str + " ".repeat(width - len);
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

    function ownDataKeys(obj) {
        if (isTableProxy(obj)) return [];
        let keys;
        try {
            keys = objectKeys(obj);
        } catch {
            return [];
        }
        const out = [];
        for (let i = 0; i < keys.length; i++) {
            const key = keys[i];
            let desc;
            try {
                desc = getOwnPropertyDescriptor(obj, key);
            } catch {
                continue;
            }
            if (desc !== undefined && hasOwn(desc, "value")) out.push(key);
        }
        return out;
    }

    function escapeTableControls(text) {
        const input = String(text);
        let needsEscape = false;
        for (let i = 0; i < input.length; i++) {
            const code = input.charCodeAt(i);
            if (code < 0x20 || code === 0x7f || (code >= 0x80 && code <= 0x9f)) {
                needsEscape = true;
                break;
            }
        }
        if (!needsEscape) return input;
        let out = "";
        for (let i = 0; i < input.length; i++) {
            const code = input.charCodeAt(i);
            if (code < 0x20 || code === 0x7f || (code >= 0x80 && code <= 0x9f)) {
                const hex = code.toString(16).toUpperCase();
                out += "\\x" + (hex.length === 1 ? "0" + hex : hex);
            } else {
                out += input[i];
            }
        }
        return out;
    }

    function formatTableCell(value) {
        if (value === undefined) return "";
        let rendered = "";
        try {
            rendered = inspectFn(value, {
                depth: 1,
                breakLength: Infinity,
                colors: false,
                customInspect: false,
                getters: false,
            });
        } catch {
            rendered = "";
        }
        return escapeTableControls(rendered);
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
            });
        } catch {
            rendered = "";
        }
        return escapeTableControls(rendered);
    }

    function escapeTableHeader(text) {
        const rendered = inspectFn(String(text), {
            depth: 0,
            breakLength: Infinity,
            colors: false,
            customInspect: false,
            getters: false,
        });
        if (
            rendered.length >= 2 &&
            rendered.charCodeAt(0) === 39 &&
            rendered.charCodeAt(rendered.length - 1) === 39
        ) {
            return rendered.slice(1, -1);
        }
        return rendered;
    }

    function formatConsoleTable(tabularData, properties) {
        if (tabularData === null || typeof tabularData !== "object" || isTableProxy(tabularData)) {
            return inspectTableFallback(tabularData);
        }
        const isArr = arrayIsArray(tabularData);
        const entries = [];
        if (isArr) {
            const length = readOwnData(tabularData, "length");
            const count = typeof length === "number" && length > 0 ? length : 0;
            for (let i = 0; i < count; i++) {
                entries.push([String(i), readOwnData(tabularData, String(i))]);
            }
        } else {
            const keys = ownDataKeys(tabularData);
            for (let i = 0; i < keys.length; i++) {
                entries.push([keys[i], readOwnData(tabularData, keys[i])]);
            }
        }
        if (entries.length === 0) {
            return inspectTableFallback(tabularData);
        }

        let hasValuesCol = false;
        const colSet = new Set();
        const propFilter = arrayIsArray(properties) && !isTableProxy(properties)
            ? new Set(properties.map(String))
            : null;

        for (let i = 0; i < entries.length; i++) {
            const row = entries[i][1];
            if (row !== null && typeof row === "object" && !isTableProxy(row)) {
                const rowKeys = ownDataKeys(row);
                for (let j = 0; j < rowKeys.length; j++) {
                    if (!propFilter || propFilter.has(rowKeys[j])) {
                        colSet.add(rowKeys[j]);
                    }
                }
            } else {
                hasValuesCol = true;
            }
        }

        const cols = ["(index)", ...bootArrayFrom(colSet)];
        if (hasValuesCol) cols.push("Values");

        const rows = [];
        for (let i = 0; i < entries.length; i++) {
            const [idx, val] = entries[i];
            const rowCells = [escapeTableControls(escapeTableHeader(idx))];
            for (const col of colSet) {
                if (val !== null && typeof val === "object" && !isTableProxy(val)) {
                    rowCells.push(formatTableCell(readOwnData(val, col)));
                } else {
                    rowCells.push("");
                }
            }
            if (hasValuesCol) {
                rowCells.push(
                    val !== null && typeof val === "object" ? "" : formatTableCell(val),
                );
            }
            rows.push(rowCells);
        }
        for (let c = 0; c < cols.length; c++) {
            cols[c] = escapeTableControls(escapeTableHeader(cols[c]));
        }

        const widths = cols.map((c) => c.length);
        for (let r = 0; r < rows.length; r++) {
            for (let c = 0; c < cols.length; c++) {
                if (rows[r][c].length > widths[c]) widths[c] = rows[r][c].length;
            }
        }

        const border = (left, mid, right) =>
            left + widths.map((w) => "\u2500".repeat(w + 2)).join(mid) + right;
        const formatRow = (cells) =>
            "\u2502 " + cells.map((cell, i) => padCell(cell, widths[i])).join(" \u2502 ") + " \u2502";

        const lines = [
            border("\u250c", "\u252c", "\u2510"),
            formatRow(cols),
            border("\u251c", "\u253c", "\u2524"),
            ...rows.map(formatRow),
            border("\u2514", "\u2534", "\u2518"),
        ];
        return lines.join("\n");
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

    class Console {
        constructor(stdoutOrOpts, stderr, ignoreErrors) {
            let out;
            let err;
            let ignoreErr = true;
            let groupIndent = 2;
            let inspectOpts = {};

            if (
                stdoutOrOpts
                && typeof stdoutOrOpts === "object"
                && typeof stdoutOrOpts.write !== "function"
            ) {
                out = ownOpt(stdoutOrOpts, "stdout");
                err = ownOpt(stdoutOrOpts, "stderr");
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
                if (io && typeof io === "object") {
                    inspectOpts = { ...io };
                }
                const colorMode = ownOpt(stdoutOrOpts, "colorMode");
                if (typeof colorMode === "boolean") {
                    inspectOpts.colors = colorMode;
                }
            } else {
                out = stdoutOrOpts;
                err = stderr;
                if (ignoreErrors !== undefined) {
                    ignoreErr = Boolean(ignoreErrors);
                }
            }

            if (!out || typeof out.write !== "function") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_CONSOLE_WRITABLE_STREAM",
                    "Console expects a writable stream instance",
                );
            }
            if (err === undefined || err === null) {
                err = out;
            } else if (typeof err.write !== "function") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_CONSOLE_WRITABLE_STREAM",
                    "Console expects writable stream instances",
                );
            }

            // Own data properties. Assignment would invoke an inherited setter
            // planted on `Object.prototype` before `defaultConsole` is built.
            defineOwnData(this, "_stdout", out, true);
            defineOwnData(this, "_stderr", err, true);
            defineOwnData(this, "_ignoreErrors", ignoreErr, true);
            defineOwnData(this, "_groupIndent", groupIndent, true);
            defineOwnData(this, "_groupDepth", 0, true);
            defineOwnData(this, "_inspectOpts", inspectOpts, true);
            defineOwnData(this, "_times", new Map(), true);
            defineOwnData(this, "_counts", new Map(), true);
        }

        _write(stream, text) {
            const indent = this._groupDepth > 0 ? " ".repeat(this._groupDepth * this._groupIndent) : "";
            const line = indent ? text.split("\n").map((l) => indent + l).join("\n") : text;
            try {
                stream.write(line + "\n");
            } catch (e) {
                if (!this._ignoreErrors) throw e;
            }
        }

        log(...args) {
            this._write(this._stdout, formatWithOptions(this._inspectOpts, ...args));
        }

        info(...args) {
            this.log(...args);
        }

        debug(...args) {
            this.log(...args);
        }

        warn(...args) {
            this._write(this._stderr, formatWithOptions(this._inspectOpts, ...args));
        }

        error(...args) {
            this.warn(...args);
        }

        dir(obj, options) {
            const opts = options && typeof options === "object"
                ? { customInspect: false, ...this._inspectOpts, ...options }
                : { customInspect: false, ...this._inspectOpts };
            this._write(this._stdout, inspectFn(obj, opts));
        }

        assert(value, ...args) {
            if (value) return;
            const msg = args.length > 0
                ? `Assertion failed: ${formatWithOptions(this._inspectOpts, ...args)}`
                : "Assertion failed";
            this._write(this._stderr, msg);
        }

        clear() {
            if (this._stdout.isTTY) {
                try {
                    this._stdout.write("\x1b[2J\x1b[0f");
                } catch (e) {
                    if (!this._ignoreErrors) throw e;
                }
            }
        }

        count(label = "default") {
            const key = String(label);
            const next = (this._counts.get(key) || 0) + 1;
            this._counts.set(key, next);
            this._write(this._stdout, `${key}: ${next}`);
        }

        countReset(label = "default") {
            const key = String(label);
            if (!this._counts.delete(key)) {
                this.warn(`Count for '${key}' does not exist`);
            }
        }

        group(...args) {
            if (args.length > 0) {
                this.log(...args);
            }
            this._groupDepth++;
        }

        groupCollapsed(...args) {
            this.group(...args);
        }

        groupEnd() {
            if (this._groupDepth > 0) {
                this._groupDepth--;
            }
        }

        table(tabularData, properties) {
            this._write(this._stdout, formatConsoleTable(tabularData, properties));
        }

        time(label = "default") {
            const key = String(label);
            if (this._times.has(key)) {
                this.warn(`Timer '${key}' already exists`);
                return;
            }
            this._times.set(key, BigInt(host.processHrtimeNanos()));
        }

        timeLog(label = "default", ...args) {
            const key = String(label);
            const start = this._times.get(key);
            if (start === undefined) {
                this.warn(`Timer '${key}' does not exist`);
                return;
            }
            const elapsedMs = Number(BigInt(host.processHrtimeNanos()) - start) / 1e6;
            const formatted = `${elapsedMs.toFixed(3)}ms`;
            const suffix = args.length > 0 ? " " + formatWithOptions(this._inspectOpts, ...args) : "";
            this._write(this._stdout, `${key}: ${formatted}${suffix}`);
        }

        timeEnd(label = "default") {
            const key = String(label);
            const start = this._times.get(key);
            if (start === undefined) {
                this.warn(`Timer '${key}' does not exist`);
                return;
            }
            this._times.delete(key);
            const elapsedMs = Number(BigInt(host.processHrtimeNanos()) - start) / 1e6;
            this._write(this._stdout, `${key}: ${elapsedMs.toFixed(3)}ms`);
        }

        trace(message, ...args) {
            const body = message !== undefined
                ? ": " + formatWithOptions(this._inspectOpts, message, ...args)
                : "";
            const err = new makeError();
            err.name = "Trace";
            const rawStack = typeof err.stack === "string" ? err.stack : "";
            const lines = rawStack.split("\n");
            const stackBody = lines.length > 1 ? "\n" + lines.slice(1).join("\n") : "";
            this._write(this._stderr, `Trace${body}${stackBody}`);
        }
    }

    const defaultConsole = new Console({
        stdout: processMod.stdout,
        stderr: processMod.stderr,
    });

    // Bootstrap capture from `node_compat.js` (eager) or `coreDeps` (lazy groups).
    const bindFn = (fn, target) => bootFnBind(fn, target);

    const consoleMod = Object.freeze({
        Console,
        assert: bindFn(Console.prototype.assert, defaultConsole),
        clear: bindFn(Console.prototype.clear, defaultConsole),
        count: bindFn(Console.prototype.count, defaultConsole),
        countReset: bindFn(Console.prototype.countReset, defaultConsole),
        debug: bindFn(Console.prototype.debug, defaultConsole),
        dir: bindFn(Console.prototype.dir, defaultConsole),
        error: bindFn(Console.prototype.error, defaultConsole),
        group: bindFn(Console.prototype.group, defaultConsole),
        groupCollapsed: bindFn(Console.prototype.groupCollapsed, defaultConsole),
        groupEnd: bindFn(Console.prototype.groupEnd, defaultConsole),
        info: bindFn(Console.prototype.info, defaultConsole),
        log: bindFn(Console.prototype.log, defaultConsole),
        table: bindFn(Console.prototype.table, defaultConsole),
        time: bindFn(Console.prototype.time, defaultConsole),
        timeEnd: bindFn(Console.prototype.timeEnd, defaultConsole),
        timeLog: bindFn(Console.prototype.timeLog, defaultConsole),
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
