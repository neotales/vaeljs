#!/usr/bin/env -S bun run
/**
 * Deterministic adapter for eligible Node v22.14.0 CommonJS `test/parallel/*`
 * tests.
 *
 * Usage:
 *   bun eng/node-compat/adapt.mjs <upstream-file> <destination>
 *   deno run --allow-read --allow-write eng/node-compat/adapt.mjs <upstream-file> <destination>
 *   bun eng/node-compat/adapt.mjs --self-test
 *   deno run --allow-read --allow-write eng/node-compat/adapt.mjs --self-test
 *
 * Adapted files live in `tests/node_compat/vendor/node/parallel/`, so the
 * generated `../../../shims/common.mjs` and `../../../shims/fixtures.mjs`
 * imports resolve from the destination layout.
 */

import assert from "node:assert/strict";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { basename, dirname, resolve } from "node:path";

const commit = "5d2feb257bcee090e57900eb51720171a6aa92f3";
const HEADER = `// Adapted from nodejs/node v22.14.0 (${commit}); MIT. Generated — do not edit.`;

/**
 * Mark source positions that are actual code, so require-like text inside
 * comments, strings, and template literal *text* is never rewritten.
 *
 * Template literal `${ ... }` interpolations are executable code, so they are
 * scanned recursively: a `require()` inside `${require('node:fs')}` stays
 * visible to the rejection checks instead of being masked with the inert text
 * around it.
 *
 * @param {string} source Source text.
 * @returns {boolean[]} `true` for each code position.
 */
function buildCodeMask(source) {
    const mask = new Array(source.length).fill(true);
    const length = source.length;

    /** Mask `[start, end)` as inert (non-code). */
    function maskRange(start, end) {
        for (let k = start; k < end && k < length; k++) mask[k] = false;
    }

    /** Mask one quoted string starting at `index`; return the index after it. */
    function skipQuoted(index, quote) {
        const start = index;
        index++;
        while (index < length) {
            if (source[index] === "\\") {
                index += 2;
                continue;
            }
            if (source[index] === quote) {
                index++;
                break;
            }
            index++;
        }
        maskRange(start, index);
        return index;
    }

    /**
     * Mask a template literal starting at `index`; interpolations are scanned
     * as code. Returns the index after the closing backtick.
     */
    function skipTemplate(index) {
        let textStart = index;
        index++;
        while (index < length) {
            if (source[index] === "\\") {
                index += 2;
                continue;
            }
            if (source[index] === "`") {
                index++;
                maskRange(textStart, index);
                return index;
            }
            if (source[index] === "$" && source[index + 1] === "{") {
                maskRange(textStart, index + 2);
                index = scanCode(index + 2, true);
                textStart = index;
                continue;
            }
            index++;
        }
        maskRange(textStart, index);
        return index;
    }

    /**
     * Scan code from `start`. When `stopAtTemplateBrace` is set, stop after the
     * `}` that closes the enclosing `${ ... }` expression.
     */
    function scanCode(start, stopAtTemplateBrace) {
        let index = start;
        let braceDepth = 0;
        while (index < length) {
            const ch = source[index];
            const next = source[index + 1];
            if (ch === "/" && next === "/") {
                const commentStart = index;
                while (index < length && source[index] !== "\n") index++;
                maskRange(commentStart, index);
                continue;
            }
            if (ch === "/" && next === "*") {
                const commentStart = index;
                index += 2;
                while (index < length && !(source[index] === "*" && source[index + 1] === "/")) index++;
                if (index < length) index += 2;
                maskRange(commentStart, index);
                continue;
            }
            if (ch === '"' || ch === "'") {
                index = skipQuoted(index, ch);
                continue;
            }
            if (ch === "`") {
                index = skipTemplate(index);
                continue;
            }
            if (stopAtTemplateBrace) {
                if (ch === "{") {
                    braceDepth++;
                } else if (ch === "}") {
                    if (braceDepth === 0) {
                        maskRange(index, index + 1);
                        return index + 1;
                    }
                    braceDepth--;
                }
            }
            index++;
        }
        return index;
    }

    scanCode(0, false);
    return mask;
}

function replaceCode(source, pattern, replacer) {
    const mask = buildCodeMask(source);
    return source.replace(pattern, (...args) => {
        const match = args[0];
        const offset = args[args.length - 2];
        // The match may contain the quoted specifier, so only the opening
        // declaration/call position must be code. A require-like sequence
        // wholly inside a comment or string starts on a masked position.
        if (!mask[offset]) return match;
        return replacer(...args);
    });
}

function hasCodePattern(source, pattern) {
    const mask = buildCodeMask(source);
    const flags = pattern.flags.includes("g") ? pattern.flags : `${pattern.flags}g`;
    const re = new RegExp(pattern.source, flags);
    let match;
    while ((match = re.exec(source)) !== null) {
        // Only the start of the match must be code: a call's argument may be an
        // inert string literal (`require('node:fs')`) or a template expression.
        if (mask[match.index]) return true;
    }
    return false;
}

/** Split `text` at top-level occurrences of `delimiter`. */
function splitTopLevel(text, delimiter) {
    const parts = [];
    let current = "";
    let depth = 0;
    let quote = null;
    for (let i = 0; i < text.length; i++) {
        const ch = text[i];
        if (quote !== null) {
            current += ch;
            if (ch === "\\") {
                if (i + 1 < text.length) current += text[++i];
            } else if (ch === quote) {
                quote = null;
            }
            continue;
        }
        if (ch === '"' || ch === "'" || ch === "`") {
            quote = ch;
            current += ch;
        } else if (ch === "{" || ch === "[" || ch === "(") {
            depth++;
            current += ch;
        } else if (ch === "}" || ch === "]" || ch === ")") {
            depth--;
            current += ch;
        } else if (ch === delimiter && depth === 0) {
            parts.push(current);
            current = "";
        } else {
            current += ch;
        }
    }
    parts.push(current);
    return parts;
}

/** Translate one CommonJS destructuring pattern to an ESM import clause list. */
function parseBindings(text, name) {
    const clauses = [];
    for (const raw of splitTopLevel(text, ",")) {
        const part = raw.trim();
        if (part === "") continue;
        if (part.startsWith("...")) {
            throw new Error(`${name}: unsupported destructuring rest element`);
        }
        if (part.startsWith("[") || part.includes("{") || part.includes("[") || part.includes("]")) {
            throw new Error(`${name}: unsupported nested/computed destructuring pattern: ${part}`);
        }
        if (part.includes("=")) {
            throw new Error(`${name}: unsupported destructuring default value: ${part}`);
        }
        const alias = /^([A-Za-z_$][\w$]*)\s*:\s*([A-Za-z_$][\w$]*)$/.exec(part);
        if (alias !== null) {
            clauses.push(`${alias[1]} as ${alias[2]}`);
            continue;
        }
        if (/^[A-Za-z_$][\w$]*$/.test(part)) {
            clauses.push(part);
            continue;
        }
        throw new Error(`${name}: unsupported destructuring pattern: ${part}`);
    }
    if (clauses.length === 0) throw new Error(`${name}: empty destructuring pattern`);
    return clauses;
}

function normaliseSpecifier(specifier, name) {
    if (specifier.startsWith(".") || specifier.startsWith("/")) {
        throw new Error(`${name}: unsupported relative require specifier ${JSON.stringify(specifier)}`);
    }
    return `node:${specifier.replace(/^node:/, "")}`;
}

/**
 * Convert a restricted upstream CommonJS test into the repository's ESM shim
 * form. Unsupported binding forms are rejected before any output is written.
 *
 * @param {string} source Upstream CommonJS test source.
 * @param {string} name Human-readable input name for diagnostics.
 * @returns {string} Generated deterministic ESM source.
 */
export function adapt(source, name) {
    let body = source.replace(/^#!.*\n/, "");
    const imports = [];

    body = replaceCode(body, /(?:const|let|var)\s+common\s*=\s*require\(['"]\.\.\/common['"]\);?/g, () => "");
    body = replaceCode(body, /(?:const|let|var)\s+fixtures\s*=\s*require\(['"]\.\.\/common\/fixtures['"]\);?/g, () => "");
    body = replaceCode(
        body,
        /(?:const|let|var)\s+tmpdir\s*=\s*require\(['"]\.\.\/common\/tmpdir['"]\);?/g,
        () => "const tmpdir = common.tmpdir;",
    );

    body = replaceCode(
        body,
        /(?:const|let|var)\s+\{([\s\S]*?)\}\s*=\s*require\(['"]([^'"]+)['"]\);?/g,
        (_match, names, specifier) => {
            const spec = normaliseSpecifier(specifier, name);
            imports.push(`import { ${parseBindings(names, name).join(", ")} } from ${JSON.stringify(spec)};`);
            return "";
        },
    );

    body = replaceCode(
        body,
        /(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*=\s*require\(['"]([^'"]+)['"]\);?/g,
        (_match, local, specifier) => {
            const spec = normaliseSpecifier(specifier, name);
            imports.push(`import ${local} from ${JSON.stringify(spec)};`);
            return "";
        },
    );

    body = replaceCode(body, /require\(['"]\.\.\/common\/tmpdir['"]\)/g, () => "common.tmpdir");
    body = replaceCode(body, /require\(['"]\.\.\/common\/fixtures['"]\)/g, () => "fixtures");
    body = replaceCode(body, /require\(['"]\.\.\/common['"]\)/g, () => "common");

    if (hasCodePattern(body, /\brequire\s*\(/)) {
        throw new Error(`${name}: unsupported require() remains`);
    }

    return (
        [
            HEADER,
            'import * as common from "../../../shims/common.mjs";',
            'import * as fixtures from "../../../shims/fixtures.mjs";',
        ].join("\n") +
        "\n" +
        imports.join("\n") +
        "\n" +
        body
    );
}

function assertImportSyntax(line) {
    if (/^import \* as [A-Za-z_$][\w$]* from "[^"]+";$/.test(line)) return;
    if (/^import [A-Za-z_$][\w$]* from "[^"]+";$/.test(line)) return;
    const named = /^import \{ (.+) \} from "[^"]+";$/.exec(line);
    assert.ok(named !== null, `invalid generated import line: ${line}`);
    for (const clause of splitTopLevel(named[1], ",")) {
        assert.match(
            clause.trim(),
            /^[A-Za-z_$][\w$]*(?: as [A-Za-z_$][\w$]*)?$/,
            `invalid generated import clause: ${clause.trim()}`,
        );
    }
}

/** Parse the generated module without executing it. */
function validateModule(source) {
    const body = [];
    for (const line of source.split("\n")) {
        if (line.startsWith("import ")) assertImportSyntax(line);
        else body.push(line);
    }
    const text = body.join("\n");
    assert.ok(!hasCodePattern(text, /\brequire\s*\(/), "generated module still contains require()");
    new (Object.getPrototypeOf(async function () {}).constructor)(text);
}

const SELF_TEST_INPUT = [
    "'use strict';",
    "const common = require('../common');",
    "const { readFileSync: read, writeFileSync } = require('node:fs');",
    "const tmpdir = require('../common/tmpdir');",
    "read;",
    "writeFileSync;",
    "tmpdir;",
    "common;",
].join("\n");

const SELF_TEST_EXPECTED = [
    HEADER,
    'import * as common from "../../../shims/common.mjs";',
    'import * as fixtures from "../../../shims/fixtures.mjs";',
    'import { readFileSync as read, writeFileSync } from "node:fs";',
    "'use strict';",
    "",
    "",
    "const tmpdir = common.tmpdir;",
    "read;",
    "writeFileSync;",
    "tmpdir;",
    "common;",
].join("\n");

/** Exercise exact output, parsing, rejection, and repeatability. */
async function selfTest() {
    const first = adapt(SELF_TEST_INPUT, "self-test");
    const second = adapt(SELF_TEST_INPUT, "self-test");
    assert.equal(first, SELF_TEST_EXPECTED, "adapter output must match the exact documented form");
    assert.equal(second, first, "adapter output must be repeatable");
    validateModule(first);

    const defaultImport = adapt("const fs = require('node:fs');\nfs;", "default-import");
    assert.match(defaultImport, /import fs from "node:fs";/);
    validateModule(defaultImport);

    const protectedSource = "// require('node:fs')\nconst label = \"require('node:fs')\";\nlabel;";
    const protectedOutput = adapt(protectedSource, "protected");
    assert.ok(!protectedOutput.includes('from "node:fs"'), "comments and strings must not be transformed");
    assert.ok(protectedOutput.includes("// require('node:fs')"));
    assert.ok(protectedOutput.includes("\"require('node:fs')\""));

    const inertTemplate = "const label = `require('node:fs')`;\nlabel;";
    const inertTemplateOutput = adapt(inertTemplate, "inert-template");
    assert.ok(!inertTemplateOutput.includes('from "node:fs"'), "template literal text must not be transformed");

    for (const [label, source] of [
        ["nested", "const { a: { b } } = require('node:fs');"],
        ["computed", "const { [key]: value } = require('node:fs');"],
        ["rest", "const { ...rest } = require('node:fs');"],
        ["default", "const { a = 1 } = require('node:fs');"],
    ]) {
        assert.throws(() => adapt(source, label), /unsupported/, `expected ${label} to be rejected`);
    }
    assert.throws(() => adapt("const x = require('./local');", "relative"), /unsupported relative require/);
    assert.throws(() => adapt("require(dynamicName);", "dynamic"), /unsupported require/);
    assert.throws(
        () => adapt("const s = `${require('node:fs')}`;\ns;", "template-specifier"),
        /unsupported require/,
        "require() inside a template interpolation must be rejected",
    );
    assert.throws(
        () => adapt("const s = `${require(dynamicName)}`;\ns;", "template-dynamic"),
        /unsupported require/,
        "dynamic require() inside a template interpolation must be rejected",
    );

    console.log("adapter self-test passed");
}

if (import.meta.main) {
    if (process.argv.includes("--self-test")) {
        await selfTest();
    } else if (process.argv.length > 2) {
        const [input, output] = process.argv.slice(2);
        const source = await readFile(input, "utf8");
        const generated = adapt(source, basename(input));
        await mkdir(dirname(resolve(output)), { recursive: true });
        await writeFile(output, generated);
    } else {
        console.log("usage: bun eng/node-compat/adapt.mjs <upstream-file> <destination>");
        console.log("       bun eng/node-compat/adapt.mjs --self-test");
    }
}
