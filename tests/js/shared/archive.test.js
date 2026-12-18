import test from "vael:test";
import assert from "vael:assert";
import { tmpdir } from "node:os";
import { join } from "vael:path";
import { isNotFoundError, statSync, mkdirSync, readFileSync, readTextFileSync, rmSync, writeFileSync, writeTextFileSync } from "vael:fs";
/** Return whether a path exists; propagate other filesystem errors. */
function pathExists(path) {
    try {
        statSync(path);
        return true;
    } catch (error) {
        if (isNotFoundError(error)) return false;
        throw error;
    }
}
import { v4 } from "vael:uuid";
import * as archiveMod from "vael:archive";
import {
    ArchiveError,
    create,
    createSync,
    detectFormat,
    extract,
    extractSync,
    list,
    listSync,
    packBytesSync,
    readEntry,
    readEntrySync,
    unpackBytesSync,
} from "vael:archive";

const EXPECTED_EXPORTS = [
    "ArchiveError",
    "create",
    "createSync",
    "detectFormat",
    "extract",
    "extractSync",
    "list",
    "listSync",
    "packBytesSync",
    "readEntry",
    "readEntrySync",
    "unpackBytesSync",
];

const ALL_FORMATS = ["tar", "tar.gz", "tar.zst", "tar.xz", "tar.bz2", "zip"];

function withTempDir(fn) {
    const root = join(tmpdir(), `vaeljs-archive-test-${v4()}`);
    mkdirSync(root, { recursive: true });
    let threw = false;
    try {
        return fn(root);
    } catch (err) {
        threw = true;
        throw err;
    } finally {
        if (pathExists(root)) {
            if (threw) {
                try {
                    rmSync(root, { recursive: true });
                } catch {
                    // Never mask the original failure thrown by `fn`.
                }
            } else {
                rmSync(root, { recursive: true });
            }
        }
    }
}

async function withTempDirAsync(fn) {
    const root = join(tmpdir(), `vaeljs-archive-async-test-${v4()}`);
    mkdirSync(root, { recursive: true });
    let threw = false;
    try {
        return await fn(root);
    } catch (err) {
        threw = true;
        throw err;
    } finally {
        if (pathExists(root)) {
            if (threw) {
                try {
                    rmSync(root, { recursive: true });
                } catch {
                    // Never mask the original failure thrown by `fn`.
                }
            } else {
                rmSync(root, { recursive: true });
            }
        }
    }
}

function assertArchiveError(fn, expectedCode) {
    let caught;
    try {
        fn();
    } catch (err) {
        caught = err;
    }
    assert.ok(caught instanceof Error, `expected Error (${expectedCode}), got ${caught}`);
    assert.ok(
        caught instanceof ArchiveError,
        `expected ArchiveError, got ${caught?.constructor?.name}`,
    );
    assert.strictEquals(caught.name, "ArchiveError");
    assert.strictEquals(
        caught.code,
        expectedCode,
        `expected ${expectedCode}, got ${caught.code} (${caught.message})`,
    );
    assert.strictEquals(typeof caught.message, "string");
    assert.ok(caught.message.length > 0, "ArchiveError message must not be empty");
    return caught;
}

function utf8Bytes(text) {
    const out = new Uint8Array(text.length);
    for (let i = 0; i < text.length; i += 1) {
        out[i] = text.charCodeAt(i);
    }
    return out;
}

function asciiWrite(buf, offset, text) {
    for (let i = 0; i < text.length; i += 1) {
        buf[offset + i] = text.charCodeAt(i);
    }
}

function buildMaliciousTarEntry(entryPath, payloadText) {
    const payload = utf8Bytes(payloadText);
    const header = new Uint8Array(512);
    asciiWrite(header, 0, entryPath);
    asciiWrite(header, 100, "0000644\0");
    asciiWrite(header, 108, "0000000\0");
    asciiWrite(header, 116, "0000000\0");
    asciiWrite(header, 124, `${payload.length.toString(8).padStart(11, "0")}\0`);
    asciiWrite(header, 136, "00000000000\0");
    header.fill(0x20, 148, 156);
    header[156] = 0x30; // '0' regular file
    asciiWrite(header, 257, "ustar\0");
    asciiWrite(header, 263, "00");

    let csum = 0;
    for (let i = 0; i < 512; i += 1) {
        csum += header[i];
    }
    asciiWrite(header, 148, `${csum.toString(8).padStart(6, "0")}\0 `);

    const dataPaddedLen = Math.ceil(payload.length / 512) * 512;
    const out = new Uint8Array(512 + dataPaddedLen + 1024);
    out.set(header, 0);
    out.set(payload, 512);
    return out;
}

function crc32(bytes) {
    let crc = 0xffffffff;
    for (let i = 0; i < bytes.length; i += 1) {
        crc ^= bytes[i];
        for (let b = 0; b < 8; b += 1) {
            crc = (crc & 1) !== 0 ? (crc >>> 1) ^ 0xedb88320 : crc >>> 1;
        }
    }
    return (crc ^ 0xffffffff) >>> 0;
}

function writeU16Le(buf, offset, val) {
    buf[offset] = val & 0xff;
    buf[offset + 1] = (val >>> 8) & 0xff;
}

function writeU32Le(buf, offset, val) {
    buf[offset] = val & 0xff;
    buf[offset + 1] = (val >>> 8) & 0xff;
    buf[offset + 2] = (val >>> 16) & 0xff;
    buf[offset + 3] = (val >>> 24) & 0xff;
}

function buildMaliciousZipEntry(entryPath, payloadText) {
    const name = utf8Bytes(entryPath);
    const payload = utf8Bytes(payloadText);
    const crc = crc32(payload);

    const lfh = new Uint8Array(30 + name.length + payload.length);
    writeU32Le(lfh, 0, 0x04034b50);
    writeU16Le(lfh, 4, 20);
    writeU16Le(lfh, 6, 0x0800);
    writeU16Le(lfh, 8, 0); // Stored
    writeU32Le(lfh, 14, crc);
    writeU32Le(lfh, 18, payload.length);
    writeU32Le(lfh, 22, payload.length);
    writeU16Le(lfh, 26, name.length);
    lfh.set(name, 30);
    lfh.set(payload, 30 + name.length);

    const cdOffset = lfh.length;
    const cd = new Uint8Array(46 + name.length);
    writeU32Le(cd, 0, 0x02014b50);
    writeU16Le(cd, 4, (3 << 8) | 20);
    writeU16Le(cd, 6, 20);
    writeU16Le(cd, 8, 0x0800);
    writeU16Le(cd, 10, 0); // Stored
    writeU32Le(cd, 16, crc);
    writeU32Le(cd, 20, payload.length);
    writeU32Le(cd, 24, payload.length);
    writeU16Le(cd, 28, name.length);
    writeU32Le(cd, 38, 0o100644 << 16);
    writeU32Le(cd, 42, 0);
    cd.set(name, 46);

    const eocd = new Uint8Array(22);
    writeU32Le(eocd, 0, 0x06054b50);
    writeU16Le(eocd, 8, 1);
    writeU16Le(eocd, 10, 1);
    writeU32Le(eocd, 12, cd.length);
    writeU32Le(eocd, 16, cdOffset);

    const out = new Uint8Array(lfh.length + cd.length + eocd.length);
    out.set(lfh, 0);
    out.set(cd, lfh.length);
    out.set(eocd, lfh.length + cd.length);
    return out;
}

test("vael:archive exposes frozen module shape matching profile", async () => {
    const builtinsList = Vael.getBuiltInModulesList();
    assert.ok(
        builtinsList.includes("vael:archive"),
        "vael:archive missing from Vael.getBuiltInModulesList()",
    );
    assert.ok(!builtinsList.includes("archive"), "bare archive must not be listed");
    assert.strictEquals(Vael.getBuiltInModule("archive"), undefined);

    const reg = Vael.getBuiltInModule("vael:archive");
    assert.ok(reg !== undefined && typeof reg === "object" && reg !== null);
    assert.strictEquals(Vael.getBuiltInModule("vael:archive"), reg);
    assert.strictEquals(Object.isFrozen(reg), true);
    assert.strictEquals(Object.isExtensible(archiveMod), false);
    assert.ok(!("default" in archiveMod), "vael:archive must not have a default export");

    const dyn = await import("vael:archive");
    assert.strictEquals(dyn, archiveMod);
    assert.ok(archiveMod !== reg, "module namespace must be distinct from registry");

    assert.equals(Object.keys(archiveMod).sort(), EXPECTED_EXPORTS);
    assert.equals(Object.keys(reg).sort(), EXPECTED_EXPORTS);

    const namedMap = {
        ArchiveError,
        create,
        createSync,
        detectFormat,
        extract,
        extractSync,
        list,
        listSync,
        packBytesSync,
        readEntry,
        readEntrySync,
        unpackBytesSync,
    };
    for (const [name, fn] of Object.entries(namedMap)) {
        assert.strictEquals(fn, reg[name], `${name} named import mismatch`);
        assert.strictEquals(archiveMod[name], reg[name], `${name} namespace mismatch`);
        assert.strictEquals(dyn[name], reg[name], `${name} dynamic import mismatch`);
    }

    assert.ok(ArchiveError.prototype instanceof Error);
    const err = new ArchiveError("VAEL_ARCHIVE_INVALID_FORMAT", "bad format");
    assert.ok(err instanceof Error);
    assert.ok(err instanceof ArchiveError);
    assert.strictEquals(err.name, "ArchiveError");
    assert.strictEquals(err.code, "VAEL_ARCHIVE_INVALID_FORMAT");
});

test("vael:archive detectFormat recognizes all 6 formats from paths and bytes", () => {
    assert.strictEquals(detectFormat("bundle.tar"), "tar");
    assert.strictEquals(detectFormat("bundle.tar.gz"), "tar.gz");
    assert.strictEquals(detectFormat("bundle.tgz"), "tar.gz");
    assert.strictEquals(detectFormat("bundle.tar.zst"), "tar.zst");
    assert.strictEquals(detectFormat("bundle.tzst"), "tar.zst");
    assert.strictEquals(detectFormat("bundle.tar.xz"), "tar.xz");
    assert.strictEquals(detectFormat("bundle.txz"), "tar.xz");
    assert.strictEquals(detectFormat("BUNDLE.TAR.XZ"), "tar.xz");
    assert.strictEquals(detectFormat("bundle.tar.bz2"), "tar.bz2");
    assert.strictEquals(detectFormat("bundle.tar.bz"), "tar.bz2");
    assert.strictEquals(detectFormat("bundle.tbz2"), "tar.bz2");
    assert.strictEquals(detectFormat("bundle.tbz"), "tar.bz2");
    assert.strictEquals(detectFormat("bundle.zip"), "zip");
    assert.strictEquals(detectFormat("bundle.txt"), null);
    assert.strictEquals(detectFormat(new Uint8Array(0)), null);
    assert.strictEquals(detectFormat(Uint8Array.from([1, 2, 3, 4])), null);
    // XZ magic (\xfd7zXZ\0) and bzip2 magic (BZh<1..9>) from raw bytes.
    assert.strictEquals(
        detectFormat(Uint8Array.from([0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00])),
        "tar.xz",
    );
    assert.strictEquals(detectFormat(Uint8Array.from([0x42, 0x5a, 0x68, 0x39])), "tar.bz2");
    assert.strictEquals(detectFormat(Uint8Array.from([0x42, 0x5a, 0x68, 0x31])), "tar.bz2");
    assert.strictEquals(detectFormat(Uint8Array.from([0x42, 0x5a, 0x68, 0x30])), null);
});

test("vael:archive packBytesSync accepts tar.xz/tar.bz2 aliases and level bounds", () => {
    const entries = [{ path: "note.txt", data: "alias payload" }];
    const aliases = [
        ["txz", "tar.xz"],
        ["tar.bz", "tar.bz2"],
        ["tbz2", "tar.bz2"],
        ["tbz", "tar.bz2"],
    ];
    for (const [alias, canonical] of aliases) {
        const packed = packBytesSync(entries, { format: alias });
        assert.strictEquals(detectFormat(packed), canonical, `${alias} must pack as ${canonical}`);
        const unpacked = unpackBytesSync(packed, { format: alias });
        assert.strictEquals(unpacked[0].path, "note.txt");
        assert.equals(Array.from(unpacked[0].data), Array.from(utf8Bytes("alias payload")));
    }

    // tar.xz levels 0..=9 (9 = 64 MiB preset dictionary, still readable
    // under the decoder memory ceiling); tar.bz2 levels 1..=9.
    for (const level of [0, 6, 9]) {
        const packed = packBytesSync(entries, { format: "tar.xz", level });
        assert.strictEquals(unpackBytesSync(packed)[0].path, "note.txt");
    }
    for (const level of [1, 6, 9]) {
        const packed = packBytesSync(entries, { format: "tar.bz2", level });
        assert.strictEquals(unpackBytesSync(packed)[0].path, "note.txt");
    }
    for (const bad of [-1, 10, 1.5, NaN]) {
        assert.throws(() => packBytesSync(entries, { format: "tar.xz", level: bad }), RangeError);
    }
    for (const bad of [-1, 0, 10, 1.5, NaN]) {
        assert.throws(() => packBytesSync(entries, { format: "tar.bz2", level: bad }), RangeError);
    }
});

test("vael:archive packBytesSync and unpackBytesSync round-trip across all 6 formats", () => {
    const entries = [
        { path: "pkg", isDir: true },
        { path: "pkg/hello.txt", data: "hello vael archive\n" },
        { path: "pkg/bin.dat", data: Uint8Array.from([0, 1, 127, 128, 255]) },
    ];

    for (const format of ALL_FORMATS) {
        const packed = packBytesSync(entries, { format });
        assert.ok(packed instanceof Uint8Array && packed.length > 0, `${format} packed empty`);
        assert.strictEquals(detectFormat(packed), format, `detectFormat mismatch for ${format}`);

        const unpacked = unpackBytesSync(packed);
        assert.strictEquals(unpacked.length, 3, `${format} entry count mismatch`);

        assert.strictEquals(unpacked[0].path, "pkg");
        assert.strictEquals(unpacked[0].isDir, true);
        assert.strictEquals(unpacked[0].size, 0);
        assert.strictEquals(unpacked[0].data.length, 0);

        assert.strictEquals(unpacked[1].path, "pkg/hello.txt");
        assert.strictEquals(unpacked[1].isDir, false);
        assert.strictEquals(unpacked[1].size, 19);
        assert.equals(Array.from(unpacked[1].data), Array.from(utf8Bytes("hello vael archive\n")));

        assert.strictEquals(unpacked[2].path, "pkg/bin.dat");
        assert.strictEquals(unpacked[2].isDir, false);
        assert.strictEquals(unpacked[2].size, 5);
        assert.equals(Array.from(unpacked[2].data), [0, 1, 127, 128, 255]);
    }
});

test("vael:archive createSync, listSync, readEntrySync, and extractSync round-trip across all 6 formats", () => {
    withTempDir((root) => {
        const srcDir = join(root, "src");
        const subDir = join(srcDir, "nested");
        mkdirSync(subDir, { recursive: true });
        writeTextFileSync(join(srcDir, "readme.txt"), "archive disk round-trip");
        writeFileSync(join(subDir, "bytes.bin"), Uint8Array.from([10, 20, 30, 40]));

        for (const format of ALL_FORMATS) {
            const ext = format;
            const archivePath = join(root, `bundle.${ext}`);
            const outDir = join(root, `out-${ext.replace(".", "_")}`);
            mkdirSync(outDir, { recursive: true });

            const created = createSync(
                archivePath,
                [{ path: srcDir, archivePath: "pkg" }],
                { format },
            );
            assert.strictEquals(created.path, archivePath);
            assert.ok(created.entriesWritten >= 3);
            assert.ok(created.archiveBytes > 0);
            assert.ok(pathExists(archivePath));

            const listing = listSync(archivePath);
            const paths = listing.map((e) => e.path);
            assert.ok(paths.includes("pkg/readme.txt"), `${format} listing missing pkg/readme.txt`);
            assert.ok(paths.includes("pkg/nested/bytes.bin"), `${format} listing missing pkg/nested/bytes.bin`);

            const readmeBytes = readEntrySync(archivePath, "pkg/readme.txt");
            assert.equals(Array.from(readmeBytes), Array.from(utf8Bytes("archive disk round-trip")));

            const extracted = extractSync(archivePath, outDir);
            assert.strictEquals(extracted.filesExtracted, 2);
            assert.ok(extracted.totalBytes >= 27);
            assert.strictEquals(readTextFileSync(join(outDir, "pkg", "readme.txt")), "archive disk round-trip");
            assert.equals(
                Array.from(readFileSync(join(outDir, "pkg", "nested", "bytes.bin"))),
                [10, 20, 30, 40],
            );
        }
    });
});

test("vael:archive async create, list, readEntry, and extract round-trip", async () => {
    await withTempDirAsync(async (root) => {
        const srcDir = join(root, "src");
        mkdirSync(srcDir, { recursive: true });
        writeTextFileSync(join(srcDir, "async.txt"), "async archive payload");

        for (const format of ["tar.zst", "tar.xz", "tar.bz2"]) {
            const tag = format.replaceAll(".", "_");
            const archivePath = join(root, `async-${tag}.${format}`);
            const outDir = join(root, `out-${tag}`);
            mkdirSync(outDir, { recursive: true });

            const created = await archiveMod.create(
                archivePath,
                [{ path: srcDir, archivePath: "app" }],
                { format },
            );
            assert.ok(created.entriesWritten >= 2, `${format} async create`);

            const listing = await archiveMod.list(archivePath);
            assert.ok(listing.some((entry) => entry.path === "app/async.txt"), `${format} async list`);

            const bytes = await archiveMod.readEntry(archivePath, "app/async.txt");
            assert.equals(
                Array.from(bytes),
                Array.from(utf8Bytes("async archive payload")),
                `${format} async readEntry`,
            );

            const extracted = await archiveMod.extract(archivePath, outDir);
            assert.strictEquals(extracted.filesExtracted, 1, `${format} async extract`);
            assert.strictEquals(
                readTextFileSync(join(outDir, "app", "async.txt")),
                "async archive payload",
                `${format} async extracted content`,
            );
        }
    });
});

test("vael:archive blocks zip-slip ../escape traversal and enforces overwrite: false", () => {
    assertArchiveError(
        () => packBytesSync([{ path: "../escape.txt", data: "evil" }], { format: "tar" }),
        "VAEL_ARCHIVE_UNSAFE_PATH",
    );

    const maliciousTar = buildMaliciousTarEntry("../escape.txt", "evil");
    const maliciousZip = buildMaliciousZipEntry("../escape.txt", "evil");

    assertArchiveError(() => unpackBytesSync(maliciousTar), "VAEL_ARCHIVE_UNSAFE_PATH");
    assertArchiveError(() => unpackBytesSync(maliciousZip), "VAEL_ARCHIVE_UNSAFE_PATH");

    withTempDir((root) => {
        const evilTarPath = join(root, "evil.tar");
        const evilZipPath = join(root, "evil.zip");
        const extractDir = join(root, "nested", "extract");
        mkdirSync(extractDir, { recursive: true });
        writeFileSync(evilTarPath, maliciousTar);
        writeFileSync(evilZipPath, maliciousZip);

        assertArchiveError(() => extractSync(evilTarPath, extractDir), "VAEL_ARCHIVE_UNSAFE_PATH");
        assertArchiveError(() => extractSync(evilZipPath, extractDir), "VAEL_ARCHIVE_UNSAFE_PATH");
        assert.strictEquals(pathExists(join(root, "nested", "escape.txt")), false);

        // overwrite: false -> VAEL_ARCHIVE_ALREADY_EXISTS on createSync and extractSync
        const srcFile = join(root, "hello.txt");
        writeTextFileSync(srcFile, "hello");
        const archivePath = join(root, "exists.tar.gz");
        createSync(archivePath, [{ path: srcFile, archivePath: "hello.txt" }], { format: "tar.gz" });

        assertArchiveError(
            () =>
                createSync(archivePath, [{ path: srcFile, archivePath: "hello.txt" }], {
                    format: "tar.gz",
                    overwrite: false,
                }),
            "VAEL_ARCHIVE_ALREADY_EXISTS",
        );

        const destDir = join(root, "dest");
        mkdirSync(destDir, { recursive: true });
        extractSync(archivePath, destDir);
        assertArchiveError(
            () => extractSync(archivePath, destDir, { overwrite: false }),
            "VAEL_ARCHIVE_ALREADY_EXISTS",
        );

        // overwrite: true succeeds
        const overwritten = extractSync(archivePath, destDir, { overwrite: true });
        assert.strictEquals(overwritten.filesExtracted, 1);
    });
});

test("vael:archive rejects maxTotalBytes and maxCompressionRatio bombs", () => {
    const payload = packBytesSync(
        [{ path: "big.txt", data: "a".repeat(1024) }],
        { format: "tar" },
    );
    assertArchiveError(
        () => unpackBytesSync(payload, { limits: { maxTotalBytes: 64 } }),
        "VAEL_ARCHIVE_LIMIT_EXCEEDED",
    );

    // 1.2 MiB of zeros exceeds the 1 MiB compression-bomb check floor with > 100x ratio
    const zeros = new Uint8Array(1_200_000);
    const gzBomb = packBytesSync([{ path: "zeros.bin", data: zeros }], { format: "tar.gz" });
    const zipBomb = packBytesSync([{ path: "zeros.bin", data: zeros }], { format: "zip" });
    const xzBomb = packBytesSync([{ path: "zeros.bin", data: zeros }], { format: "tar.xz" });
    const bz2Bomb = packBytesSync([{ path: "zeros.bin", data: zeros }], { format: "tar.bz2" });

    assertArchiveError(
        () => unpackBytesSync(gzBomb, { limits: { maxCompressionRatio: 10 } }),
        "VAEL_ARCHIVE_ZIP_BOMB",
    );
    assertArchiveError(
        () => unpackBytesSync(zipBomb, { limits: { maxCompressionRatio: 10 } }),
        "VAEL_ARCHIVE_ZIP_BOMB",
    );
    assertArchiveError(
        () => unpackBytesSync(xzBomb, { limits: { maxCompressionRatio: 10 } }),
        "VAEL_ARCHIVE_ZIP_BOMB",
    );
    assertArchiveError(
        () => unpackBytesSync(bz2Bomb, { limits: { maxCompressionRatio: 10 } }),
        "VAEL_ARCHIVE_ZIP_BOMB",
    );
    // Corrupted xz/bz2 streams are rejected as invalid archives, not panics.
    const corruptXz = Uint8Array.from(xzBomb);
    corruptXz[Math.floor(corruptXz.length / 2)] ^= 0xff;
    assertArchiveError(() => unpackBytesSync(corruptXz), "VAEL_ARCHIVE_INVALID_ARCHIVE");
    const corruptBz2 = Uint8Array.from(bz2Bomb);
    corruptBz2[Math.floor(corruptBz2.length / 2)] ^= 0xff;
    assertArchiveError(() => unpackBytesSync(corruptBz2), "VAEL_ARCHIVE_INVALID_ARCHIVE");
});

test("vael:archive cross-engine parity, createSync options, sparse arrays, getters, and bounds", () => {
    withTempDir((root) => {
        const pkgDir = join(root, "pkg");
        mkdirSync(pkgDir, { recursive: true });
        writeTextFileSync(join(pkgDir, "hello.txt"), "hello parity");

        // 1. Two-arg createSync infers format from destination extension
        const twoArgPath = join(root, "inferred.tar");
        const twoArgRes = createSync(twoArgPath, [pkgDir]);
        assert.strictEquals(Object.getPrototypeOf(twoArgRes), null);
        assert.strictEquals(twoArgRes.path, twoArgPath);
        assert.ok(listSync(twoArgPath).some((e) => e.path === "pkg/hello.txt"));

        // 2. Trailing slash on directory archivePath works cleanly
        const trailingPath = join(root, "trailing.tar.gz");
        createSync(trailingPath, [{ path: pkgDir, archivePath: "pkg/" }], {
            overwrite: true,
            limits: { maxEntries: 100 },
            followSymlinks: false,
        });
        const listedTrailing = listSync(trailingPath);
        assert.ok(listedTrailing.some((e) => e.path === "pkg" && e.isDir));
        assert.ok(listedTrailing.some((e) => e.path === "pkg/hello.txt"));
        assert.strictEquals(Object.getPrototypeOf(listedTrailing[0]), null);

        // 3. mode: null and mtime: null rejected with TypeError
        assert.throws(
            () => packBytesSync([{ path: "a.txt", data: "hi", mode: null }], { format: "tar" }),
            TypeError,
        );
        assert.throws(
            () => packBytesSync([{ path: "a.txt", data: "hi", mtime: null }], { format: "tar" }),
            TypeError,
        );

        // 4. Compression level range parity across formats
        for (const bad of [-1, 10, 1.5, NaN]) {
            assert.throws(
                () => packBytesSync([], { format: "tar.gz", level: bad }),
                RangeError,
            );
            assert.throws(
                () => packBytesSync([], { format: "zip", level: bad }),
                RangeError,
            );
        }
        assert.throws(() => packBytesSync([], { format: "tar.zst", level: 23 }), RangeError);
        assert.throws(() => createSync(join(root, "bad.tgz"), [pkgDir], { level: 10 }), RangeError);
        for (const bad of [-1, 10, 1.5, NaN]) {
            assert.throws(
                () => packBytesSync([], { format: "tar.xz", level: bad }),
                RangeError,
            );
        }
        for (const bad of [-1, 0, 10, 1.5, NaN]) {
            assert.throws(
                () => packBytesSync([], { format: "tar.bz2", level: bad }),
                RangeError,
            );
        }
        // createSync infers the format (and its level range) from alias extensions.
        assert.throws(() => createSync(join(root, "bad.txz"), [pkgDir], { level: 10 }), RangeError);
        assert.throws(() => createSync(join(root, "bad.tbz2"), [pkgDir], { level: 0 }), RangeError);
        assert.throws(() => createSync(join(root, "bad.tar.bz"), [pkgDir], { level: 0 }), RangeError);
        const aliasTxzPath = join(root, "alias.txz");
        createSync(aliasTxzPath, [pkgDir]);
        assert.ok(listSync(aliasTxzPath).some((e) => e.path === "pkg/hello.txt"));
        const aliasTbzPath = join(root, "alias.tbz");
        createSync(aliasTbzPath, [pkgDir]);
        assert.ok(listSync(aliasTbzPath).some((e) => e.path === "pkg/hello.txt"));

        // 5. Sparse array OOM guard (must not SIGABRT)
        const sparse5k = [];
        sparse5k.length = 5000;
        assert.throws(() => packBytesSync(sparse5k, { format: "tar" }), TypeError);

        const sparseHuge = [];
        sparseHuge.length = 0x7fffffff;
        assertArchiveError(() => packBytesSync(sparseHuge, { format: "tar" }), "VAEL_ARCHIVE_LIMIT_EXCEEDED");
        assertArchiveError(
            () => createSync(join(root, "huge.tar"), sparseHuge),
            "VAEL_ARCHIVE_LIMIT_EXCEEDED",
        );

        // 6. Array getter trap rejection without invoking the getter
        let getterCalled = 0;
        const trapEntries = [];
        Object.defineProperty(trapEntries, "0", {
            enumerable: true,
            configurable: true,
            get() {
                getterCalled += 1;
                return { path: "trap.txt", data: "boom" };
            },
        });
        assert.throws(() => packBytesSync(trapEntries, { format: "tar" }), TypeError);
        assert.strictEquals(getterCalled, 0);

        const trapSources = [];
        Object.defineProperty(trapSources, "0", {
            enumerable: true,
            configurable: true,
            get() {
                getterCalled += 1;
                return pkgDir;
            },
        });
        assert.throws(() => createSync(join(root, "trap.tar"), trapSources), TypeError);
        assert.strictEquals(getterCalled, 0);
    });
});
