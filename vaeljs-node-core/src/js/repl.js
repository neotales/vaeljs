    // -------------------------------------------------------------------------
    // node:repl (V8 + QuickJS, native only; node:vm is absent on wasm32)
    // -------------------------------------------------------------------------
    let replMod = null;

    {
        const readlineMod = deps._getBuiltin("node:readline");
        const vmMod = deps._getBuiltin("node:vm");
        const Interface = readlineMod.Interface;
        const SyntaxErrorCtor = bootProtos.cloneErrorCtors.SyntaxError;
        const CONTINUATION_PROMPT = "| ";
        const DEFAULT_PROMPT = "> ";
        const MAX_HISTORY_SIZE = 10000;
        const MAX_HISTORY_FILE_BYTES = 8 * 1024 * 1024;
        const MAX_SCRIPT_BYTES = 1024 * 1024;
        const replArrayUnshift = bootProtos.arrayUnshift;
        const replArrayPop = bootProtos.arrayPop;
        const replArraySplice = bootProtos.arraySpliceIntrinsic;
        const MAX_LINES = 100000;

        const REPL_MODE_SLOPPY = Symbol("repl-sloppy");
        const REPL_MODE_STRICT = Symbol("repl-strict");

        function writer(obj) {
            return inspectFn(obj, writer.options);
        }
        writer.options = {
            showHidden: false,
            depth: 2,
            colors: false,
            customInspect: true,
            showProxy: true,
            maxArrayLength: 100,
            maxStringLength: 10000,
            breakLength: 80,
            compact: 3,
            sorted: false,
            getters: false,
            numericSeparator: false,
        };

        function isObjectLiteral(code) {
            const trimmed = stringTrim(code);
            return stringStartsWith(trimmed, "{") && !stringEndsWith(trimmed, ";");
        }

        function checkSyntax(code) {
            host.vmCheck(code, "<repl>", [0, 0, false]);
        }

        function containsAwait(code) {
            return stringIndexOf(code, "await") !== -1;
        }

        function isValidSyntax(input) {
            if (typeof input !== "string") return false;
            try {
                checkSyntax(input);
                return true;
            } catch (_) {
                // Fall through to Node's `_=input` fallback.
            }
            try {
                checkSyntax("_=" + input);
                return true;
            } catch (_) {
                // Fall through to the top-level-await probe.
            }
            if (containsAwait(input)) {
                try {
                    checkSyntax("(async () => {\n" + input + "\n})");
                    return true;
                } catch (_) {
                    // Not valid syntax.
                }
            }
            return false;
        }

        const RECOVERABLE_MESSAGES = [
            "Unexpected end of input",
            "Unterminated template literal",
            "Unterminated comment",
            "Missing } in compound statement",
            "Missing ) in",
            "Missing ] after element list",
            "unexpected end of string",
            "unexpected end of comment",
            "unexpected token in expression: ''",
            "expecting '}'",
            "expecting ')'",
            "expecting ']'",
        ];

        function sourceBalance(code) {
            let depth = 0;
            let quote = 0;
            let blockComment = false;
            for (let index = 0; index < code.length; index++) {
                const unit = bootStringCharCodeAt(code, index);
                if (blockComment) {
                    if (unit === 42 && index + 1 < code.length && bootStringCharCodeAt(code, index + 1) === 47) {
                        blockComment = false;
                        index++;
                    }
                    continue;
                }
                if (quote !== 0) {
                    if (unit === 92) {
                        index++;
                    } else if (unit === quote) {
                        quote = 0;
                    }
                    continue;
                }
                if (unit === 47 && index + 1 < code.length) {
                    const next = bootStringCharCodeAt(code, index + 1);
                    if (next === 47) {
                        while (index < code.length && bootStringCharCodeAt(code, index) !== 10) index++;
                        continue;
                    }
                    if (next === 42) {
                        blockComment = true;
                        index++;
                        continue;
                    }
                }
                if (unit === 34 || unit === 39 || unit === 96) {
                    quote = unit;
                } else if (unit === 123 || unit === 40 || unit === 91) {
                    depth++;
                } else if (unit === 125 || unit === 41 || unit === 93) {
                    depth--;
                }
            }
            return { depth, blockComment };
        }

        function isRecoverableError(error, code) {
            if (error !== null && typeof error === "object") {
                const message = error.message;
                if (typeof message === "string") {
                    for (let index = 0; index < RECOVERABLE_MESSAGES.length; index++) {
                        if (stringIndexOf(message, RECOVERABLE_MESSAGES[index]) !== -1) {
                            return true;
                        }
                    }
                }
            }
            // Object literals starting with `{` are ambiguous with block
            // statements. Probe the expression-parenthesized form so the
            // artificial parenthesis is always balanced; never feed an
            // artificial unclosed `(` into sourceBalance, or every `{`
            // statement would look recoverable.
            const trimmedCode = stringTrim(code);
            const balance = stringStartsWith(trimmedCode, "{")
                ? sourceBalance("(" + code + ")")
                : sourceBalance(code);
            return balance.depth > 0 || balance.blockComment;
        }

        class Recoverable extends SyntaxErrorCtor {
            constructor(err) {
                super();
                this.err = err;
            }
        }

        function normalizeWriterOptions(server) {
            if (server.writer === writer) {
                writer.options.colors = server.useColors;
            }
        }

        function parseHistoryOptions(config) {
            const options = typeof config === "string"
                ? { __proto__: null, filePath: config }
                : (config && typeof config === "object" ? config : { __proto__: null });
            const filePath = ownOpt(options, "filePath");
            if (filePath !== undefined && typeof filePath !== "string") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"filePath\" option must be of type string",
                );
            }
            let size = ownOpt(options, "size");
            if (size === undefined) size = 1000;
            if (typeof size !== "number" || !numberIsFinite(size) || size < 0) {
                throw makeNodeError(
                    makeRangeError,
                    "ERR_OUT_OF_RANGE",
                    "The \"size\" option must be a non-negative finite number",
                );
            }
            size = mathTrunc(size);
            if (size > MAX_HISTORY_SIZE) size = MAX_HISTORY_SIZE;
            return {
                __proto__: null,
                filePath,
                size,
                removeHistoryDuplicates: Boolean(ownOpt(options, "removeHistoryDuplicates")),
                onHistoryFileLoaded: ownOpt(options, "onHistoryFileLoaded"),
            };
        }

        function resolveHistoryPath(filePath) {
            if (filePath !== undefined) return filePath;
            const fromEnv = ownOpt(processMod.env, "NODE_REPL_HISTORY");
            if (typeof fromEnv === "string") return fromEnv;
            return pathMod.join(osMod.homedir(), ".node_repl_history");
        }

        // Count the UTF-8 bytes `str` encodes to, bailing out once `limit` is
        // exceeded. History accounting must match what `writeFileSync` puts on
        // disk, so a multi-byte line can never smuggle more than its UTF-16
        // length past the file budget. `bootStringCharCodeAt` keeps the count
        // immune to `String.prototype` or prototype pollution.
        function utf8ByteLength(str, limit) {
            let bytes = 0;
            const length = str.length;
            for (let index = 0; index < length; index++) {
                const unit = bootStringCharCodeAt(str, index);
                if (unit < 0x80) {
                    bytes += 1;
                } else if (unit < 0x800) {
                    bytes += 2;
                } else if (unit >= 0xd800 && unit <= 0xdbff && index + 1 < length) {
                    const next = bootStringCharCodeAt(str, index + 1);
                    if (next >= 0xdc00 && next <= 0xdfff) {
                        bytes += 4;
                        index++;
                    } else {
                        // A lone high surrogate is encoded as U+FFFD (3 bytes).
                        bytes += 3;
                    }
                } else {
                    bytes += 3;
                }
                if (bytes > limit) return bytes;
            }
            return bytes;
        }

        // The history file is written newest-first, matching `readline`'s
        // history layout. Keep newest lines until the UTF-8 byte budget is
        // spent so an oversized session can never clobber the file with more
        // than `MAX_HISTORY_FILE_BYTES` bytes; the oldest entries are dropped.
        function selectHistoryLines(history, size) {
            const selected = [];
            let bytes = 0;
            const max = history.length < size ? history.length : size;
            for (let index = 0; index < max; index++) {
                const line = history[index];
                if (typeof line !== "string") continue;
                const remaining = MAX_HISTORY_FILE_BYTES - bytes;
                const cost = utf8ByteLength(line, remaining) + 1;
                if (bytes + cost > MAX_HISTORY_FILE_BYTES) break;
                bytes += cost;
                selected.push(line);
            }
            return selected;
        }

        function makeConsole(output) {
            const write = (prefix, args) => {
                if (typeof output.write !== "function") return;
                let line = prefix;
                for (let index = 0; index < args.length; index++) {
                    if (index > 0) line += " ";
                    const arg = args[index];
                    line += typeof arg === "string" ? arg : inspectFn(arg, writer.options);
                }
                output.write(line + "\n");
            };
            return {
                log: (...args) => write("", args),
                info: (...args) => write("", args),
                debug: (...args) => write("", args),
                warn: (...args) => write("", args),
                error: (...args) => write("", args),
                dir: (value, options) => {
                    if (typeof output.write === "function") {
                        output.write(inspectFn(value, options || writer.options) + "\n");
                    }
                },
                assert: (value, ...args) => {
                    if (value) return;
                    write("Assertion failed:", args);
                },
            };
        }

        class REPLServerImpl extends Interface {
            constructor(prompt, stream, eval_, useGlobal, ignoreUndefined, replMode) {
                let options;
                if (prompt !== null && typeof prompt === "object") {
                    options = { __proto__: null, ...prompt };
                    stream = ownOpt(options, "stream") ?? ownOpt(options, "socket");
                    eval_ = ownOpt(options, "eval");
                    useGlobal = ownOpt(options, "useGlobal");
                    ignoreUndefined = ownOpt(options, "ignoreUndefined");
                    prompt = ownOpt(options, "prompt");
                    replMode = ownOpt(options, "replMode");
                } else {
                    options = { __proto__: null };
                    if (prompt !== undefined) options.prompt = prompt;
                }
                // Resolve each missing stream independently. With no explicit
                // `input`/`output` the legacy duplex `stream` (or `process`) is
                // the fallback; its own `stdin`/`stdout` are preferred only
                // when present, otherwise the duplex itself is used.
                let input = ownOpt(options, "input");
                let output = ownOpt(options, "output");
                if (input === undefined || output === undefined) {
                    const duplex = stream === undefined || stream === null ? processMod : stream;
                    if (input === undefined) input = ownOpt(duplex, "stdin") ?? duplex;
                    if (output === undefined) output = ownOpt(duplex, "stdout") ?? duplex;
                }
                options.input = input;
                options.output = output;
                if (!options.input || typeof options.input.on !== "function") {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_TYPE",
                        "The \"input\" option must be a readable stream",
                    );
                }
                if (!options.output || typeof options.output.write !== "function") {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_TYPE",
                        "The \"output\" option must be a writable stream",
                    );
                }
                let terminal = ownOpt(options, "terminal");
                if (terminal === undefined) {
                    terminal = Boolean(options.output.isTTY);
                }
                terminal = Boolean(terminal);
                options.terminal = terminal;
                if (terminal && ownOpt(options, "useColors") === undefined) {
                    options.useColors = typeof options.output.getColorDepth === "function"
                        ? options.output.getColorDepth(processMod.env) > 1
                        : false;
                }
                const optionPrompt = ownOpt(options, "prompt");
                const initialPrompt = prompt === undefined
                    ? (optionPrompt === undefined ? DEFAULT_PROMPT : String(optionPrompt))
                    : String(prompt);
                super({
                    input: options.input,
                    output: options.output,
                    completer: ownOpt(options, "completer"),
                    terminal,
                    historySize: ownOpt(options, "historySize"),
                    prompt: initialPrompt,
                });
                this._initialPrompt = initialPrompt;
                const completer = ownOpt(options, "completer");
                if (typeof completer !== "function") {
                    this.completer = (text, callback) => defaultCompleter.call(this, text || this.line, callback);
                }
                this.allowBlockingCompletions = Boolean(ownOpt(options, "allowBlockingCompletions"));
                this.useColors = Boolean(ownOpt(options, "useColors"));
                this.useGlobal = Boolean(useGlobal);
                this.ignoreUndefined = Boolean(ignoreUndefined);
                this.replMode = replMode || REPL_MODE_SLOPPY;
                this.underscoreAssigned = false;
                this.last = undefined;
                this.underscoreErrAssigned = false;
                this.lastError = undefined;
                this.breakEvalOnSigint = Boolean(ownOpt(options, "breakEvalOnSigint"));
                this.editorMode = false;
                this._loadingFile = false;
                this._userErrorHandler = ownOpt(options, "handleError");
                this.lines = [];
                this.lines.level = [];
                this._bufferedCommand = "";
                this._historyOptions = null;
                this._historyListener = null;
                this._closedEmitted = false;

                if (this.breakEvalOnSigint && typeof eval_ === "function") {
                    throw makeNodeError(
                        makeError,
                        "ERR_INVALID_REPL_EVAL_CONFIG",
                        "breakEvalOnSigint and eval options cannot be set at the same time",
                    );
                }

                this.commands = objectCreate(null);
                this.writer = ownOpt(options, "writer") || writer;
                normalizeWriterOptions(this);

                const self = this;
                this.eval = eval_ || function REPLEval(code, context, file, cb) {
                    defaultEval(self, code, context, file, cb);
                };
                this.clearBufferedCommand();
                this.resetContext();
                defineDefaultCommands(this);
                this.on("SIGINT", () => {
                    if (this.editorMode && !this.closed) this._onEditorLine("\x03");
                });

                this.on("line", (line) => this._onLine(line));
                this.on("close", () => {
                    if (this._closedEmitted) return;
                    this._closedEmitted = true;
                    this.emit("exit");
                });
                this.displayPrompt();
            }

            clearBufferedCommand() {
                this._bufferedCommand = "";
            }

            _handleError(error) {
                if (typeof this._userErrorHandler === "function") {
                    const state = this._userErrorHandler(error);
                    if (state !== "ignore" && state !== "print" && state !== "unhandled") {
                        throw makeNodeError(
                            makeError,
                            "ERR_INVALID_STATE",
                            "External REPL error handler must return \"ignore\", \"print\", or \"unhandled\"",
                        );
                    }
                    if (state === "ignore") return;
                    if (state === "unhandled") return "unhandled";
                }
                if (!this.underscoreErrAssigned) this.lastError = error;
                let text;
                try {
                    text = this.writer(error);
                } catch (_) {
                    text = String(error);
                }
                if (typeof text !== "string") text = String(text);
                this.output.write("Uncaught " + text + (stringEndsWith(text, "\n") ? "" : "\n"));
                if (!this.closed) this.displayPrompt();
            }

            createContext() {
                let context;
                if (this.useGlobal) {
                    context = vmMod.runInThisContext("this", { filename: "<repl>" });
                    return context;
                }
                if (typeof host.vmCreate === "function") {
                    context = vmMod.createContext({});
                } else {
                    context = {};
                }
                context.global = context;
                context.console = makeConsole(this.output);
                context.process = processMod;
                context.module = { exports: {}, id: "<repl>", filename: null, loaded: false, children: [] };
                context.require = function require(_id) {
                    throw makeNodeError(
                        makeError,
                        "ERR_UNSUPPORTED",
                        "require() is not supported: VaelJS is an ESM-only runtime",
                    );
                };
                return context;
            }

            resetContext() {
                this.context = this.createContext();
                this.underscoreAssigned = false;
                this.underscoreErrAssigned = false;
                this.lines = [];
                this.lines.level = [];
                const define = (name, get, set) => {
                    try {
                        objectDefineProperty(this.context, name, {
                            __proto__: null,
                            configurable: true,
                            enumerable: false,
                            get,
                            set,
                        });
                    } catch (_) {
                        // Some exotic context objects reject accessors. The
                        // REPL still works without `_`/`_error` forwarding.
                    }
                };
                define("_", () => this.last, (value) => {
                    this.last = value;
                    if (!this.underscoreAssigned) {
                        this.underscoreAssigned = true;
                        writeIfOpen(this.output, "Expression assignment to _ now disabled.\n");
                    }
                });
                define("_error", () => this.lastError, (value) => {
                    this.lastError = value;
                    if (!this.underscoreErrAssigned) {
                        this.underscoreErrAssigned = true;
                        writeIfOpen(this.output, "Expression assignment to _error now disabled.\n");
                    }
                });
                this.emit("reset", this.context);
            }

            displayPrompt(preserveCursor) {
                if (this.closed) return;
                const prompt = this._bufferedCommand.length > 0
                    ? CONTINUATION_PROMPT
                    : this._initialPrompt;
                Interface.prototype.setPrompt.call(this, prompt);
                this.prompt(preserveCursor);
            }

            setPrompt(prompt) {
                this._initialPrompt = String(prompt);
                Interface.prototype.setPrompt.call(this, this._initialPrompt);
            }

            complete(...args) {
                reflectApplyIntrinsic(this.completer, this, args);
            }

            completeOnEditorMode(callback) {
                return (err, results) => {
                    if (err) return callback(err);
                    const completions = results && results[0] ? results[0] : [];
                    const completeOn = results && results[1] !== undefined ? results[1] : "";
                    const filtered = [];
                    for (let index = 0; index < completions.length; index++) {
                        if (completions[index]) filtered.push(completions[index]);
                    }
                    callback(null, [filtered, completeOn]);
                };
            }

            defineCommand(keyword, cmd) {
                if (typeof keyword !== "string" || keyword.length === 0 || stringStartsWith(keyword, ".")) {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_VALUE",
                        "The command keyword must be a non-empty string without a leading dot",
                    );
                }
                let command;
                if (typeof cmd === "function") {
                    command = { action: cmd };
                } else if (cmd !== null && typeof cmd === "object" && typeof cmd.action === "function") {
                    command = cmd;
                } else {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_TYPE",
                        "cmd.action must be a function",
                    );
                }
                this.commands[keyword] = command;
            }

            setupHistory(historyConfig, cb) {
                const options = parseHistoryOptions(historyConfig);
                if (typeof cb === "function") options.onHistoryFileLoaded = cb;
                const onLoaded = typeof options.onHistoryFileLoaded === "function"
                    ? options.onHistoryFileLoaded
                    : null;
                const filePath = resolveHistoryPath(options.filePath);
                if (filePath === "") {
                    // `setupHistory("")` disables persistence from any earlier
                    // call instead of leaving the previous listener attached.
                    if (this._historyListener !== null) {
                        this.removeListener("line", this._historyListener);
                        this._historyListener = null;
                    }
                    this._historyOptions = null;
                    if (onLoaded) scheduleMicrotask(() => onLoaded(null, this));
                    return;
                }
                this.removeHistoryDuplicates = options.removeHistoryDuplicates;
                this.historySize = options.size;
                this._historyOptions = options;
                const lines = [];
                let error = null;
                // A history flush rewrites the whole file. Only attach the
                // listener when the existing file was validated as a bounded
                // regular file (or is absent): a symlink, directory, oversized
                // file, read failure, or `size: 0` must never clobber it.
                let canPersist = options.size > 0;
                try {
                    const fsMod = deps._getBuiltin("node:fs");
                    const lstatSync = typeof fsMod.lstatSync === "function" ? fsMod.lstatSync : null;
                    let stats = null;
                    if (lstatSync !== null) {
                        try {
                            stats = lstatSync(filePath);
                        } catch (lstatError) {
                            // A missing history file is the normal first run.
                            if (ownOpt(lstatError, "code") !== "ENOENT") throw lstatError;
                        }
                    }
                    if (stats !== null) {
                        const isSymbolicLink = typeof stats.isSymbolicLink === "function"
                            && stats.isSymbolicLink();
                        const isFile = typeof stats.isFile === "function" && stats.isFile();
                        if (isSymbolicLink) {
                            canPersist = false;
                            error = makeNodeError(
                                makeTypeError,
                                "ERR_INVALID_ARG_VALUE",
                                "The \"filePath\" option must refer to a regular file, not a symbolic link",
                            );
                        } else if (!isFile) {
                            canPersist = false;
                            error = makeNodeError(
                                makeTypeError,
                                "ERR_INVALID_ARG_VALUE",
                                "The \"filePath\" option must refer to a regular file",
                            );
                        } else if (typeof stats.size === "number" && stats.size > MAX_HISTORY_FILE_BYTES) {
                            canPersist = false;
                            error = makeNodeError(
                                makeRangeError,
                                "ERR_OUT_OF_RANGE",
                                "The history file exceeds the maximum allowed size of 8388608 bytes",
                            );
                        }
                    }
                    if (error === null && typeof fsMod.readFileSync === "function") {
                        const text = fsMod.readFileSync(filePath, { encoding: "utf8" });
                        if (typeof text === "string" && text.length <= MAX_HISTORY_FILE_BYTES) {
                            const split = text.split(/\r?\n/);
                            for (let index = 0; index < split.length && lines.length < options.size; index++) {
                                if (split[index].length !== 0) lines.push(split[index]);
                            }
                        }
                    }
                } catch (readError) {
                    if (ownOpt(readError, "code") === "ENOENT") {
                        // Treat a missing file as empty history, not an error.
                        error = null;
                    } else {
                        error = readError;
                        canPersist = false;
                    }
                }
                if (lines.length > 0) {
                    this.history = this.history.concat(lines).slice(0, options.size);
                }
                if (this._historyListener !== null) {
                    this.removeListener("line", this._historyListener);
                    this._historyListener = null;
                }
                if (canPersist) {
                    this._historyListener = (line) => {
                        if (this._historyOptions === null) return;
                        // node:readline only records history in terminal
                        // mode; REPL history persistence must work for
                        // programmatic (non-terminal) servers too, so the
                        // listener maintains this.history itself and the
                        // already-recorded newest entry is not duplicated.
                        if (
                            typeof line === "string"
                            && line.length > 0
                            && line.length <= MAX_HISTORY_FILE_BYTES
                            && this.history[0] !== line
                        ) {
                            if (this.removeHistoryDuplicates) {
                                for (let hi = this.history.length - 1; hi >= 0; hi--) {
                                    if (this.history[hi] === line) replArraySplice(this.history, hi, 1);
                                }
                            }
                            replArrayUnshift(this.history, line);
                            while (this.history.length > this._historyOptions.size) {
                                replArrayPop(this.history);
                            }
                            // In-memory byte budget alongside the entry cap,
                            // matching the 8 MiB history-file budget.
                            {
                                let totalChars = 0;
                                for (let hi = 0; hi < this.history.length; hi++) {
                                    totalChars += typeof this.history[hi] === "string" ? this.history[hi].length : 0;
                                }
                                while (totalChars > MAX_HISTORY_FILE_BYTES && this.history.length > 0) {
                                    const lastEntry = this.history[this.history.length - 1];
                                    totalChars -= typeof lastEntry === "string" ? lastEntry.length : 0;
                                    replArrayPop(this.history);
                                }
                            }
                        }
                        try {
                            const fsMod = deps._getBuiltin("node:fs");
                            if (typeof fsMod.writeFileSync === "function") {
                                const recent = selectHistoryLines(
                                    this.history,
                                    this._historyOptions.size,
                                );
                                fsMod.writeFileSync(filePath, recent.join("\n"), { encoding: "utf8" });
                            }
                        } catch (_) {
                            // A failed history flush must never break evaluation.
                        }
                    };
                    this.on("line", this._historyListener);
                }
                if (onLoaded) scheduleMicrotask(() => onLoaded(error, this));
            }

            close() {
                if (this.closed) return;
                scheduleMicrotask(() => {
                    Interface.prototype.close.call(this);
                });
            }

            _onLine(raw) {
                let cmd = raw;
                if (typeof cmd !== "string") cmd = "";
                if (this.editorMode) {
                    this._onEditorLine(cmd);
                    return;
                }
                const trimmedCmd = stringTrim(cmd);
                if (trimmedCmd.length > 0 &&
                    stringStartsWith(trimmedCmd, ".") &&
                    stringSlice(trimmedCmd, 0, 2) !== ".." &&
                    bootNumberIsNaN(Number(trimmedCmd))) {
                    const space = stringIndexOf(trimmedCmd, " ");
                    const keyword = space === -1
                        ? stringSlice(trimmedCmd, 1)
                        : stringSlice(trimmedCmd, 1, space);
                    const rest = space === -1 ? "" : stringTrim(stringSlice(trimmedCmd, space + 1));
                    if (this._parseCommand(keyword, rest)) return;
                    if (this._bufferedCommand.length === 0) {
                        writeIfOpen(this.output, "Invalid REPL keyword\n");
                        this.displayPrompt();
                        return;
                    }
                }
                const evalCmd = this._bufferedCommand + cmd + "\n";
                this._evaluateSource(evalCmd, cmd);
            }

            // Editor mode buffers every line until Ctrl+D (`\x04`) finishes or
            // Ctrl+C (`\x03`) cancels. `.finish` is accepted as a portable
            // alternative to Ctrl+D for non-TTY input.
            _onEditorLine(cmd) {
                // `.load` feeds whole files through editor mode. While a load
                // is in flight every line is source: `.finish`, Ctrl+C, and
                // Ctrl+D inside the file must never end the load early or run
                // dot commands before the whole file has been buffered.
                if (this._loadingFile) {
                    this._bufferedCommand += cmd + "\n";
                    if (cmd.length > 0) rememberLine(this, cmd);
                    return;
                }
                if (stringIndexOf(cmd, "\x03") !== -1) {
                    this.editorMode = false;
                    this.clearBufferedCommand();
                    Interface.prototype.setPrompt.call(this, this._initialPrompt);
                    this.displayPrompt();
                    return;
                }
                const ctrlD = stringIndexOf(cmd, "\x04");
                let finishing = ctrlD !== -1;
                if (ctrlD !== -1) cmd = stringSlice(cmd, 0, ctrlD);
                if (stringTrim(cmd) === ".finish") {
                    finishing = true;
                    cmd = "";
                }
                if (cmd.length > 0) {
                    this._bufferedCommand += cmd + "\n";
                    rememberLine(this, cmd);
                }
                if (!finishing) return;
                const code = this._bufferedCommand;
                this.editorMode = false;
                Interface.prototype.setPrompt.call(this, this._initialPrompt);
                writeIfOpen(this.output, "\n");
                if (stringTrim(code) === "") {
                    this.clearBufferedCommand();
                    this.displayPrompt();
                    return;
                }
                this._evaluateSource(code + "\n", null);
            }

            _evaluateSource(evalCmd, historyLine) {
                const self = this;
                let finished = false;
                const finish = (error, ...rest) => {
                    if (finished) return;
                    finished = true;
                    const hasResult = rest.length > 0;
                    const result = rest.length > 0 ? rest[0] : undefined;
                    if (historyLine !== null) rememberLine(self, historyLine);
                    if (error instanceof Recoverable) {
                        if (historyLine !== null) self._bufferedCommand += historyLine + "\n";
                        self.displayPrompt();
                        return;
                    }
                    if (error) {
                        // Clear before reporting so the error prompt is the
                        // normal prompt, not a stale continuation prompt.
                        self.clearBufferedCommand();
                        const wrapped = ownOpt(error, "err");
                        self._handleError(wrapped === undefined ? error : wrapped);
                        return;
                    }
                    self.clearBufferedCommand();
                    if (hasResult && (!self.ignoreUndefined || result !== undefined)) {
                        if (!self.underscoreAssigned) self.last = result;
                        writeIfOpen(self.output, self.writer(result) + "\n");
                    }
                    if (!self.closed) self.displayPrompt();
                };
                try {
                    this.eval(evalCmd, this.context, "repl", finish);
                } catch (error) {
                    finish(error);
                }
            }

            _parseCommand(keyword, rest) {
                const command = this.commands[keyword];
                if (command === undefined) return false;
                command.action.call(this, rest);
                return true;
            }
        }

        function writeIfOpen(stream, text) {
            if (stream && typeof stream.write === "function") {
                stream.write(text);
            }
        }

        function rememberLine(repl, cmd) {
            if (!arrayIsArray(repl.lines)) repl.lines = [];
            if (!arrayIsArray(repl.lines.level)) repl.lines.level = [];
            if (repl.lines.length >= MAX_LINES) return;
            if (cmd) {
                const depth = repl.lines.level.length > 0 ? repl.lines.level.length - 1 : 0;
                repl.lines.push("  ".repeat(depth) + cmd);
            } else {
                repl.lines.push("");
            }
            if (!cmd) {
                repl.lines.level = [];
                return;
            }
            let down = 0;
            let up = 0;
            for (let index = 0; index < cmd.length; index++) {
                const code = bootStringCharCodeAt(cmd, index);
                if (code === 123 || code === 40 || code === 91) down++;
                else if (code === 125 || code === 41 || code === 93) up++;
            }
            let depth = down - up;
            if (depth > 0) {
                repl.lines.level.push({ line: repl.lines.length - 1, depth });
            } else if (depth < 0) {
                while (depth < 0 && repl.lines.level.length > 0) {
                    const current = repl.lines.level.pop();
                    const remaining = current.depth + depth;
                    if (remaining < 0) {
                        depth = remaining;
                    } else {
                        if (remaining > 0) {
                            current.depth = remaining;
                            repl.lines.level.push(current);
                        }
                        break;
                    }
                }
            }
        }

        function defaultEval(repl, code, context, file, cb) {
            const input = code;
            if (code === "\n") {
                cb(null);
                return;
            }
            let wrappedCmd = false;
            let awaitPromise = false;
            let err = null;

            if (isObjectLiteral(code) && isValidSyntax(code)) {
                code = "(" + stringTrim(code) + ")\n";
                wrappedCmd = true;
            }

            const strict = repl.replMode === REPL_MODE_STRICT && stringTrim(code).length > 0;
            const statement = (source) => strict ? "'use strict'; void 0;\n" + source : source;

            const runSandbox = (source, expressionSource) => {
                if (typeof host.vmCreate === "function") {
                    return vmMod.runInContext(statement(source), context, { filename: file });
                }
                const expression = strict
                    ? "'use strict'; return (" + expressionSource + "\n);"
                    : "return (" + expressionSource + "\n);";
                let expressionFn = null;
                try {
                    expressionFn = vmMod.compileFunction(expression, [], {
                        filename: file,
                        contextExtensions: [context],
                    });
                } catch (_) {
                    expressionFn = null;
                }
                if (expressionFn !== null) return expressionFn();
                const statementFn = vmMod.compileFunction(statement(source), [], {
                    filename: file,
                    contextExtensions: [context],
                });
                return statementFn();
            };

            const run = (source, expressionSource) => {
                if (repl.useGlobal) {
                    return vmMod.runInThisContext(statement(source), { filename: file });
                }
                return runSandbox(source, expressionSource === undefined ? source : expressionSource);
            };

            let plainSyntaxValid = true;
            try {
                checkSyntax(code);
            } catch (_) {
                plainSyntaxValid = false;
            }

            let result;
            try {
                result = run(code);
            } catch (caught) {
                // Only a syntax failure of the `{...}` expression wrap is retried.
                // vmCheck must reject the wrapped source first: a runtime
                // SyntaxError already ran user code, and evaluating again would
                // repeat side effects.
                let wrapIsSyntaxError = false;
                if (wrappedCmd && caught instanceof SyntaxErrorCtor) {
                    try {
                        checkSyntax(code);
                    } catch (_) {
                        wrapIsSyntaxError = true;
                    }
                }
                if (wrapIsSyntaxError) {
                    try {
                        result = run(input);
                    } catch (retryError) {
                        err = retryError;
                    }
                } else {
                    err = caught;
                }
                if (
                    !plainSyntaxValid &&
                    err !== null &&
                    err instanceof SyntaxErrorCtor &&
                    containsAwait(code)
                ) {
                    const expressionWrapped =
                        "(async () => { return (" + stringTrim(code) + "\n); })()";
                    const statementWrapped = "(async () => {\n" + code + "\n})()";
                    try {
                        result = run(expressionWrapped);
                        awaitPromise = true;
                        err = null;
                    } catch (_) {
                        try {
                            result = run(statementWrapped);
                            awaitPromise = true;
                            err = null;
                        } catch (_) {
                            // Keep the original syntax error.
                        }
                    }
                }
                if (err !== null && err instanceof SyntaxErrorCtor && isRecoverableError(err, code)) {
                    err = new Recoverable(err);
                }
            }

            if (awaitPromise) {
                promiseThen(result, (value) => cb(null, value), (rejection) => cb(rejection));
                return;
            }
            cb(err, result);
        }

        function defineDefaultCommands(repl) {
            repl.defineCommand("break", {
                help: "Sometimes you get stuck, this gets you out",
                action() {
                    this.clearBufferedCommand();
                    this.displayPrompt();
                },
            });
            repl.defineCommand("clear", {
                help: repl.useGlobal ? "Alias for .break" : "Break, and also clear the local context",
                action() {
                    this.clearBufferedCommand();
                    if (!this.useGlobal) {
                        writeIfOpen(this.output, "Clearing context...\n");
                        this.resetContext();
                    }
                    this.displayPrompt();
                },
            });
            repl.defineCommand("exit", {
                help: "Exit the REPL",
                action() {
                    this.close();
                },
            });
            repl.defineCommand("help", {
                help: "Print this help message",
                action() {
                    const names = objectKeys(this.commands).sort();
                    let longest = 0;
                    for (let index = 0; index < names.length; index++) {
                        if (names[index].length > longest) longest = names[index].length;
                    }
                    for (let index = 0; index < names.length; index++) {
                        const name = names[index];
                        const command = this.commands[name];
                        const spaces = " ".repeat(longest - name.length + 3);
                        writeIfOpen(
                            this.output,
                            "." + name + (command.help ? spaces + command.help : "") + "\n",
                        );
                    }
                    writeIfOpen(
                        this.output,
                        "\nPress Ctrl+C to abort current expression, Ctrl+D to exit the REPL\n",
                    );
                    this.displayPrompt();
                },
            });
            repl.defineCommand("save", {
                help: "Save all evaluated commands in this REPL session to a file",
                action(file) {
                    try {
                        if (file === "") {
                            throw makeNodeError(makeError, "ERR_MISSING_ARGS", "The \"file\" argument must be specified");
                        }
                        const fsMod = deps._getBuiltin("node:fs");
                        fsMod.writeFileSync(file, this.lines.join("\n"), { encoding: "utf8" });
                        writeIfOpen(this.output, "Session saved to: " + file + "\n");
                    } catch (error) {
                        if (ownOpt(error, "code") === "ERR_MISSING_ARGS") {
                            writeIfOpen(this.output, error.message + "\n");
                        } else {
                            writeIfOpen(this.output, "Failed to save: " + file + "\n");
                        }
                    }
                    this.displayPrompt();
                },
            });
            repl.defineCommand("load", {
                help: "Load JS from a file into the REPL session",
                action(file) {
                    try {
                        if (file === "") {
                            throw makeNodeError(makeError, "ERR_MISSING_ARGS", "The \"file\" argument must be specified");
                        }
                        const fsMod = deps._getBuiltin("node:fs");
                        const stats = fsMod.statSync(file);
                        if (stats && typeof stats.isFile === "function" && stats.isFile()) {
                            if (typeof stats.size === "number" && stats.size > MAX_SCRIPT_BYTES) {
                                writeIfOpen(
                                    this.output,
                                    "Failed to load: " + file + " exceeds the maximum size of 1048576 bytes\n",
                                );
                            } else {
                                const data = fsMod.readFileSync(file, { encoding: "utf8" });
                                // Feed the whole file, including an added
                                // trailing newline, while editor mode is on so
                                // `_onEditorLine` buffers it verbatim instead
                                // of parsing dot commands. `_loadingFile`
                                // keeps `.finish`/Ctrl+C/Ctrl+D inside the
                                // file from ending the load early. The empty
                                // write after the finally block flushes the
                                // buffered source for evaluation, and both
                                // flags are guaranteed false even if a write
                                // throws.
                                try {
                                    this.editorMode = true;
                                    this._loadingFile = true;
                                    this.write(data + "\n");
                                } finally {
                                    this._loadingFile = false;
                                    this.editorMode = false;
                                }
                                this.write("\n");
                            }
                        } else {
                            writeIfOpen(this.output, "Failed to load: " + file + " is not a valid file\n");
                        }
                    } catch (error) {
                        if (ownOpt(error, "code") === "ERR_MISSING_ARGS") {
                            writeIfOpen(this.output, error.message + "\n");
                        } else {
                            writeIfOpen(this.output, "Failed to load: " + file + "\n");
                        }
                    }
                    this.displayPrompt();
                },
            });
            if (repl.terminal) {
                repl.defineCommand("editor", {
                    help: "Enter editor mode",
                    action() {
                        this.editorMode = true;
                        Interface.prototype.setPrompt.call(this, "");
                        writeIfOpen(this.output, "// Entering editor mode (Ctrl+D to finish, Ctrl+C to cancel)\n");
                    },
                });
            }
        }

        function defaultCompleter(line, callback) {
            let text = typeof line === "string" ? line : "";
            let hits = [];
            try {
                const keys = reflectOwnKeys(this.context);
                for (let index = 0; index < keys.length && hits.length < 1000; index++) {
                    const key = keys[index];
                    if (typeof key !== "string") continue;
                    if (stringStartsWith(key, text) && hits.indexOf(key) === -1) hits.push(key);
                }
            } catch (_) {
                // A proxy-backed context may reject enumeration.
            }
            const commandNames = objectKeys(this.commands);
            for (let index = 0; index < commandNames.length; index++) {
                const candidate = "." + commandNames[index];
                if (stringStartsWith(candidate, text) && hits.indexOf(candidate) === -1) {
                    hits.push(candidate);
                }
            }
            hits.sort();
            callback(null, [hits, text]);
        }

        function start(prompt, stream, eval_, useGlobal, ignoreUndefined, replMode) {
            return new REPLServerImpl(prompt, stream, eval_, useGlobal, ignoreUndefined, replMode);
        }

        // Node exposes REPLServer as a legacy-callable constructor. Constructing
        // either through `new` or a plain call returns the same class instance.
        function REPLServer(...args) {
            if (new.target && new.target !== REPLServer) {
                return Reflect.construct(REPLServerImpl, args, new.target);
            }
            return Reflect.construct(REPLServerImpl, args, REPLServerImpl);
        }
        REPLServer.prototype = REPLServerImpl.prototype;
        Object.setPrototypeOf(REPLServer, Interface);
        objectDefineProperty(REPLServerImpl.prototype, "constructor", {
            value: REPLServer,
            writable: true,
            configurable: true,
            enumerable: false,
        });

        let replBuiltinLibs = null;
        function getReplBuiltinLibs() {
            if (replBuiltinLibs === null) {
                const moduleMod = deps._getBuiltin("node:module");
                const all = moduleMod.builtinModules;
                replBuiltinLibs = [];
                for (let index = 0; index < all.length; index++) {
                    const name = all[index];
                    if (typeof name !== "string") continue;
                    if (stringStartsWith(name, "node:") || stringStartsWith(name, "_")) continue;
                    replBuiltinLibs.push(name);
                }
            }
            return replBuiltinLibs;
        }
        function setReplBuiltinLibs(value) {
            replBuiltinLibs = value;
        }

        const replModObj = {
            start,
            writer,
            REPLServer,
            REPL_MODE_SLOPPY,
            REPL_MODE_STRICT,
            Recoverable,
            isValidSyntax,
        };
        objectDefineProperty(replModObj, "builtinModules", {
            __proto__: null,
            configurable: true,
            enumerable: false,
            get: getReplBuiltinLibs,
            set: setReplBuiltinLibs,
        });
        objectDefineProperty(replModObj, "_builtinLibs", {
            __proto__: null,
            configurable: true,
            enumerable: false,
            get: getReplBuiltinLibs,
            set: setReplBuiltinLibs,
        });
        replMod = objectFreeze(replModObj);
    }
