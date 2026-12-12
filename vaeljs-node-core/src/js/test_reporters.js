    const testReportersMod = (() => {
        const line = (text) => String(text).replace(/[\r\n]/g, " ");
        const tapName = (text) => line(text).replace(/[\\#]/g, "\\$&");
        const xml = (text) => line(text).replace(/[<>&"']/g, (c) => ({
            "<": "&lt;", ">": "&gt;", "&": "&amp;", '"': "&quot;", "'": "&apos;",
        })[c]);

        async function* tap(source) {
            yield "TAP version 13\n";
            for await (const { type, data } of source) {
                const indent = "    ".repeat(data.nesting ?? 0);
                if (type === "test:start" && data.hasChildren) {
                    yield `${indent}# Subtest: ${tapName(data.name)}\n`;
                } else if (type === "test:pass" || type === "test:fail") {
                    const directive = data.skip !== undefined ? ["SKIP", data.skip]
                        : data.todo !== undefined ? ["TODO", data.todo] : undefined;
                    const annotation = directive ? ` # ${directive[0]}${directive[1] === true ? "" : ` ${line(directive[1])}`}` : "";
                    yield `${indent}${type === "test:pass" ? "ok" : "not ok"} ${data.testNumber} - ${tapName(data.name)}${annotation}\n`;
                    if (type === "test:fail" && data.details?.error) {
                        yield `${indent}  ---\n${indent}  error: ${JSON.stringify(line(data.details.error))}\n${indent}  ...\n`;
                    }
                } else if (type === "test:plan") {
                    yield `${indent}1..${data.count}\n`;
                } else if (type === "test:diagnostic") {
                    yield `${indent}# ${line(data.message)}\n`;
                }
            }
        }

        async function* spec(source) {
            for await (const { type, data } of source) {
                if (type === "test:pass" || type === "test:fail") {
                    const status = data.skip !== undefined ? "SKIP" : data.todo !== undefined ? "TODO"
                        : type === "test:pass" ? "PASS" : "FAIL";
                    yield `${"  ".repeat(data.nesting ?? 0)}${status} ${line(data.name)}\n`;
                } else if (type === "test:diagnostic") yield `${line(data.message)}\n`;
            }
        }

        async function* dot(source) {
            let count = 0;
            for await (const { type, data } of source) {
                if (type !== "test:pass" && type !== "test:fail") continue;
                yield data.skip !== undefined || data.todo !== undefined ? "-" : type === "test:pass" ? "." : "X";
                if (++count % 80 === 0) yield "\n";
            }
            if (count % 80) yield "\n";
        }

        async function* junit(source) {
            yield '<?xml version="1.0" encoding="UTF-8"?>\n<testsuites><testsuite>\n';
            for await (const { type, data } of source) {
                if (type !== "test:pass" && type !== "test:fail") continue;
                const seconds = (data.details?.duration_ms ?? 0) / 1000;
                const skipped = data.skip ?? data.todo;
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
                    for (const fn of file.functions ?? []) yield `FN:${fn.line},${line(fn.name)}\nFNDA:${fn.count},${line(fn.name)}\n`;
                    for (const entry of file.lines ?? []) yield `DA:${entry.line},${entry.count}\n`;
                    for (const branch of file.branches ?? []) yield `BRDA:${branch.line},0,${branch.branch},${branch.count}\n`;
                    yield "end_of_record\n";
                }
            }
        }
        return { tap, spec, dot, junit, lcov };
    })();
