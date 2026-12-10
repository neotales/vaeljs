// Tests for the Node CommonJS -> ESM adapter in `eng/node-compat/adapt.mjs`.
// Run with `bun test eng/node-compat/adapt.test.mjs` or
// `deno test --allow-read --allow-write eng/node-compat/adapt.test.mjs`.

import test from "node:test";
import assert from "node:assert/strict";
import { mkdir, rm, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { adapt } from "./adapt.mjs";

const TEST_DIR = dirname(fileURLToPath(import.meta.url));

const HEADER = "// Adapted from nodejs/node v22.14.0 (5d2feb257bcee090e57900eb51720171a6aa92f3); MIT. Generated — do not edit.";
const SHIM_IMPORTS = [
    'import * as common from "../../../shims/common.mjs";',
    'import * as fixtures from "../../../shims/fixtures.mjs";',
];

function expectedModule(imports, body) {
    return [HEADER, ...SHIM_IMPORTS, ...imports, ...body].join("\n");
}

test("adapts the documented CommonJS subset exactly", () => {
    const source = [
        "'use strict';",
        "const common = require('../common');",
        "const { readFileSync: read, writeFileSync } = require('node:fs');",
        "const tmpdir = require('../common/tmpdir');",
        "read;",
        "writeFileSync;",
        "tmpdir;",
        "common;",
    ].join("\n");

    assert.equal(
        adapt(source, "exact"),
        expectedModule(
            ['import { readFileSync as read, writeFileSync } from "node:fs";'],
            [
                "'use strict';",
                "",
                "",
                "const tmpdir = common.tmpdir;",
                "read;",
                "writeFileSync;",
                "tmpdir;",
                "common;",
            ],
        ),
    );
});

test("rewrites destructured aliases to ESM `as` clauses", () => {
    const output = adapt("const { readFileSync: read } = require('node:fs');\nread;", "alias");
    assert.match(output, /^import \{ readFileSync as read \} from "node:fs";$/m);
    assert.ok(output.includes('import { readFileSync as read } from "node:fs";'));
    assert.ok(output.endsWith("\nread;"));
});

test("rejects require() inside a template literal interpolation", () => {
    assert.throws(
        () => adapt("const s = `${require('node:fs')}`;\ns;", "template-specifier"),
        /unsupported require/,
    );
    assert.throws(
        () => adapt("const s = `${require(dynamicName)}`;\ns;", "template-dynamic"),
        /unsupported require/,
    );
});

test("leaves inert template literal text untouched", () => {
    const output = adapt("const s = `require('node:fs')`;\ns;", "inert-template");
    assert.ok(!output.includes('from "node:fs"'));
    assert.ok(output.includes("`require('node:fs')`"));
});

test("rejects unsupported dynamic require() calls", () => {
    assert.throws(() => adapt("require(dynamicName);", "dynamic"), /unsupported require/);
});

test("produces deterministic output across repeated runs", () => {
    const source = "const fs = require('node:fs');\nfs.readFileSync;";
    assert.equal(adapt(source, "repeat"), adapt(source, "repeat"));
});

test("generated ESM parses, links, and executes against stubbed shims", async () => {
    // Keep the scratch tree beside this test rather than under the OS temp
    // directory: `deno test --allow-read --allow-write` has no env access for
    // `os.tmpdir()`, and it is removed in `finally` either way.
    const root = join(TEST_DIR, `.tmp-adapt-test-${crypto.randomUUID()}`);
    const modulePath = join(root, "vendor", "node", "parallel", "probe.mjs");
    try {
        await mkdir(dirname(modulePath), { recursive: true });
        await mkdir(join(root, "shims"), { recursive: true });
        await writeFile(
            join(root, "shims", "common.mjs"),
            "export const tmpdir = { path: 'stub-tmpdir' };\n",
        );
        await writeFile(join(root, "shims", "fixtures.mjs"), "export const fixturePath = () => 'stub';\n");

        const source = [
            "const common = require('../common');",
            "const { readFileSync: read, writeFileSync } = require('node:fs');",
            "const tmpdir = require('../common/tmpdir');",
            "globalThis.__adaptExecuted = {",
            "  read: typeof read,",
            "  write: typeof writeFileSync,",
            "  tmpdir: tmpdir.path,",
            "  common: typeof common,",
            "};",
        ].join("\n");

        await writeFile(modulePath, adapt(source, "probe.mjs"));

        await import(pathToFileURL(modulePath).href);
        assert.deepEqual(globalThis.__adaptExecuted, {
            read: "function",
            write: "function",
            tmpdir: "stub-tmpdir",
            common: "object",
        });
    } finally {
        delete globalThis.__adaptExecuted;
        await rm(root, { recursive: true, force: true });
    }
});
