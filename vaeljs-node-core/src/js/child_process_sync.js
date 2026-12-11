    // -------------------------------------------------------------------------
    // node:child_process
    // -------------------------------------------------------------------------
    function parseChildArgs(file, argsOrOpts, maybeOpts) {
        const command = assertString(file, "command");
        const args = [];
        let options = objectCreate(null);
        if (argsOrOpts !== undefined && argsOrOpts !== null) {
            if (arrayIsArray(argsOrOpts)) {
                const argCount = argsOrOpts.length;
                if (!numberIsInteger(argCount) || argCount < 0 || argCount > MAX_CHILD_ARGS) {
                    throw new makeRangeError(`args length exceeds maximum (${MAX_CHILD_ARGS})`);
                }
                for (let i = 0; i < argCount; i++) {
                    const a = argsOrOpts[i];
                    if (typeof a !== "string") {
                        throw new makeTypeError("args must be an array of strings");
                    }
                    args[i] = a;
                }
                if (maybeOpts !== undefined && maybeOpts !== null) {
                    if (typeof maybeOpts !== "object") {
                        throw new makeTypeError("options must be an object");
                    }
                    options = maybeOpts;
                }
            } else if (typeof argsOrOpts === "object") {
                options = argsOrOpts;
            } else {
                throw new makeTypeError("args must be an array of strings");
            }
        }
        if (ownOpt(options, "shell")) {
            const err = new makeError("shell execution is disabled in vaeljs");
            defineDataProp(err, "code", "ERR_UNSUPPORTED");
            throw err;
        }
        const stdio = parseStdioOption(options);
        let cwd;
        const rawCwd = ownOpt(options, "cwd");
        if (rawCwd !== undefined) {
            cwd = toFsPath(rawCwd);
        }
        let env;
        let clearEnv = false;
        const rawEnv = ownOpt(options, "env");
        if (rawEnv !== undefined) {
            if (rawEnv === null || typeof rawEnv !== "object") {
                throw new makeTypeError("options.env must be an object");
            }
            const keys = objectKeys(rawEnv);
            if (keys.length > MAX_CHILD_ENV) {
                throw new makeRangeError(`options.env exceeds maximum entries (${MAX_CHILD_ENV})`);
            }
            env = [];
            let envIdx = 0;
            for (let i = 0; i < keys.length; i++) {
                const key = keys[i];
                const val = ownOpt(rawEnv, key);
                if (val !== undefined && val !== null) {
                    env[envIdx++] = [String(key), String(val)];
                }
            }
            // Explicit `options.env` replaces the environment. Do not overlay overrides.
            clearEnv = true;
        } else {
            env = snapshotProcessEnv();
            clearEnv = true;
        }
        let input;
        const rawInput = ownOpt(options, "input");
        if (rawInput !== undefined && rawInput !== null) {
            input = toBytes(rawInput, "utf8");
        }
        let timeoutMs;
        const rawTimeout = ownOpt(options, "timeout");
        if (rawTimeout !== undefined) {
            if (typeof rawTimeout !== "number" || !numberIsFinite(rawTimeout) || rawTimeout < 0) {
                throw new makeRangeError("options.timeout must be a non-negative finite number");
            }
            timeoutMs = mathTrunc(rawTimeout);
        }
        let maxBuffer;
        const rawMaxBuffer = ownOpt(options, "maxBuffer");
        if (rawMaxBuffer !== undefined) {
            if (
                typeof rawMaxBuffer !== "number" ||
                !numberIsFinite(rawMaxBuffer) ||
                rawMaxBuffer < 0 ||
                rawMaxBuffer > MAX_MAX_BUFFER
            ) {
                throw new makeRangeError(
                    `options.maxBuffer must be a non-negative finite number <= ${MAX_MAX_BUFFER}`,
                );
            }
            maxBuffer = mathTrunc(rawMaxBuffer);
        }
        let encoding = null;
        const rawEncoding = ownOpt(options, "encoding");
        if (rawEncoding !== undefined && rawEncoding !== null && rawEncoding !== "buffer") {
            encoding = normalizeEncoding(rawEncoding);
        }
        const nativeOpts = objectCreate(null);
        nativeOpts.cwd = cwd;
        nativeOpts.env = env;
        nativeOpts.clearEnv = clearEnv;
        nativeOpts.input = input;
        nativeOpts.timeoutMs = timeoutMs;
        nativeOpts.maxBuffer = maxBuffer;
        nativeOpts.stdinMode = stdio[0];
        nativeOpts.stdoutMode = stdio[1];
        nativeOpts.stderrMode = stdio[2];
        return {
            command,
            args,
            nativeOpts,
            encoding,
            stdio,
        };
    }

    function unsupportedChild(message) {
        const err = new makeError(message);
        defineDataProp(err, "code", "ERR_UNSUPPORTED");
        throw err;
    }

    function parseStdioSlot(value) {
        if (value === null || value === undefined) return "pipe";
        if (typeof value === "number" || typeof value === "object") {
            unsupportedChild("numeric file descriptors and stream objects are not supported for stdio");
        }
        if (typeof value !== "string") {
            unsupportedChild("stdio must be 'pipe', 'inherit', 'ignore', or a 3-element array");
        }
        if (value === "pipe" || value === "inherit" || value === "ignore") return value;
        if (value === "ipc" || value === "overlapped") {
            unsupportedChild(`stdio mode '${value}' is not supported`);
        }
        unsupportedChild(`stdio mode '${value}' is not supported`);
    }

    function parseStdioOption(options) {
        const raw = ownOpt(options, "stdio");
        if (raw === undefined) return ["pipe", "pipe", "pipe"];
        if (typeof raw === "string") {
            const mode = parseStdioSlot(raw);
            return [mode, mode, mode];
        }
        if (arrayIsArray(raw)) {
            if (raw.length > 3) {
                unsupportedChild("stdio arrays longer than 3 are not supported");
            }
            const out = ["pipe", "pipe", "pipe"];
            for (let i = 0; i < raw.length && i < 3; i++) {
                out[i] = parseStdioSlot(raw[i]);
            }
            return out;
        }
        unsupportedChild("stdio must be 'pipe', 'inherit', 'ignore', or a 3-element array");
    }

    function decodeStdio(bytes, encoding) {
        return encoding === null ? toBuffer(bytes) : host.bufferEncode(bytes, encoding);
    }

    function formatChildError(res, stdout, stderr) {
        let message = res.errorMessage;
        if (!message) {
            if (res.timedOut) {
                message = "Command timed out";
            } else if (res.signal) {
                message = `Command failed with signal ${res.signal}`;
            } else {
                message = `Command failed with exit code ${res.status}`;
            }
        }
        const err = new makeError(message);
        defineDataProp(err, "code", res.errorCode ?? (res.timedOut ? "ETIMEDOUT" : undefined));
        defineDataProp(err, "status", res.status);
        defineDataProp(err, "signal", res.signal);
        defineDataProp(err, "stdout", stdout);
        defineDataProp(err, "stderr", stderr);
        defineDataProp(err, "timedOut", res.timedOut);
        return err;
    }

    function validateExecOptions(command, options) {
        if (options !== undefined && options !== null && (typeof options !== "object" || arrayIsArray(options))) {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "options" argument must be of type object.${formatArgTypeReceived(options)}`,
            );
        }
        return parseChildArgs(command, options);
    }

    const childSyncFields = {
        spawnSync(command, argsOrOpts, maybeOpts) {
            const parsed = parseChildArgs(command, argsOrOpts, maybeOpts);
            const res = host.childSpawnSync(parsed.command, parsed.args, parsed.nativeOpts);
            const stdout = parsed.stdio[1] === "pipe" ? decodeStdio(res.stdout, parsed.encoding) : null;
            const stderr = parsed.stdio[2] === "pipe" ? decodeStdio(res.stderr, parsed.encoding) : null;
            let error;
            if (res.errorCode || res.timedOut) {
                error = formatChildError(res, stdout, stderr);
            }
            return {
                status: res.status,
                signal: res.signal,
                stdout,
                stderr,
                error,
                timedOut: res.timedOut,
            };
        },
        execFileSync(file, argsOrOpts, maybeOpts) {
            const parsed = parseChildArgs(file, argsOrOpts, maybeOpts);
            const res = host.childSpawnSync(parsed.command, parsed.args, parsed.nativeOpts);
            const stdout = parsed.stdio[1] === "pipe" ? decodeStdio(res.stdout, parsed.encoding) : null;
            const stderr = parsed.stdio[2] === "pipe" ? decodeStdio(res.stderr, parsed.encoding) : null;
            if (res.errorCode || res.timedOut || res.status !== 0) {
                throw formatChildError(res, stdout, stderr);
            }
            return stdout;
        },
        execSync(command, options) {
            validateExecOptions(command, options);
            unsupportedChild("shell execution is disabled in vaeljs");
        },
    };

    if (hasAsyncChildProcess) {
        childSyncFields.execFile = function execFile(file, argsOrOptsOrCb, optsOrCb, maybeCb) {
            let argsOrOpts = argsOrOptsOrCb;
            let maybeOpts = optsOrCb;
            let callback = null;
            if (typeof maybeCb === "function") {
                callback = maybeCb;
            } else if (typeof optsOrCb === "function") {
                callback = optsOrCb;
                maybeOpts = undefined;
            } else if (typeof argsOrOptsOrCb === "function") {
                callback = argsOrOptsOrCb;
                argsOrOpts = undefined;
                maybeOpts = undefined;
            }
            const parsed = parseChildArgs(file, argsOrOpts, maybeOpts);
            const promise = host.childExecFileAsync(parsed.command, parsed.args, parsed.nativeOpts)
                .then((res) => {
                    const stdout = parsed.stdio[1] === "pipe" ? decodeStdio(res.stdout, parsed.encoding) : null;
                    const stderr = parsed.stdio[2] === "pipe" ? decodeStdio(res.stderr, parsed.encoding) : null;
                    if (res.errorCode || res.timedOut || res.status !== 0) {
                        throw formatChildError(res, stdout, stderr);
                    }
                    return { stdout, stderr };
                });
            if (callback !== null) {
                promise.then(
                    ({ stdout, stderr }) => callback(null, stdout, stderr),
                    (err) => callback(err, err.stdout ?? "", err.stderr ?? ""),
                );
                return undefined;
            }
            return promise;
        };
    }

    const childProcessMod = childSyncFields;
