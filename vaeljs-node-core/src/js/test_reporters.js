    const testReportersMod = (() => {
        const line = (text) => String(text).replace(/[\x00-\x1f\x7f-\x9f\u2028\u2029]/g, " ");
        const tapName = (text) => line(text).replace(/[\\#]/g, "\\$&");
        const xml = (text) => line(String(text).replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\ufffe\uffff]|[\ud800-\udfff]/gu, ""))
            .replace(/[<>&"']/g, (c) => ({
            "<": "&lt;", ">": "&gt;", "&": "&amp;", '"': "&quot;", "'": "&apos;",
        })[c]);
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

        async function* tap(source) {
            yield "TAP version 13\n";
            for await (const { type, data } of source) {
                const indent = "    ".repeat(nesting(data));
                if (type === "test:start" && data.hasChildren) {
                    yield `${indent}# Subtest: ${tapName(data.name)}\n`;
                } else if (type === "test:pass" || type === "test:fail") {
                    const skip = directiveValue(data, "skip");
                    const todo = directiveValue(data, "todo");
                    const directive = skip !== undefined ? ["SKIP", skip]
                        : todo !== undefined ? ["TODO", todo] : undefined;
                    const annotation = directive ? ` # ${directive[0]}${directive[1] === true ? "" : ` ${line(directive[1])}`}` : "";
                    yield `${indent}${type === "test:pass" ? "ok" : "not ok"} ${integer(data.testNumber)} - ${tapName(data.name)}${annotation}\n`;
                    if (type === "test:fail" && data.details?.error) {
                        yield `${indent}  ---\n${indent}  error: ${JSON.stringify(line(data.details.error))}\n${indent}  ...\n`;
                    }
                } else if (type === "test:plan") {
                    yield `${indent}1..${integer(data.count)}\n`;
                } else if (type === "test:diagnostic") {
                    yield `${indent}# ${line(data.message)}\n`;
                }
            }
        }

        async function* spec(source) {
            for await (const { type, data } of source) {
                if (type === "test:pass" || type === "test:fail") {
                    const status = directiveValue(data, "skip") !== undefined ? "SKIP"
                        : directiveValue(data, "todo") !== undefined ? "TODO"
                        : type === "test:pass" ? "PASS" : "FAIL";
                    yield `${"  ".repeat(nesting(data))}${status} ${line(data.name)}\n`;
                } else if (type === "test:diagnostic") yield `${line(data.message)}\n`;
            }
        }

        async function* dot(source) {
            let count = 0;
            for await (const { type, data } of source) {
                if (type !== "test:pass" && type !== "test:fail") continue;
                yield directiveValue(data, "skip") !== undefined || directiveValue(data, "todo") !== undefined
                    ? "-" : type === "test:pass" ? "." : "X";
                if (++count % 80 === 0) yield "\n";
            }
            if (count % 80) yield "\n";
        }

        async function* junit(source) {
            yield '<?xml version="1.0" encoding="UTF-8"?>\n<testsuites><testsuite>\n';
            for await (const { type, data } of source) {
                if (type !== "test:pass" && type !== "test:fail") continue;
                const seconds = (data.details?.duration_ms ?? 0) / 1000;
                const skipped = directiveValue(data, "skip") ?? directiveValue(data, "todo");
                const body = skipped !== undefined ? `<skipped message="${xml(skipped)}"/>`
                    : type === "test:fail" ? `<failure message="${xml(data.details?.error ?? "Test failed")}"/>` : "";
                yield `<testcase name="${xml(data.name)}" time="${seconds}">${body}</testcase>\n`;
            }
            yield "</testsuite></testsuites>\n";
        }

        async function* lcov(source) {
            for await (const { type, data } of source) {
                if (type !== "test:coverage") continue;
                for (const file of data.summary?.files ?? []) {
                    yield `TN:\nSF:${line(file.path)}\n`;
                    for (const fn of file.functions ?? []) yield `FN:${integer(fn.line)},${line(fn.name)}\nFNDA:${integer(fn.count)},${line(fn.name)}\n`;
                    for (const entry of file.lines ?? []) yield `DA:${integer(entry.line)},${integer(entry.count)}\n`;
                    for (const branch of file.branches ?? []) yield `BRDA:${integer(branch.line)},0,${integer(branch.branch)},${integer(branch.count)}\n`;
                    yield "end_of_record\n";
                }
            }
        }
        return { tap, spec, dot, junit, lcov };
    })();
