// Audit Batch 7B-2 regression coverage for node:sea (NSEA-01..10) and
// node:sqlite (NSQL-01..16). SEA bundle behaviour that needs an injected
// bundle (copy isolation, 64 MiB pre-checks, worker inheritance) is covered
// by the Rust suites in vaeljs-core/vaeljs-lite-core; this file covers the
// behaviours reachable from a plain vjs/vjs-lite process on both engines.
import test from "vael:test";
import { equals, ok, strictEquals } from "vael:assert";

import seaDefault, { getAsset, getAssetAsBlob, getRawAsset, isSea } from "node:sea";
import { DatabaseSync, backup } from "node:sqlite";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const throwsMatch = (fn, predicate) => {
    let error;
    try {
        fn();
    } catch (caught) {
        error = caught;
    }
    ok(error !== undefined, "expected the function to throw");
    ok(predicate(error), `unexpected error: ${error && error.message} (${error && error.code})`);
    return error;
};

test("NSEA-07/09: sea accessors resolve the asset before options; module is extensible", () => {
    strictEquals(isSea(), false);
    // Asset resolution precedes options conversion (Node order): malformed
    // or null options still report the non-SEA error first.
    for (const options of [1, null]) {
        const error = throwsMatch(
            () => getAssetAsBlob("key", options),
            (caught) => caught instanceof Error,
        );
        strictEquals(error.code, "ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION");
    }
    // Key type is still validated before anything else.
    throwsMatch(
        () => getAssetAsBlob(1),
        (error) => error.code === "ERR_INVALID_ARG_TYPE",
    );
    throwsMatch(
        () => getAsset("key", 1),
        (error) => error.code === "ERR_INVALID_ARG_TYPE",
    );
    throwsMatch(
        () => getAsset("key", "utf-8"),
        (error) => error.code === "ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION",
    );
    throwsMatch(
        () => getRawAsset(null),
        (error) => error.code === "ERR_INVALID_ARG_TYPE",
    );

    // NSEA-09: Node-parity extensible module object with writable bindings.
    strictEquals(Object.isExtensible(seaDefault), true);
    const descriptor = Object.getOwnPropertyDescriptor(seaDefault, "getAsset");
    strictEquals(descriptor.writable, true);
    strictEquals(descriptor.configurable, true);
    const original = seaDefault.getAsset;
    seaDefault.getAsset = () => "stubbed";
    strictEquals(seaDefault.getAsset(), "stubbed");
    // The named import binding is unaffected by stubbing the object.
    throwsMatch(
        () => getAsset("key"),
        (error) => error.code === "ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION",
    );
    seaDefault.getAsset = original;
    strictEquals(seaDefault.getAsset, getAsset);
});

test("NSEA-05/01/08: TextDecoder WHATWG labels, slab decoding, and cap error code", () => {
    const decodeOne = (label, byte) => new TextDecoder(label).decode(new Uint8Array([byte]));
    strictEquals(decodeOne("windows-1252", 0x80), "\u20ac");
    strictEquals(decodeOne("latin1", 0x80), "\u20ac");
    strictEquals(decodeOne("iso-8859-1", 0x80), "\u20ac");
    strictEquals(decodeOne("iso-8859-2", 0xb3), "\u0142");
    strictEquals(decodeOne("iso-8859-5", 0xb0), "\u0410");
    strictEquals(decodeOne("iso-8859-7", 0xc1), "\u0391");
    strictEquals(decodeOne("koi8-r", 0xc1), "\u0430");
    strictEquals(decodeOne("koi8-u", 0xa4), "\u0454");
    strictEquals(decodeOne("macintosh", 0x8e), "\u00e9");
    strictEquals(decodeOne("windows-874", 0xa1), "\u0e01");
    strictEquals(decodeOne("x-user-defined", 0x80), "\uf780");
    strictEquals(decodeOne("x-user-defined", 0xff), "\uf7ff");

    // Multi-byte WHATWG encodings are documented as unsupported (NSEA-05).
    for (const label of ["shift_jis", "gbk", "big5", "euc-kr", "euc-jp", "iso-2022-jp"]) {
        throwsMatch(
            () => new TextDecoder(label),
            (error) => error instanceof RangeError && error.code === "ERR_ENCODING_NOT_SUPPORTED",
        );
    }

    // Slab decoding stays correct across chunk boundaries, surrogate pairs
    // included (NSEA-01).
    const unit = "a\u00e9\u20ac\ud83d\ude00";
    const units = 30000;
    const utf16 = new Uint8Array(unit.length * 2 * units);
    const view = new Uint16Array(utf16.buffer);
    for (let i = 0; i < units; i++) {
        for (let j = 0; j < unit.length; j++) view[i * unit.length + j] = unit.charCodeAt(j);
    }
    strictEquals(new TextDecoder("utf-16le").decode(utf16), unit.repeat(units));

    const pattern = new Uint8Array(50000 * 3);
    const expected1252 = "\u20acA\u00e9".repeat(50000);
    for (let i = 0; i < pattern.length; i += 3) {
        pattern[i] = 0x80;
        pattern[i + 1] = 0x41;
        pattern[i + 2] = 0xe9;
    }
    strictEquals(new TextDecoder("windows-1252").decode(pattern), expected1252);

    // NSEA-08: the shared 64 MiB decode cap carries ERR_OUT_OF_RANGE.
    throwsMatch(
        () => new TextDecoder("utf-8").decode(new Uint8Array(64 * 1024 * 1024 + 1)),
        (error) => error instanceof RangeError && error.code === "ERR_OUT_OF_RANGE",
    );
});

test("NSQL-01: SQLTagStore capacity is clamped to the live-statement budget", () => {
    const db = new DatabaseSync(":memory:");
    strictEquals(db.createTagStore().capacity, 256);
    strictEquals(db.createTagStore(300).capacity, 256);
    strictEquals(db.createTagStore(2).capacity, 2);
    const store = db.createTagStore();
    for (let index = 0; index < 300; index++) {
        const sql = `SELECT ${index} AS v`;
        const strings = Object.assign([sql], { raw: [sql] });
        strictEquals(store.get(strings).v, index);
        ok(store.size <= 256, `store size ${store.size} exceeds budget`);
    }
    store.clear();
    db.close();
});

test("NSQL-02: expandedSQL is computed lazily and clears when unavailable", () => {
    const db = new DatabaseSync(":memory:");
    const statement = db.prepare("SELECT ? AS v");
    strictEquals(statement.get(42).v, 42);
    strictEquals(statement.expandedSQL, "SELECT 42 AS v");
    strictEquals(statement.get("x").v, "x");
    strictEquals(statement.expandedSQL, "SELECT 'x' AS v");
    statement.close();

    // A binding whose expansion exceeds the length limit yields null, not
    // the stale expansion from a previous execution.
    const lengthStatement = db.prepare("SELECT length(?) AS n");
    const blob = new Uint8Array(17 * 1024 * 1024);
    strictEquals(lengthStatement.get(blob).n, blob.length);
    strictEquals(lengthStatement.expandedSQL, null);
    lengthStatement.close();
    db.close();
});

test("NSQL-03: iterate() streams one row at a time and finalizes on break", () => {
    const db = new DatabaseSync(":memory:");
    db.exec("CREATE TABLE items (id INTEGER PRIMARY KEY, data BLOB)");
    db.exec("INSERT INTO items (data) VALUES (x'0102'), (x'03'), (x''), (NULL), (x'ff')");
    let calls = 0;
    db.function("counting", (value) => {
        calls++;
        return value;
    });

    // No ORDER BY: an in-scan expression is evaluated per stepped row, which
    // is what proves the cursor is not materialising the result set.
    const statement = db.prepare("SELECT counting(id) AS id, data FROM items");
    const iterator = statement.iterate();
    strictEquals(iterator.next().value.id, 1);
    strictEquals(iterator.next().value.id, 2);
    strictEquals(calls, 2);
    iterator.return();
    strictEquals(iterator.next().done, true);
    strictEquals(calls, 2);

    const rows = [...statement.iterate()];
    equals(rows.map((row) => row.id), [1, 2, 3, 4, 5]);
    equals(Array.from(rows[0].data), [1, 2]);
    equals(Array.from(rows[4].data), [255]);
    strictEquals(rows[3].data, null);
    statement.close();

    const closing = db.prepare("SELECT id FROM items ORDER BY id");
    const live = closing.iterate();
    strictEquals(live.next().value.id, 1);
    closing.close();
    throwsMatch(
        () => live.next(),
        (error) => error.code === "ERR_INVALID_STATE",
    );

    // Streaming is not subject to the 100,000-row materialisation cap.
    db.exec(
        "CREATE TABLE many (id INTEGER); " +
        "WITH RECURSIVE cnt(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM cnt LIMIT 100003) " +
        "INSERT INTO many SELECT x FROM cnt",
    );
    let streamed = 0;
    let last = 0;
    for (const row of db.prepare("SELECT id FROM many ORDER BY id").iterate()) {
        streamed++;
        last = row.id;
    }
    strictEquals(streamed, 100003);
    strictEquals(last, 100003);
    db.close();
});

test("NSQL-04: callback return values and aggregate accumulators are charged", () => {
    const db = new DatabaseSync(":memory:");
    db.function("bigtext", () => "x".repeat(11 * 1024 * 1024 + 1));
    throwsMatch(
        () => db.prepare("SELECT bigtext() AS v").get(),
        (error) => error.code === "ERR_OUT_OF_RANGE",
    );

    db.exec("CREATE TABLE rows (id INTEGER)");
    db.exec("WITH RECURSIVE cnt(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM cnt LIMIT 40) INSERT INTO rows SELECT x FROM cnt");
    db.aggregate("grow", {
        start: "",
        step: (acc, _value) => acc + "x".repeat(1024 * 1024),
        result: (acc) => acc.length,
    });
    throwsMatch(
        () => db.prepare("SELECT grow(id) AS v FROM rows").get(),
        (error) => error.code === "ERR_OUT_OF_RANGE",
    );
    db.close();
});

test("NSQL-05/08: temp schema is size-capped and VACUUM works, VACUUM INTO denied", () => {
    const db = new DatabaseSync(":memory:");
    db.exec("CREATE TABLE items (id INTEGER)");
    db.exec("INSERT INTO items VALUES (1)");
    db.exec("VACUUM");
    db.prepare("VACUUM").run();
    throwsMatch(
        () => db.exec("VACUUM INTO 'vacuum-target.db'"),
        (error) => error.code === "ERR_SQLITE_ERROR",
    );

    // The temp schema shares the 128 MiB bound: filling a temp table past
    // it fails instead of growing without limit.
    db.exec("CREATE TEMP TABLE payload (data BLOB)");
    let failed = false;
    for (let i = 0; i < 64 && !failed; i++) {
        try {
            db.exec("INSERT INTO payload VALUES (zeroblob(4194304))");
        } catch (error) {
            failed = true;
            const message = String(error.message).toLowerCase();
            ok(message.includes("full") || message.includes("too big"), message);
        }
    }
    ok(failed, "temp table growth past the cap must fail");
    db.close();
});

test("NSQL-10/11/16: function replacement, persistent statements, allowExtension", () => {
    const db = new DatabaseSync(":memory:");
    for (let i = 0; i < 70; i++) {
        db.function("replaceable", () => 1);
    }
    strictEquals(db.prepare("SELECT replaceable() AS v").get().v, 1);

    const persistent = db.prepare("SELECT 1 AS v", { persistent: true });
    strictEquals(persistent.get().v, 1);
    persistent.close();
    throwsMatch(
        () => db.prepare("SELECT 1", { persistent: 1 }),
        (error) => error.code === "ERR_INVALID_ARG_TYPE",
    );
    db.close();

    const limited = new DatabaseSync(":memory:");
    for (let i = 0; i < 64; i++) {
        limited.function(`fn_${i}`, () => i);
    }
    throwsMatch(
        () => limited.function("fn_overflow", () => 0),
        (error) => error.code === "ERR_OUT_OF_RANGE",
    );
    limited.close();

    throwsMatch(
        () => new DatabaseSync(":memory:", { allowExtension: true }),
        (error) => error.code === "ERR_SQLITE_EXTENSION_DISABLED",
    );
});

test("R2 Rev#1: replaced function/aggregate registrations drop superseded closures", () => {
    const db = new DatabaseSync(":memory:");
    let calls = 0;
    for (let i = 0; i < 50; i++) {
        db.function("replaceable2", () => {
            calls++;
            return 7;
        });
    }
    strictEquals(db.prepare("SELECT replaceable2() AS v").get().v, 7);
    strictEquals(calls, 1);

    // WeakRef probe (only assertable where the host exposes gc): the
    // closure capturing `token` is superseded, so after dropping the
    // strong reference and collecting, the token must be gone.
    let token = { marker: true };
    const ref = new WeakRef(token);
    db.function("replaceable2", () => (token.marker ? 1 : 0));
    db.function("replaceable2", () => 2);
    token = null;
    if (typeof globalThis.gc === "function") {
        globalThis.gc();
        globalThis.gc();
        strictEquals(ref.deref(), undefined);
    }

    db.exec("CREATE TABLE nums (id INTEGER); INSERT INTO nums VALUES (1), (2), (3)");
    for (let i = 0; i < 20; i++) {
        db.aggregate("sumify", {
            start: 0,
            step: (acc, value) => acc + value,
            result: (acc) => acc,
        });
    }
    strictEquals(db.prepare("SELECT sumify(id) AS v FROM nums").get().v, 6);
    db.close();
});

test("R2 Rev#2: expandedSQL snapshots encoded bindings at execution time", () => {
    const db = new DatabaseSync(":memory:");
    const statement = db.prepare("SELECT ? AS v");
    const blob = new Uint8Array([1, 2, 3]);
    statement.get(blob);
    const before = statement.expandedSQL;
    ok(before !== null && before.includes("010203"), `unexpected expansion: ${before}`);
    blob[0] = 0xff;
    strictEquals(statement.expandedSQL, before);
    statement.close();

    const named = db.prepare("SELECT $x AS v");
    const params = { $x: "alpha" };
    strictEquals(named.get(params).v, "alpha");
    const namedBefore = named.expandedSQL;
    params.$x = "beta";
    strictEquals(named.expandedSQL, namedBefore);
    ok(namedBefore.includes("alpha"), `unexpected expansion: ${namedBefore}`);
    named.close();

    const streaming = db.prepare("SELECT ? AS v");
    const streamed = new Uint8Array([9]);
    const iterator = streaming.iterate(streamed);
    iterator.next();
    const streamedBefore = streaming.expandedSQL;
    streamed[0] = 0;
    strictEquals(streaming.expandedSQL, streamedBefore);
    iterator.return();
    streaming.close();
    db.close();
});

test("R2 Rev#3: sibling iterate() invalidates the previous iterator", () => {
    const db = new DatabaseSync(":memory:");
    db.exec("CREATE TABLE t (id INTEGER); INSERT INTO t VALUES (1), (2), (3)");
    const statement = db.prepare("SELECT id FROM t ORDER BY id");
    const first = statement.iterate();
    strictEquals(first.next().value.id, 1);
    const second = statement.iterate();
    const invalidated = (error) =>
        error.code === "ERR_INVALID_STATE" && error.message.includes("iterator was invalidated");
    throwsMatch(() => first.next(), invalidated);
    throwsMatch(() => first.return(), invalidated);
    strictEquals(second.next().value.id, 1);
    strictEquals(second.next().value.id, 2);
    second.return();
    strictEquals(second.next().done, true);
    // A finished iterator stays done even after a newer iterate().
    const third = statement.iterate();
    strictEquals(second.next().done, true);
    strictEquals(third.next().value.id, 1);
    third.return();
    statement.close();
    db.close();
});

test("R2 Sec M1: fatal single-byte decoding, aliases, and prototype hijack resistance", () => {
    strictEquals(new TextDecoder("iso-8859-3").decode(new Uint8Array([0xa5])), "\ufffd");
    throwsMatch(
        () => new TextDecoder("iso-8859-3", { fatal: true }).decode(new Uint8Array([0xa5])),
        (error) => error instanceof TypeError && error.code === "ERR_ENCODING_INVALID_ENCODED_DATA",
    );
    strictEquals(new TextDecoder("csisolatinarabic").encoding, "iso-8859-6");
    strictEquals(new TextDecoder("csisolatinArabic").encoding, "iso-8859-6");
    strictEquals(new TextDecoder("iso88593").encoding, "iso-8859-3");
    strictEquals(new TextDecoder("csisolatin1").encoding, "windows-1252");
    strictEquals(new TextDecoder("iso885911").encoding, "windows-874");
    strictEquals(new TextDecoder("iso-8859-8-i").encoding, "iso-8859-8-i");
    throwsMatch(
        () => new TextDecoder("latin9"),
        (error) => error.code === "ERR_ENCODING_NOT_SUPPORTED",
    );

    const savedUtf8 = Object.getOwnPropertyDescriptor(Object.prototype, "utf-8");
    try {
        Object.defineProperty(Object.prototype, "utf-8", {
            value: "\u20ac".repeat(4),
            configurable: true,
            writable: true,
        });
        strictEquals(
            new TextDecoder("utf-8").decode(new TextEncoder().encode("héllo")),
            "héllo",
        );
        strictEquals(new TextDecoder("utf-16le").decode(new Uint8Array([0x41, 0])), "A");
        strictEquals(new TextDecoder("windows-1252").decode(new Uint8Array([0x80])), "\u20ac");
    } finally {
        if (savedUtf8 === undefined) delete Object.prototype["utf-8"];
        else Object.defineProperty(Object.prototype, "utf-8", savedUtf8);
    }

    // A polluted `Object.prototype[0]` setter must never intercept the
    // slab fills in single-byte or UTF-16 decoding.
    let hits = 0;
    try {
        Object.defineProperty(Object.prototype, "0", {
            configurable: true,
            get() { return "polluted"; },
            set() { hits++; },
        });
        strictEquals(
            new TextDecoder("windows-1252").decode(new Uint8Array([0x80, 0x41, 0xe9])),
            "\u20acA\u00e9",
        );
        strictEquals(
            new TextDecoder("utf-16le").decode(new Uint8Array([0x41, 0, 0xac, 0x20])),
            "A\u20ac",
        );
        strictEquals(hits, 0);
    } finally {
        delete Object.prototype[0];
    }
});

test("R2 Sec M2/L3: Object.prototype.toJSON cannot hijack SQLite callbacks; options read once", () => {
    const db = new DatabaseSync(":memory:");
    db.function("greet", () => "real-value");
    const savedToJSON = Object.getOwnPropertyDescriptor(Object.prototype, "toJSON");
    try {
        Object.defineProperty(Object.prototype, "toJSON", {
            value: () => '{"k":"text","v":"hijacked"}',
            configurable: true,
            writable: true,
        });
        strictEquals(db.prepare("SELECT greet() AS v").get().v, "real-value");
        db.function("biggie", () => "x".repeat(11 * 1024 * 1024 + 1));
        throwsMatch(
            () => db.prepare("SELECT biggie() AS v").get(),
            (error) => error.code === "ERR_OUT_OF_RANGE",
        );
    } finally {
        if (savedToJSON === undefined) delete Object.prototype.toJSON;
        else Object.defineProperty(Object.prototype, "toJSON", savedToJSON);
    }

    // A getter that changes its value on a second read must not be
    // consulted twice: the validated first value wins.
    let reads = 0;
    const statement = db.prepare("SELECT 1 AS v", {
        get persistent() {
            reads++;
            return reads === 1;
        },
    });
    strictEquals(reads, 1);
    strictEquals(statement.get().v, 1);
    statement.close();
    db.close();
});

test("R2 Sec L3: Array[Symbol.species] poisoning cannot break sqlite or TextDecoder paths", () => {
    const saved = Object.getOwnPropertyDescriptor(Array, Symbol.species);
    try {
        Object.defineProperty(Array, Symbol.species, {
            configurable: true,
            value: () => { throw new Error("species consulted"); },
        });
        const db = new DatabaseSync(":memory:");
        strictEquals(db.prepare("SELECT 42 AS v").get().v, 42);
        db.exec("CREATE TABLE t (id INTEGER); INSERT INTO t VALUES (1), (2)");
        strictEquals(db.prepare("SELECT id FROM t ORDER BY id").all().length, 2);
        db.close();
        strictEquals(new TextDecoder("windows-1252").decode(new Uint8Array([0x80])), "\u20ac");
    } finally {
        if (saved === undefined) delete Array[Symbol.species];
        else Object.defineProperty(Array, Symbol.species, saved);
    }
});

test("R2 Rev#6: backup() into a locked destination respects the 5s busy deadline", async () => {
    const dir = mkdtempSync(join(tmpdir(), "vael-backup-deadline-"));
    try {
        const dest = join(dir, "dest.db");
        const source = new DatabaseSync(":memory:", { timeout: 60000 });
        source.exec("CREATE TABLE t (id INTEGER); INSERT INTO t VALUES (1), (2), (3)");
        const locker = new DatabaseSync(dest);
        locker.exec("CREATE TABLE t (id INTEGER)");
        locker.exec("BEGIN EXCLUSIVE");
        locker.exec("INSERT INTO t VALUES (1)");
        const started = Date.now();
        let error;
        try {
            await backup(source, dest, { rate: 5 });
        } catch (caught) {
            error = caught;
        }
        const elapsed = Date.now() - started;
        ok(error !== undefined, "backup into a locked destination must fail");
        ok(elapsed < 15000, `backup exceeded its busy deadline: ${elapsed}ms`);
        locker.exec("ROLLBACK");
        locker.close();
        source.close();
    } finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test("R2 nit: leading-whitespace VACUUM is recognised as plain VACUUM", () => {
    const db = new DatabaseSync(":memory:");
    db.exec("CREATE TABLE t (id INTEGER); INSERT INTO t VALUES (1)");
    db.prepare("  VACUUM").run();
    db.exec("  VACUUM");
    db.close();
});

test("R3 Sec M2: Object.prototype reset/cursorId pollution cannot hijack sqlite wire objects", () => {
    const db = new DatabaseSync(":memory:");
    try {
        Object.prototype.reset = true;
        Object.prototype.cursorId = "x";
        db.exec("CREATE TABLE t (id INTEGER); INSERT INTO t VALUES (1), (2), (3)");
        const statement = db.prepare("SELECT id FROM t ORDER BY id");
        strictEquals(statement.get().id, 1);
        // A finite limit must stick: the inherited `reset = true` must
        // not turn the `{ name, value }` wire object into a reset.
        db.limits.length = 42;
        strictEquals(db.limits.length, 42);
        const ids = [];
        for (const row of statement.iterate()) ids.push(row.id);
        equals(ids, [1, 2, 3]);
        statement.close();
        db.close();
    } finally {
        delete Object.prototype.reset;
        delete Object.prototype.cursorId;
    }
    strictEquals(Object.prototype.reset, undefined);
    strictEquals(Object.prototype.cursorId, undefined);
});
