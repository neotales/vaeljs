    const vmMod = typeof host.vmCheck !== "function" ? undefined : (() => {
        const maxBytes = 1048576;
        const scripts = new makeWeakMap();
        const constants = objectFreeze({
            DONT_CONTEXTIFY: Symbol("DONT_CONTEXTIFY"),
            USE_MAIN_CONTEXT_DEFAULT_LOADER: Symbol("USE_MAIN_CONTEXT_DEFAULT_LOADER"),
        });
        const empty = objectFreeze(objectCreate(null));
        // Captured locally (not all factory shapes pass the shared
        // inheritedOpt helper): the Object.prototype identity at
        // module initialization, used as the dataOpt walk terminus.
        const vmObjectProto = getPrototypeOf({});
        const invalid = (name) => makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `Invalid ${name}`);
        const range = (name) => makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `${name} exceeds the VM limit`);
        const unsupported = (feature) => makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", `${feature} is not supported by node:vm`);
        const isObject = (value) => value !== null && (typeof value === "object" || typeof value === "function");
        // Node's validateObject-style check for options/sandboxes/contexts:
        // functions are rejected (NVM-08). `isObject` above is retained only
        // for prototype-chain walking in dataOpt.
        const isObjectValue = (value) => value !== null && typeof value === "object";

        function dataOpt(obj, key) {
            let cur = obj;
            let depth = 0;
            const seen = [];
            // Stop before Object.prototype (matching inheritedOpt), so a
            // polluted Object.prototype cannot inject VM options.
            while (cur !== null && cur !== vmObjectProto
                && (typeof cur === "object" || typeof cur === "function")) {
                if (depth >= 64) {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_TYPE",
                        "Invalid options: prototype chain exceeds maximum depth",
                    );
                }
                for (let i = 0; i < seen.length; i++) {
                    if (seen[i] === cur) {
                        throw makeNodeError(
                            makeTypeError,
                            "ERR_INVALID_ARG_TYPE",
                            "Invalid options: prototype chain contains a cycle",
                        );
                    }
                }
                defineDataProp(seen, seen.length, cur);
                depth += 1;
                // Fail closed: descriptor/prototype traps that throw must
                // propagate instead of silently dropping security options.
                const desc = getOwnPropertyDescriptor(cur, key);
                if (desc !== undefined) {
                    // Honor inherited data properties (Node parity) but never
                    // invoke accessors for security-relevant options.
                    if (hasOwn(desc, "value")) return desc.value;
                    return undefined;
                }
                cur = getPrototypeOf(cur);
            }
            return undefined;
        }

        function opts(value, name = "options") {
            if (value === undefined) return empty;
            if (!isObjectValue(value)) throw invalid(name);
            return value;
        }

        function bytes(value, name, limit) {
            if (typeof value !== "string") throw invalid(name);
            if (value.length > limit) throw range(name);
            let size = 0;
            for (let index = 0; index < value.length; index++) {
                const unit = bootStringCharCodeAt(value, index);
                size += unit < 0x80 ? 1 : unit < 0x800 ? 2 : 3;
                if (unit >= 0xd800 && unit <= 0xdbff) {
                    const next = bootStringCharCodeAt(value, index + 1);
                    if (next >= 0xdc00 && next <= 0xdfff) {
                        size++;
                        index++;
                    }
                }
                if (size > limit) throw range(name);
            }
            return size;
        }

        function integer(value, name, min, max) {
            if (typeof value !== "number") throw invalid(name);
            if (!numberIsInteger(value) || value < min || value > max) throw range(name);
            return value;
        }

        function flag(value, name) {
            if (value !== undefined && typeof value !== "boolean") throw invalid(name);
            return value;
        }

        function origin(options) {
            const filename = dataOpt(options, "filename");
            const line = dataOpt(options, "lineOffset");
            const column = dataOpt(options, "columnOffset");
            const display = flag(dataOpt(options, "displayErrors"), "displayErrors");
            const hook = dataOpt(options, "importModuleDynamically");
            if (hook !== undefined && hook !== constants.USE_MAIN_CONTEXT_DEFAULT_LOADER) {
                throw unsupported("Custom dynamic import callbacks");
            }
            if (filename !== undefined) bytes(filename, "filename", 4096);
            return {
                __proto__: null,
                filename: filename === undefined ? "evalmachine.<anonymous>" : filename,
                line: line === undefined ? 0 : integer(line, "lineOffset", -2147483648, 2147483647),
                column: column === undefined ? 0 : integer(column, "columnOffset", -2147483648, 2147483647),
                display: display !== false,
            };
        }

        function execution(options) {
            const timeout = dataOpt(options, "timeout");
            const display = flag(dataOpt(options, "displayErrors"), "displayErrors");
            // breakOnSigint is honored by the host interrupt plumbing
            // (ERR_SCRIPT_EXECUTION_INTERRUPTED). On Lite wasm32
            // builds the host has no OS SIGINT subscription and fails
            // closed with ERR_NOT_IMPLEMENTED instead of running
            // uninterruptible (a failed subscription does the same).
            const sigint = flag(dataOpt(options, "breakOnSigint"), "breakOnSigint") === true;
            return {
                __proto__: null,
                timeout: timeout === undefined ? 0 : integer(timeout, "timeout", 1, 4294967295),
                display,
                sigint,
            };
        }

        function contextOptions(options, run) {
            const name = dataOpt(options, run ? "contextName" : "name");
            const origin = dataOpt(options, run ? "contextOrigin" : "origin");
            const generation = opts(dataOpt(options, run ? "contextCodeGeneration" : "codeGeneration"), "codeGeneration");
            if (name !== undefined) bytes(name, "name", 4096);
            if (origin !== undefined) bytes(origin, "origin", 4096);
            const strings = flag(dataOpt(generation, "strings"), "strings");
            const wasm = flag(dataOpt(generation, "wasm"), "wasm");
            if (strings === false || wasm === false) throw unsupported("Disabled code generation");
            const microtaskMode = dataOpt(options, "microtaskMode");
            if (microtaskMode === "afterEvaluate") throw unsupported("microtaskMode afterEvaluate");
            if (microtaskMode !== undefined) throw invalid("microtaskMode");
            return { __proto__: null, name: name ?? "", origin: origin ?? "" };
        }

        function isContext(value) {
            if (!isObjectValue(value)) throw invalid("context");
            return typeof host.vmIsContext === "function" && host.vmIsContext(value);
        }

        function create(sandbox, options, run) {
            if (sandbox === undefined) sandbox = {};
            if (sandbox !== constants.DONT_CONTEXTIFY && !isObjectValue(sandbox)) throw invalid("sandbox");
            if (typeof host.vmCreate !== "function") throw unsupported("Cross-realm contexts on V8");
            const metadata = contextOptions(options, run);
            if (sandbox !== constants.DONT_CONTEXTIFY && isContext(sandbox)) return sandbox;
            return host.vmCreate(sandbox === constants.DONT_CONTEXTIFY ? null : sandbox,
                metadata.name, metadata.origin);
        }

        function createContext(sandbox, options) {
            return create(sandbox, opts(options), false);
        }

        function target(context) {
            // Node rejects functions as contexts on every engine (NVM-08);
            // check that before the V8 guest-realm capability gate so the
            // error code matches Node on V8 too.
            if (typeof context === "function") throw invalid("context");
            if (typeof host.vmCreate !== "function") throw unsupported("Cross-realm contexts on V8");
            if (!isContext(context)) throw invalid("contextified sandbox");
            return context;
        }

        function checkedScript(receiver) {
            const script = weakMapGet(scripts, receiver);
            if (script === undefined) throw invalid("Script receiver");
            return script;
        }

        function runScript(script, context, run) {
            return host.vmRun(script.code, script.filename,
                [script.line, script.column, run.display ?? script.display], context, run.timeout,
                run.sigint === true);
        }

        class Script {
            constructor(code, options) {
                bytes(code, "code", maxBytes);
                options = typeof options === "string" ? { __proto__: null, filename: options } : opts(options);
                const script = origin(options);
                script.code = code;
                host.vmCheck(code, script.filename, [script.line, script.column, script.display]);
                weakMapSet(scripts, this, script);
                if (dataOpt(options, "cachedData") !== undefined) defineDataProp(this, "cachedDataRejected", true);
            }
            runInThisContext(options) {
                return runScript(checkedScript(this), null, execution(opts(options)));
            }
            runInContext(context, options) {
                return runScript(checkedScript(this), target(context), execution(opts(options)));
            }
            runInNewContext(sandbox, options) {
                const script = checkedScript(this);
                options = opts(options);
                const run = execution(options);
                return runScript(script, create(sandbox, options, true), run);
            }
            createCachedData() {
                checkedScript(this);
                return toBuffer(new makeUint8Array(0));
            }
        }

        function createScript(code, options) {
            return new Script(code, options);
        }
        // One-shot helpers compile exactly once (NVM-10): they validate the
        // same options a Script would, then hand the source straight to
        // vmRun instead of constructing a Script (which eagerly compiles
        // via vmCheck) and compiling again at run time. Script instances
        // keep their eager constructor compile, matching Node.
        function runOnce(code, options, context) {
            bytes(code, "code", maxBytes);
            const optsObj = typeof options === "string"
                ? { __proto__: null, filename: options }
                : opts(options);
            const script = origin(optsObj);
            const run = execution(optsObj);
            return host.vmRun(code, script.filename,
                [script.line, script.column, run.display ?? script.display],
                context, run.timeout, run.sigint);
        }
        function runInThisContext(code, options) {
            return runOnce(code, options, null);
        }
        function runInContext(code, context, options) {
            return runOnce(code, options, target(context));
        }
        function runInNewContext(code, sandbox, options) {
            bytes(code, "code", maxBytes);
            const optsObj = typeof options === "string" ? empty : opts(options);
            const run = execution(optsObj);
            const script = origin(typeof options === "string"
                ? { __proto__: null, filename: options }
                : optsObj);
            const targetContext = create(sandbox, optsObj, true);
            return host.vmRun(code, script.filename,
                [script.line, script.column, run.display ?? script.display],
                targetContext, run.timeout, run.sigint);
        }

        function compileFunction(body, params = [], options) {
            let size = bytes(body, "code", maxBytes);
            if (!arrayIsArray(params)) throw invalid("params");
            const count = integer(params.length, "params length", 0, 256);
            const args = [];
            for (let index = 0; index < count; index++) {
                const name = ownOpt(params, index);
                size += bytes(name, "parameter", maxBytes - size);
                // Engines validate identifier syntax again when they bind the parameters.
                if (!vmSimpleIdentifier(name)) throw new bootProtos.cloneErrorCtors.SyntaxError("Expected a simple parameter identifier");
                defineDataProp(args, index, name);
            }
            options = opts(options);
            const script = origin(options);
            const parsingContext = dataOpt(options, "parsingContext");
            const context = parsingContext === undefined ? null : target(parsingContext);
            const extensions = dataOpt(options, "contextExtensions");
            const layers = [];
            if (extensions !== undefined) {
                if (!arrayIsArray(extensions)) throw invalid("contextExtensions");
                const count = integer(extensions.length, "contextExtensions length", 0, 256);
                for (let index = 0; index < count; index++) {
                    // Own-data descriptor check only: an inherited or
                    // accessor element (e.g. installed on
                    // Array.prototype) is never invoked or honored.
                    const desc = getOwnPropertyDescriptor(extensions, index);
                    if (desc === undefined || !hasOwn(desc, "value")) throw invalid("context extension");
                    const layer = desc.value;
                    if (!isObjectValue(layer)) throw invalid("context extension");
                    defineDataProp(layers, index, layer);
                }
                if (count && typeof host.vmCreate === "function") throw unsupported("contextExtensions on QuickJS");
            }
            return host.vmCompileFunction(body, script.filename, [script.line, script.column, script.display], context, args, layers);
        }

        // Node exposes vm.measureMemory; neither engine can attribute heap
        // usage to individual contexts yet, so fail explicitly instead of
        // returning invented numbers (NVM-09).
        async function measureMemory() {
            throw unsupported("vm.measureMemory");
        }

        return { Script, createScript, createContext, isContext, runInContext, runInNewContext,
            runInThisContext, compileFunction, measureMemory, constants };
    })();
