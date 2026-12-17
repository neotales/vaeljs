import test from "vael:test";
import assert from "vael:assert";
import * as dotenvNs from "vael:dotenv";
import {
    DotenvDocument,
    expand,
    load,
    parse,
    parseDocument,
    stringify,
    stringifyDocument,
} from "vael:dotenv";
import * as env from "vael:os/env";

function cleanupKeys(keys: string[]): void {
    for (const k of keys) {
        try {
            env.remove(k);
        } catch {
            // ignore
        }
    }
}

test("vael:dotenv registry and ESM namespace share frozen identity", async () => {
    const list = Vael.getBuiltInModulesList();
    assert.ok(list.includes("vael:dotenv"));
    assert.ok(!list.includes("dotenv"));
    assert.strictEquals(Vael.getBuiltInModule("dotenv"), undefined);

    const reg = Vael.getBuiltInModule("vael:dotenv");
    assert.ok(reg !== undefined && typeof reg === "object" && reg !== null);
    assert.strictEquals(Object.isFrozen(reg), true);
    assert.ok(!Object.prototype.hasOwnProperty.call(dotenvNs, "default"));

    const dyn = await import("vael:dotenv");
    assert.strictEquals(dyn, dotenvNs);
    assert.strictEquals(parse, reg.parse);
    assert.strictEquals(parseDocument, reg.parseDocument);
    assert.strictEquals(DotenvDocument, reg.DotenvDocument);
});

test("parse handles quotes, multiline values, comments, export, and duplicates", () => {
    const raw = [
        "# header",
        "",
        "export NAME='Neo Env' # inline",
        'MULTI="line1',
        'line2"',
        "RAW=`a $B \\n`",
        "SINGLE_ESC='a $B \\n'",
        "DUP=first",
        "DUP=second",
    ].join("\n");

    const parsed = parse(raw);
    assert.equals(parsed, {
        NAME: "Neo Env",
        MULTI: "line1\nline2",
        RAW: "a $B \n",
        SINGLE_ESC: "a $B \\n",
        DUP: "second",
    });
});

test("DotenvDocument preserves structure, supports edits, remove, merge, and invalid lines", () => {
    const raw = "# config\n\nexport A='one' # comment a\nB=two\nbad line\n";
    const doc = parseDocument(raw);

    assert.strictEquals(doc.source, raw);
    assert.strictEquals(doc.length, 5);
    assert.equals(doc.keys(), ["A", "B"]);
    assert.equals(doc.comments(), ["config", "comment a"]);
    assert.strictEquals(doc.has("A"), true);
    assert.strictEquals(doc.get("A"), "one");

    const first = doc.at(0);
    assert.strictEquals(first?.kind, "comment");
    assert.strictEquals(doc.at(99), undefined);
    assert.strictEquals(doc.nodes().length, 5);
    assert.strictEquals(doc.toArray().length, 5);

    const inv = doc.firstInvalid();
    assert.ok(inv !== undefined);
    assert.strictEquals(inv.span.line, 5);

    doc.set("A", "updated");
    assert.strictEquals(doc.get("A"), "updated");
    assert.strictEquals(doc.source, raw);

    assert.strictEquals(doc.remove("A"), true);
    assert.strictEquals(doc.remove("MISSING"), false);
    assert.strictEquals(doc.has("A"), false);
    assert.strictEquals(stringifyDocument(doc), "# config\n\nB=two\nbad line\n");
    assert.strictEquals(stringify(doc), "# config\n\nB=two\nbad line\n");

    // Programmatic construction + merge
    const built = new DotenvDocument()
        .addComment("generated")
        .addBlank()
        .addVariable("HOST", "localhost")
        .addInlineComment("local")
        .addExportedVariable("PORT", "8080");
    assert.strictEquals(
        built.toString(),
        "# generated\n\nHOST=localhost # local\nexport PORT=8080",
    );
    assert.strictEquals(
        built.toExports(),
        "# generated\n\nexport HOST=localhost # local\nexport PORT=8080",
    );

    const extra = new DotenvDocument().addVariable("PORT", "9090").addVariable("TLS", "true");
    built.merge(extra);
    assert.equals(built.toObject(), {
        HOST: "localhost",
        PORT: "9090",
        TLS: "true",
    });

    assert.strictEquals(
        stringify({ A: "plain", B: "has space", C: undefined }),
        "A=plain\nB=has space",
    );
});

test("expand expands against data + vael:os/env without mutating process env unless := stores", () => {
    const hostKey = "VAEL_DOTENV_HOST_KEY";
    const fallbackKey = "VAEL_DOTENV_UNSET_FALLBACK";
    const assignKey = "VAEL_DOTENV_ASSIGNED";
    cleanupKeys([hostKey, fallbackKey, assignKey]);

    try {
        env.set(hostKey, "from-env");
        const input = {
            BASE: "https://${VAEL_DOTENV_HOST_KEY}",
            API: "${BASE}/v1",
            FALLBACK: "${VAEL_DOTENV_UNSET_FALLBACK:-default}",
            STORED: "${VAEL_DOTENV_ASSIGNED:=persisted}",
        };
        const out = expand(input);
        assert.equals(out, {
            BASE: "https://from-env",
            API: "https://from-env/v1",
            FALLBACK: "default",
            STORED: "persisted",
        });

        // Input object not mutated
        assert.strictEquals(input.BASE, "https://${VAEL_DOTENV_HOST_KEY}");
        // :- fallback does NOT mutate process env
        assert.strictEquals(env.has(fallbackKey), false);
        // := explicitly stores
        assert.strictEquals(env.get(assignKey), "persisted");
    } finally {
        cleanupKeys([hostKey, fallbackKey, assignKey]);
    }
});

test("load parses, expands, and writes into vael:os/env respecting override", () => {
    const kExisting = "VAEL_DOTENV_LOAD_EXISTING";
    const kNew = "VAEL_DOTENV_LOAD_NEW";
    const kRef = "VAEL_DOTENV_LOAD_REF";
    cleanupKeys([kExisting, kNew, kRef]);

    try {
        env.set(kExisting, "keep-me");
        const loaded = load(
            `${kExisting}=new-val\n${kNew}=hello\n${kRef}=\${${kNew}}_world\n`,
        );
        assert.equals(loaded, {
            [kExisting]: "new-val",
            [kNew]: "hello",
            [kRef]: "hello_world",
        });
        assert.strictEquals(env.get(kExisting), "keep-me");
        assert.strictEquals(env.get(kNew), "hello");
        assert.strictEquals(env.get(kRef), "hello_world");

        // override: true replaces existing
        load({ [kExisting]: "overridden" }, { override: true });
        assert.strictEquals(env.get(kExisting), "overridden");

        // expand: false skips expansion
        const doc = parseDocument(`${kNew}=literal-\${${kExisting}}\n`);
        const rawLoaded = load(doc, { override: true, expand: false });
        assert.strictEquals(rawLoaded[kNew], `literal-\${${kExisting}}`);
        assert.strictEquals(env.get(kNew), `literal-\${${kExisting}}`);
    } finally {
        cleanupKeys([kExisting, kNew, kRef]);
    }
});
