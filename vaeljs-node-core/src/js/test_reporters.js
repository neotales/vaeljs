    const testReportersMod = (() => {
        // All string operations go through bootstrap-captured intrinsics
        // (`stringReplace`/`stringReplaceAll` and the `bootProtos` bundle
        // supplied by the lazy-group factory) so guest code replacing
        // `String.prototype.replace`/`repeat` cannot forge TAP lines or
        // break out of XML attributes (NTEST-02).
        const safeCoerce = (text) => {
            try {
                return stringCoerce(text);
            } catch (err) {
                // Only null-prototype objects (no toString/valueOf at all)
                // degrade to the placeholder (SEC-M11); a user-thrown
                // conversion error still propagates so genuine reporter
                // failures surface through the runner failure path.
                let proto;
                try {
                    proto = text !== null && typeof text === "object" ? getPrototypeOf(text) : undefined;
                } catch {
                    proto = undefined;
                }
                if (proto === null) return "[Object: null prototype]";
                throw err;
            }
        };
        const repLine = (text) => stringReplace(safeCoerce(text), /[\x00-\x1f\x7f-\x9f\u2028\u2029]/g, " ");
        const repTapName = (text) => stringReplace(repLine(text), /[\\#]/g, "\\$&");
        const repRepeat = (text, count) => bootProtos.stringRepeatIntrinsic(text, count);
        const xml = (text) => stringReplace(
            repLine(stringReplace(safeCoerce(text), /[\x00-\x08\x0b\x0c\x0e-\x1f\ufffe\uffff]|[\ud800-\udfff]/gu, "")),
            /[<>&"']/g,
            (c) => ({
                "<": "&lt;", ">": "&gt;", "&": "&amp;", '"': "&quot;", "'": "&apos;",
            })[c],
        );
        function integer(value) {
            if (!bootNumberIsSafeInteger(value) || value < 0) {
                throw new RangeError("Reporter fields must be non-negative safe integers");
            }
            return value;
        }
        function nesting(data) {
            const depth = integer(hasOwn(data, "nesting") ? data.nesting ?? 0 : 0);
            if (depth > 1024) throw new RangeError("Reporter nesting limit exceeded");
            return depth;
        }
        const directiveValue = (data, key) => hasOwn(data, key) ? data[key] : undefined;
        function validDuration(data) {
            const raw = data && data.details && typeof data.details === "object"
                ? data.details.duration_ms
                : undefined;
            if (typeof raw !== "number" || !numberIsFinite(raw) || raw < 0) return undefined;
            return raw;
        }
        function commentLines(indent, message) {
            const segments = bootProtos.stringSplitIntrinsic(safeCoerce(message), "\n");
            let out = "";
            const count = segments.length > 0 ? segments.length : 1;
            for (let i = 0; i < count; i++) {
                out += `${indent}# ${repLine(segments[i] ?? "")}\n`;
            }
            return out;
        }
        function secondsText(data) {
            const ms = validDuration(data);
            let text;
            if (ms === undefined || !numberIsFinite(ms)) {
                text = "0.000000";
            } else {
                text = bootProtos.numberToFixedIntrinsic(ms / 1000, 6);
            }
            if (bootProtos.stringRepeatIntrinsic !== undefined) {
                while (text.length > 0 && text[text.length - 1] === "0") text = stringSlice(text, 0, text.length - 1);
                if (text.length > 0 && text[text.length - 1] === ".") text = stringSlice(text, 0, text.length - 1);
            }
            return text;
        }

        async function* tap(source) {
            yield "TAP version 13\n";
            for await (const { type, data } of source) {
                const indent = repRepeat("    ", nesting(data));
                if (type === "test:start") {
                    yield `${indent}# Subtest: ${repTapName(data.name)}\n`;
                } else if (type === "test:pass" || type === "test:fail") {
                    const skip = directiveValue(data, "skip");
                    const todo = directiveValue(data, "todo");
                    const directive = skip !== undefined ? ["SKIP", skip]
                        : todo !== undefined ? ["TODO", todo] : undefined;
                    const annotation = directive ? ` # ${directive[0]}${directive[1] === true ? "" : ` ${repLine(directive[1])}`}` : "";
                    yield `${indent}${type === "test:pass" ? "ok" : "not ok"} ${integer(data.testNumber)} - ${repTapName(data.name)}${annotation}\n`;
                    const duration = validDuration(data);
                    if (type === "test:fail" && data.details?.error) {
                        const failureType = data.details.failureType !== undefined
                            ? `\n${indent}  failureType: ${repLine(data.details.failureType)}`
                            : "";
                        const durationLine = duration !== undefined
                            ? `\n${indent}  duration_ms: ${duration}`
                            : "";
                        yield `${indent}  ---\n${indent}  error: ${JSON.stringify(repLine(data.details.error))}${failureType}${durationLine}\n${indent}  ...\n`;
                    } else if (duration !== undefined) {
                        yield `${indent}  ---\n${indent}  duration_ms: ${duration}\n${indent}  type: 'test'\n${indent}  ...\n`;
                    }
                } else if (type === "test:plan") {
                    yield `${indent}1..${integer(data.count)}\n`;
                } else if (type === "test:diagnostic" || type === "test:log") {
                    yield commentLines(indent, data.message);
                } else if (type === "test:stdout" || type === "test:stderr") {
                    yield commentLines(indent, data.message);
                } else if (type === "test:interrupted") {
                    yield `${indent}Bail out! ${repLine(data.message ?? "")}\n`;
                }
            }
        }

        async function* spec(source) {
            for await (const { type, data } of source) {
                if (type === "test:pass" || type === "test:fail") {
                    const status = directiveValue(data, "skip") !== undefined ? "SKIP"
                        : directiveValue(data, "todo") !== undefined ? "TODO"
                        : type === "test:pass" ? "PASS" : "FAIL";
                    const duration = validDuration(data);
                    const suffix = duration !== undefined ? ` (${duration}ms)` : "";
                    yield `${repRepeat("  ", nesting(data))}${status} ${repLine(data.name)}${suffix}\n`;
                } else if (type === "test:diagnostic" || type === "test:log") yield `${repLine(data.message)}\n`;
                else if (type === "test:stdout" || type === "test:stderr") yield `${repLine(data.message)}\n`;
            }
        }

        async function* dot(source) {
            let count = 0;
            for await (const { type, data } of source) {
                if (type !== "test:pass" && type !== "test:fail") continue;
                // Node's dot reporter prints nothing for skipped/todo tests.
                if (directiveValue(data, "skip") !== undefined || directiveValue(data, "todo") !== undefined) {
                    continue;
                }
                yield type === "test:pass" ? "." : "X";
                if (++count % 80 === 0) yield "\n";
            }
            if (count % 80) yield "\n";
        }

        const JUNIT_MAX_CASES = 100000;

        async function* junit(source) {
            // Buffer cases (bounded) so the suite header can carry accurate
            // counts; `time` values are validated finite/non-negative and
            // formatted with `toFixed(6)` (trailing zeros trimmed) so a
            // custom stream cannot emit `time="NaN"`/`time="Infinity"`
            // (NTEST-30).
            const cases = [];
            let failures = 0;
            let skipped = 0;
            for await (const { type, data } of source) {
                if (type !== "test:pass" && type !== "test:fail") continue;
                if (cases.length >= JUNIT_MAX_CASES) {
                    throw new RangeError("Reporter case limit exceeded");
                }
                const skip = directiveValue(data, "skip");
                const todo = directiveValue(data, "todo");
                const skippedValue = skip !== undefined ? skip : todo;
                let body = "";
                if (skippedValue !== undefined) {
                    skipped++;
                    body = skip !== undefined
                        ? `<skipped message="${xml(skippedValue)}"/>`
                        : `<skipped type="todo" message="${xml(skippedValue)}"/>`;
                } else if (type === "test:fail") {
                    failures++;
                    body = `<failure message="${xml(data.details?.error ?? "Test failed")}"/>`;
                }
                cases[cases.length] = `<testcase name="${xml(data.name)}" time="${xml(secondsText(data))}">${body}</testcase>\n`;
            }
            yield `<?xml version="1.0" encoding="UTF-8"?>\n<testsuites><testsuite tests="${cases.length}" failures="${failures}" skipped="${skipped}">\n`;
            for (let i = 0; i < cases.length; i++) yield cases[i];
            yield "</testsuite></testsuites>\n";
        }

        async function* lcov(source) {
            for await (const { type, data } of source) {
                if (type !== "test:coverage") continue;
                for (const file of data.summary?.files ?? []) {
                    let pathText = repLine(file.path);
                    try {
                        const cwd = processMod && typeof processMod.cwd === "function"
                            ? stringCoerce(processMod.cwd())
                            : "";
                        if (cwd.length > 0 && stringStartsWith(pathText, cwd + "/")) {
                            pathText = stringSlice(pathText, cwd.length + 1);
                        }
                    } catch {
                        // Keep the raw path when cwd is unavailable.
                    }
                    yield `TN:\nSF:${pathText}\n`;
                    const functions = file.functions ?? [];
                    let found = 0;
                    for (const fn of functions) {
                        yield `FN:${integer(fn.line)},${repLine(fn.name)}\nFNDA:${integer(fn.count)},${repLine(fn.name)}\n`;
                        if (fn.count > 0) found++;
                    }
                    const lines = file.lines ?? [];
                    let hit = 0;
                    for (const entry of lines) {
                        yield `DA:${integer(entry.line)},${integer(entry.count)}\n`;
                        if (entry.count > 0) hit++;
                    }
                    const branches = file.branches ?? [];
                    let branchHit = 0;
                    for (const branch of branches) {
                        yield `BRDA:${integer(branch.line)},0,${integer(branch.branch)},${integer(branch.count)}\n`;
                        if (branch.count > 0) branchHit++;
                    }
                    yield `FNF:${functions.length}\nFNH:${found}\n`;
                    yield `LF:${lines.length}\nLH:${hit}\n`;
                    yield `BRF:${branches.length}\nBRH:${branchHit}\n`;
                    yield "end_of_record\n";
                }
            }
        }
        return { tap, spec, dot, junit, lcov };
    })();
