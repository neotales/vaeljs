//! V8 integration tests for `vael:archive`.

use std::fs;

use vaeljs_core::Runtime;

fn run_js(source: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("main.js");
    fs::write(&file, source).expect("write source");
    let mut runtime = Runtime::new().expect("runtime");
    runtime.run_file(&file).expect("module assertions");
}

#[test]
fn exports_identity_and_error_contract() {
    run_js(
        r#"
import * as archive from "vael:archive";
import * as alias from "VAEL:archive";

const registry = Vael.getBuiltInModule("vael:archive");
if (archive !== alias) throw new Error("archive and VAEL:archive differ");
if (alias !== (await import("vael:archive"))) throw new Error("dynamic import differs");
if (registry !== Vael.getBuiltInModule("vael:archive")) throw new Error("registry not cached");
if (!Object.isFrozen(registry)) throw new Error("registry not frozen");
if ("default" in archive) throw new Error("vael:archive must not have a default export");

const expected = [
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
const exported = Object.keys(archive).sort();
const registered = Object.keys(registry).sort();
if (JSON.stringify(exported) !== JSON.stringify(expected)) {
    throw new Error(`unexpected exports: ${JSON.stringify(exported)}`);
}
if (JSON.stringify(exported) !== JSON.stringify(registered)) {
    throw new Error("exports differ from registry");
}
for (const name of expected) {
    if (archive[name] !== registry[name]) throw new Error(`${name} identity mismatch`);
}

const err = new archive.ArchiveError("VAEL_ARCHIVE_IO", "boom");
if (!(err instanceof Error) || !(err instanceof archive.ArchiveError)) {
    throw new Error("ArchiveError inheritance");
}
if (err.name !== "ArchiveError" || err.code !== "VAEL_ARCHIVE_IO") {
    throw new Error("ArchiveError properties");
}
let codeMutated = false;
try {
    err.code = "OTHER";
    codeMutated = true;
} catch (e) {
    if (!(e instanceof TypeError)) throw e;
}
if (codeMutated) throw new Error("ArchiveError.code must be readonly");
"#,
    );
}

#[test]
fn pack_unpack_and_detect_format_roundtrip_all_formats() {
    run_js(
        r#"
import {
    ArchiveError,
    detectFormat,
    packBytesSync,
    unpackBytesSync,
} from "vael:archive";

if (detectFormat("bundle.tar.gz") !== "tar.gz") throw new Error("detect path tar.gz");
if (detectFormat("bundle.tgz") !== "tar.gz") throw new Error("detect path tgz");
if (detectFormat("bundle.tar.zst") !== "tar.zst") throw new Error("detect path tar.zst");
if (detectFormat("bundle.tzst") !== "tar.zst") throw new Error("detect path tzst");
if (detectFormat("bundle.tar.xz") !== "tar.xz") throw new Error("detect path tar.xz");
if (detectFormat("bundle.txz") !== "tar.xz") throw new Error("detect path txz");
if (detectFormat("bundle.tar.bz2") !== "tar.bz2") throw new Error("detect path tar.bz2");
if (detectFormat("bundle.tar.bz") !== "tar.bz2") throw new Error("detect path tar.bz");
if (detectFormat("bundle.tbz2") !== "tar.bz2") throw new Error("detect path tbz2");
if (detectFormat("bundle.tbz") !== "tar.bz2") throw new Error("detect path tbz");
if (detectFormat("bundle.tar") !== "tar") throw new Error("detect path tar");
if (detectFormat("bundle.zip") !== "zip") throw new Error("detect path zip");
if (detectFormat("bundle.txt") !== null) throw new Error("detect path unknown");

const longPath = "nested/" + "a".repeat(120) + "/hello.txt";
const entries = [
    { path: "nested", isDir: true, mode: 0o755 },
    { path: longPath, data: "hello archive world", mode: 0o644, mtime: 1700000000 },
    { path: "bin.dat", data: Uint8Array.from([0, 1, 2, 255]) },
];

for (const fmt of ["tar", "tar.gz", "tar.zst", "tar.xz", "tar.bz2", "zip"]) {
    const packed = packBytesSync(entries, { format: fmt, level: 3 });
    if (!(packed instanceof Uint8Array)) throw new Error(`${fmt}: expected Uint8Array`);
    if (detectFormat(packed) !== fmt) throw new Error(`${fmt}: detectFormat(bytes) mismatch`);

    const unpacked = unpackBytesSync(packed);
    if (unpacked.length !== 3) throw new Error(`${fmt}: expected 3 entries`);
    for (const item of unpacked) {
        if (!Object.isFrozen(item)) throw new Error(`${fmt}: entry not frozen`);
        if (Object.getPrototypeOf(item) !== null) throw new Error(`${fmt}: entry not null-proto`);
        if (JSON.stringify(Object.keys(item).sort()) !== JSON.stringify(["data", "isDir", "mode", "mtime", "path", "size"])) {
            throw new Error(`${fmt}: unexpected unpacked keys`);
        }
    }
    if (unpacked[0].path !== "nested" || unpacked[0].isDir !== true || unpacked[0].data.length !== 0) {
        throw new Error(`${fmt}: dir entry mismatch`);
    }
    if (unpacked[1].path !== longPath || unpacked[1].isDir !== false) {
        throw new Error(`${fmt}: long path mismatch`);
    }
    if (String.fromCharCode(...unpacked[1].data) !== "hello archive world") {
        throw new Error(`${fmt}: text payload mismatch`);
    }
    if (JSON.stringify(Array.from(unpacked[2].data)) !== JSON.stringify([0, 1, 2, 255])) {
        throw new Error(`${fmt}: binary payload mismatch`);
    }
}

let badFmt = null;
try {
    packBytesSync(entries, { format: "rar" });
} catch (err) {
    badFmt = err;
}
if (!(badFmt instanceof ArchiveError) || badFmt.code !== "VAEL_ARCHIVE_INVALID_FORMAT") {
    throw new Error(`expected VAEL_ARCHIVE_INVALID_FORMAT, got ${badFmt}`);
}
"#,
    );
}

#[test]
fn create_list_read_entry_extract_sync_and_async_plus_security() {
    let temp = tempfile::tempdir().expect("temp dir");
    let root_str = serde_json::to_string(temp.path().to_str().unwrap()).unwrap();

    let script = format!(
        r#"
import {{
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
}} from "vael:archive";
import {{ mkdirSync as mkdir, readTextFileSync as readTextFile, writeFileSync as writeFile, writeTextFileSync as writeTextFile }} from "vael:fs";

const root = {root_str};
const srcDir = `${{root}}/src`;
mkdir(`${{srcDir}}/sub`, {{ recursive: true }});
writeTextFile(`${{srcDir}}/hello.txt`, "hello sync/async");
writeTextFile(`${{srcDir}}/sub/inner.txt`, "inner file");
const extraFile = `${{root}}/extra.txt`;
writeTextFile(extraFile, "extra data");

const syncArch = `${{root}}/out.tar.gz`;
const cSync = createSync(syncArch, [srcDir, {{ path: extraFile, archivePath: "renamed/extra.txt" }}], {{ format: "tar.gz", level: 6 }});
if (!Object.isFrozen(cSync) || Object.getPrototypeOf(cSync) !== null) throw new Error("cSync shape");
if (cSync.path !== syncArch || cSync.entriesWritten < 3 || cSync.archiveBytes <= 0) {{
    throw new Error("unexpected createSync result");
}}

// overwrite: false must fail with VAEL_ARCHIVE_ALREADY_EXISTS
let existsErr = null;
try {{
    createSync(syncArch, [extraFile], {{ format: "tar.gz" }});
}} catch (err) {{
    existsErr = err;
}}
if (!(existsErr instanceof ArchiveError) || existsErr.code !== "VAEL_ARCHIVE_ALREADY_EXISTS") {{
    throw new Error(`expected VAEL_ARCHIVE_ALREADY_EXISTS, got ${{existsErr}}`);
}}

// Async create, list, readEntry, extract
const asyncArch = `${{root}}/async.zip`;
const cAsync = await create(asyncArch, [{{ path: srcDir, archivePath: "pkg" }}], {{ format: "zip", overwrite: true }});
if (cAsync.path !== asyncArch || cAsync.entriesWritten < 3) throw new Error("create async result");

const listedSync = listSync(asyncArch);
const listedAsync = await list(asyncArch);
if (listedSync.length !== listedAsync.length || listedSync.length < 3) throw new Error("list mismatch");
for (const info of listedAsync) {{
    if (!Object.isFrozen(info) || Object.getPrototypeOf(info) !== null) throw new Error("info shape");
    if (typeof info.compressedSize !== "number") throw new Error("zip compressedSize expected");
}}

const entrySync = readEntrySync(asyncArch, "pkg/sub/inner.txt");
const entryAsync = await readEntry(asyncArch, "pkg/sub/inner.txt");
if (String.fromCharCode(...entrySync) !== "inner file") throw new Error("readEntrySync mismatch");
if (String.fromCharCode(...entryAsync) !== "inner file") throw new Error("readEntry mismatch");

let notFoundErr = null;
try {{
    await readEntry(asyncArch, "pkg/missing.txt");
}} catch (err) {{
    notFoundErr = err;
}}
if (!(notFoundErr instanceof ArchiveError) || notFoundErr.code !== "VAEL_ARCHIVE_ENTRY_NOT_FOUND") {{
    throw new Error(`expected VAEL_ARCHIVE_ENTRY_NOT_FOUND, got ${{notFoundErr}}`);
}}

const dest1 = `${{root}}/extract1`;
mkdir(dest1);
const exSync = extractSync(asyncArch, dest1, {{ stripComponents: 1 }});
if (!Object.isFrozen(exSync) || Object.getPrototypeOf(exSync) !== null) throw new Error("exSync shape");
if (exSync.filesExtracted !== 2 || exSync.totalBytes <= 0) throw new Error("extractSync counts");
if (readTextFile(`${{dest1}}/sub/inner.txt`) !== "inner file") throw new Error("extracted text mismatch");

// Second extract without overwrite fails
let exExistsErr = null;
try {{
    await extract(asyncArch, dest1, {{ stripComponents: 1 }});
}} catch (err) {{
    exExistsErr = err;
}}
if (!(exExistsErr instanceof ArchiveError) || exExistsErr.code !== "VAEL_ARCHIVE_ALREADY_EXISTS") {{
    throw new Error(`expected extract VAEL_ARCHIVE_ALREADY_EXISTS, got ${{exExistsErr}}`);
}}

const exOverwrite = await extract(asyncArch, dest1, {{ stripComponents: 1, overwrite: true }});
if (exOverwrite.filesExtracted !== 2) throw new Error("overwrite extract failed");

// Zip bomb rejection maps to VAEL_ARCHIVE_ZIP_BOMB
const bombPayload = new Uint8Array(2 * 1024 * 1024);
const bombZip = packBytesSync([{{ path: "zeros.bin", data: bombPayload }}], {{ format: "zip", level: 9 }});
const bombPath = `${{root}}/bomb.zip`;
writeFile(bombPath, bombZip);
let bombErr = null;
try {{
    unpackBytesSync(bombZip, {{ limits: {{ maxCompressionRatio: 100 }} }});
}} catch (err) {{
    bombErr = err;
}}
if (!(bombErr instanceof ArchiveError) || bombErr.code !== "VAEL_ARCHIVE_ZIP_BOMB") {{
    throw new Error(`expected VAEL_ARCHIVE_ZIP_BOMB, got ${{bombErr}}`);
}}

// Traversal rejection
let unsafeErr = null;
try {{
    packBytesSync([{{ path: "../escape.txt", data: "x" }}], {{ format: "tar" }});
}} catch (err) {{
    unsafeErr = err;
}}
if (!(unsafeErr instanceof ArchiveError) || unsafeErr.code !== "VAEL_ARCHIVE_UNSAFE_PATH") {{
    throw new Error(`expected VAEL_ARCHIVE_UNSAFE_PATH, got ${{unsafeErr}}`);
}}

// Strict own-property options & buffer safety
const shared = new SharedArrayBuffer(8);
const sharedView = new Uint8Array(shared);
const resizable = new ArrayBuffer(8, {{ maxByteLength: 16 }});
const resView = new Uint8Array(resizable);
const det = new ArrayBuffer(8);
const detView = new Uint8Array(det);
det.transfer();

for (const [label, fn] of [
    ["detectFormat(shared)", () => detectFormat(sharedView)],
    ["detectFormat(res)", () => detectFormat(resView)],
    ["detectFormat(det)", () => detectFormat(detView)],
    ["unpackBytesSync(shared)", () => unpackBytesSync(sharedView)],
    ["unpackBytesSync(res)", () => unpackBytesSync(resView)],
    ["unpackBytesSync(det)", () => unpackBytesSync(detView)],
    ["packBytesSync(proxy)", () => packBytesSync([], new Proxy({{ format: "tar" }}, {{}}))],
    ["packBytesSync(proto)", () => packBytesSync([], Object.create({{ format: "tar" }}))],
    ["packBytesSync(unknownKey)", () => packBytesSync([], {{ format: "tar", unknownKey: 1 }})],
    ["unpackBytesSync(unknownKey)", () => unpackBytesSync(bombZip, {{ unknownKey: true }})],
    ["unpackBytesSync(getter)", () => unpackBytesSync(bombZip, {{ get format() {{ return "zip"; }} }})],
]) {{
    let threw = false;
    let detail = "did not throw";
    try {{
        fn();
    }} catch (err) {{
        threw = err instanceof TypeError;
        detail = `${{err?.name}}: ${{err?.code ?? ""}} ${{err?.message ?? err}}`;
    }}
    if (!threw) throw new Error(`expected TypeError for ${{label}}, got: ${{detail}}`);
}}
"#,
    );
    run_js(&script);
}
