//! Import attributes: `json`, `text`, and `bytes` on the V8 runtime.

use std::fs;
use std::path::{Path, PathBuf};

use vaeljs_core::Runtime;

fn write_bytes(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(&path, bytes).expect("write bytes");
    path
}

fn write(dir: &Path, name: &str, source: &str) -> PathBuf {
    write_bytes(dir, name, source.as_bytes())
}

fn run(dir: &Path, source: &str) -> Result<(), String> {
    let file = write(dir, "main.js", source);
    Runtime::new()
        .expect("runtime")
        .run_file(&file)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[test]
fn json_text_and_bytes_static_reexport_and_dynamic() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(
        dir.path(),
        "data.json",
        "{\"n\":1,\"__proto__\":{\"admin\":true},\"ok\":true}\n",
    );
    write(dir.path(), "note.txt", "hello\u{2028}there");
    write_bytes(dir.path(), "blob.bin", &[0x00, 0xff, 0x80, 0xfe, 0x01]);
    write(
        dir.path(),
        "mod.js",
        "export const value = 7;\nexport const label = \"mod\";\n",
    );
    write(
        dir.path(),
        "reexport.js",
        "export { default as data } from \"./data.json\" with { type: \"json\" };\n",
    );
    let error = run(
        dir.path(),
        r#"
import data from "./data.json" with { type: "json" };
import again from "./data.json" with { type: "json" };
import { data as reexported } from "./reexport.js";
import note from "./note.txt" with { type: "text" };
import noteAgain from "./note.txt" with { type: "text" };
import bytes from "./blob.bin" with { type: "bytes" };
import bytesAgain from "./blob.bin" with { type: "bytes" };
import * as js from "./mod.js";
import text from "./mod.js" with { type: "text" };
import raw from "./mod.js" with { type: "bytes" };
const dynamic = await import("./data.json", { with: { type: "json" } });
const dynamicText = await import("./note.txt", { with: { type: "text" } });
const dynamicBytes = await import("./blob.bin", { with: { type: "bytes" } });
if (data !== again || data !== dynamic.default || data !== reexported) {
  throw new Error("json identity");
}
if (JSON.stringify(Object.keys(dynamic)) !== '["default"]') throw new Error("json keys " + Object.keys(dynamic));
if (!Object.hasOwn(data, "__proto__")) throw new Error("proto own");
if (Object.getPrototypeOf(data) !== Object.prototype) throw new Error("proto chain");
if (data.admin !== undefined) throw new Error("proto pollution");
data.n = 2;
if (again.n !== 2) throw new Error("json mutability");
if (note !== "hello\u2028there" || note !== noteAgain || note !== dynamicText.default) throw new Error("text");
if (!(bytes instanceof Uint8Array) || bytes !== bytesAgain || bytes !== dynamicBytes.default) throw new Error("bytes identity");
if (bytes.length !== 5 || bytes[0] !== 0 || bytes[1] !== 255 || bytes[2] !== 128 || bytes[3] !== 254 || bytes[4] !== 1) {
  throw new Error("bytes round trip");
}
if (js.value !== 7) throw new Error("js still executes");
if (text !== 'export const value = 7;\nexport const label = "mod";\n') throw new Error("text of js " + JSON.stringify(text));
if (!(raw instanceof Uint8Array) || raw.length !== text.length) throw new Error("bytes of js");
for (let i = 0; i < raw.length; i += 1) {
  if (raw[i] !== text.charCodeAt(i)) throw new Error("byte " + i);
}
"#,
    );
    assert!(error.is_ok(), "{error:?}");
}

#[test]
fn hijacked_json_parse_and_uint8array_do_not_change_attribute_modules() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(
        dir.path(),
        "data.json",
        "{\"n\":1,\"__proto__\":{\"admin\":true},\"ok\":true}\n",
    );
    write_bytes(dir.path(), "data.bin", &[0x00, 0xff, 0x80, 0xfe, 0x01]);
    write(dir.path(), "bad.json", "{");
    let error = run(
        dir.path(),
        r#"
const OriginalUint8Array = Uint8Array;
globalThis.JSON.parse = () => ({ hijacked: true });
globalThis.Uint8Array = function () { throw new Error("hijacked"); };
String.prototype.charCodeAt = () => 0;
const json = await import("./data.json", { with: { type: "json" } });
const bytes = await import("./data.bin", { with: { type: "bytes" } });
if (json.default.hijacked === true || json.default.n !== 1 || json.default.ok !== true) {
  throw new Error("json hijacked " + JSON.stringify(json.default));
}
if (!Object.hasOwn(json.default, "__proto__")) throw new Error("proto own");
if (Object.getPrototypeOf(json.default) !== Object.prototype) throw new Error("proto chain");
if (json.default.admin !== undefined) throw new Error("proto pollution");
if (!(bytes.default instanceof OriginalUint8Array)) throw new Error("not a native Uint8Array");
if (bytes.default.length !== 5 || bytes.default[0] !== 0 || bytes.default[1] !== 255 || bytes.default[2] !== 128 || bytes.default[3] !== 254 || bytes.default[4] !== 1) {
  throw new Error("bytes hijacked");
}
let failed = false;
try {
  await import("./bad.json", { with: { type: "json" } });
} catch (error) {
  failed = true;
  if (!String(error).includes("SyntaxError")) throw new Error("expected SyntaxError: " + error);
}
if (!failed) throw new Error("invalid JSON was accepted");
"#,
    );
    assert!(error.is_ok(), "{error:?}");
}

#[test]
fn attribute_failures_are_closed() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(dir.path(), "data.json", "{\"n\":1}\n");
    write(dir.path(), "bad.json", "{");
    write(dir.path(), "mod.js", "export const value = 1;\n");
    write_bytes(dir.path(), "bin.dat", &[0xff, 0xfe]);
    let cases = [
        (
            "import data from \"./data.json\";\n",
            "ERR_IMPORT_ATTRIBUTE_MISSING",
        ),
        (
            "import data from \"./mod.js\" with { type: \"json\" };\n",
            "ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE",
        ),
        (
            "import data from \"./bad.json\" with { type: \"json\" };\n",
            "SyntaxError",
        ),
        (
            "import data from \"./data.json\" with { type: \"css\" };\n",
            "ERR_IMPORT_ATTRIBUTE_UNSUPPORTED",
        ),
        (
            "import data from \"./data.json\" with { type: \"wasm\" };\n",
            "ERR_IMPORT_ATTRIBUTE_UNSUPPORTED",
        ),
        (
            "import data from \"./data.json\" with { type: \"json\", extra: \"1\" };\n",
            "ERR_IMPORT_ATTRIBUTE_UNSUPPORTED",
        ),
        (
            "import data from \"vael:path\" with { type: \"json\" };\n",
            "ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE",
        ),
        (
            "import data from \"node:path\" with { type: \"text\" };\n",
            "ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE",
        ),
        (
            "import data from \"./bin.dat\" with { type: \"text\" };\n",
            "ERR_IMPORT_ATTRIBUTE_TYPE_INCOMPATIBLE",
        ),
        (
            "import data from \"./data.json\" assert { type: \"json\" };\n",
            "SyntaxError",
        ),
    ];
    for (source, expected) in cases {
        let error = run(dir.path(), source).expect_err(source);
        assert!(error.contains(expected), "{source} -> {error}");
    }
}

#[test]
fn oversized_attribute_module_is_rejected() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut bytes = vec![b'a'; 16 * 1024 * 1024 + 1];
    bytes[0] = b'x';
    write_bytes(dir.path(), "big.txt", &bytes);
    let error = run(
        dir.path(),
        "import text from \"./big.txt\" with { type: \"text\" };\n",
    )
    .expect_err("oversized");
    assert!(
        error.contains("ERR_IMPORT_ATTRIBUTE_UNSUPPORTED") && error.contains("16"),
        "{error}"
    );
}

#[cfg(feature = "npm")]
mod npm_json {
    use std::io::Write;

    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use sha2::{Digest, Sha512};
    use vaeljs_core::{Runtime, RuntimeOptions};
    use vaeljs_npm::{
        CasStore, DEFAULT_REGISTRY_ORIGIN, LockedPackage, Lockfile, NpmLimits, TarballIngestor,
    };

    use super::*;

    fn tar_header(name: &str, size: usize) -> [u8; 512] {
        let mut header = [0u8; 512];
        let name_bytes = name.as_bytes();
        header[..name_bytes.len().min(100)]
            .copy_from_slice(&name_bytes[..name_bytes.len().min(100)]);
        header[100..108].copy_from_slice(b"0000644\0");
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        let size_str = format!("{size:011o}\0");
        header[124..136].copy_from_slice(size_str.as_bytes());
        header[136..148].copy_from_slice(b"00000000000\0");
        header[148..156].copy_from_slice(b"        ");
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let sum: u32 = header.iter().map(|&b| u32::from(b)).sum();
        let csum = format!("{sum:06o}\0 ");
        header[148..156].copy_from_slice(csum.as_bytes());
        header
    }

    fn seed(cas: &CasStore, files: &[(&str, &str)]) -> (String, String) {
        let mut tar = Vec::new();
        for (rel, content) in files {
            let full = format!("package/{rel}");
            let bytes = content.as_bytes();
            tar.extend_from_slice(&tar_header(&full, bytes.len()));
            tar.extend_from_slice(bytes);
            let pad = (512 - (bytes.len() % 512)) % 512;
            tar.resize(tar.len() + pad, 0);
        }
        tar.resize(tar.len() + 1024, 0);
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&tar).unwrap();
        let tgz = gz.finish().unwrap();
        let sri = format!("sha512-{}", BASE64_STANDARD.encode(Sha512::digest(&tgz)));
        let tree = TarballIngestor::new(cas.clone(), NpmLimits::default())
            .ingest(DEFAULT_REGISTRY_ORIGIN, &sri, &tgz)
            .expect("ingest");
        (sri, tree.tree_sha256)
    }

    fn run_npm(project: &Path, cache: &Path, script: &str, npm_cjs: bool) -> Result<(), String> {
        let main = write(project, "main.mjs", script);
        Runtime::with_options(
            RuntimeOptions::new()
                .with_npm_cache_dir(cache)
                .with_npm_cjs(npm_cjs),
        )
        .expect("runtime")
        .run_file(&main)
        .map(|_| ())
        .map_err(|error| error.to_string())
    }

    #[test]
    fn npm_esm_json_text_and_bytes_work_with_cjs_on_and_off() {
        let project = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let cas = CasStore::new(cache.path());
        let (sri, tree) = seed(
            &cas,
            &[
                (
                    "package.json",
                    r#"{"name":"boxes","version":"1.0.0","type":"module","exports":"./index.mjs"}"#,
                ),
                (
                    "index.mjs",
                    "import data from \"./boxes.json\" with { type: \"json\" };\nimport note from \"./note.txt\" with { type: \"text\" };\nexport const n = data.n;\nexport const noteText = note;\n",
                ),
                ("boxes.json", "{\"n\":3}\n"),
                ("note.txt", "boxed\n"),
            ],
        );
        let mut lock = Lockfile::new();
        lock.specifiers
            .insert("boxes@1.0.0".to_owned(), "boxes@1.0.0".to_owned());
        lock.packages.insert(
            "boxes@1.0.0".to_owned(),
            LockedPackage {
                version: "1.0.0".to_owned(),
                integrity: sri,
                tree_sha256: Some(tree),
                tarball_url: "https://registry.npmjs.org/boxes/-/boxes-1.0.0.tgz".to_owned(),
                dependencies: Default::default(),
            },
        );
        lock.write_atomic(&project.path().join("vael.lock"))
            .unwrap();
        let script = r#"
import { n, noteText } from "npm:boxes@1.0.0";
if (n !== 3) throw new Error("json " + n);
if (noteText !== "boxed\n") throw new Error("text " + noteText);
"#;
        run_npm(project.path(), cache.path(), script, true).expect("npm cjs on");
        run_npm(project.path(), cache.path(), script, false).expect("npm cjs off");
    }

    #[test]
    fn npm_wasm_bytes_load_and_untyped_import_fails() {
        let project = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let cas = CasStore::new(cache.path());
        let (sri, tree) = seed(
            &cas,
            &[
                (
                    "package.json",
                    r#"{"name":"boxes","version":"1.0.0","type":"module","exports":{".":"./index.mjs","./bad.mjs":"./bad.mjs"}}"#,
                ),
                (
                    "index.mjs",
                    "import bytes from \"./mod.wasm\" with { type: \"bytes\" };\nexport const n = bytes[0];\nexport const len = bytes.length;\n",
                ),
                ("bad.mjs", "import \"./mod.wasm\";\nexport const n = 1;\n"),
                ("mod.wasm", "\u{0}asm-bytes"),
            ],
        );
        let mut lock = Lockfile::new();
        lock.specifiers
            .insert("boxes@1.0.0".to_owned(), "boxes@1.0.0".to_owned());
        lock.packages.insert(
            "boxes@1.0.0".to_owned(),
            LockedPackage {
                version: "1.0.0".to_owned(),
                integrity: sri,
                tree_sha256: Some(tree),
                tarball_url: "https://registry.npmjs.org/boxes/-/boxes-1.0.0.tgz".to_owned(),
                dependencies: Default::default(),
            },
        );
        lock.write_atomic(&project.path().join("vael.lock"))
            .unwrap();
        let script = r#"
import { n, len } from "npm:boxes@1.0.0";
if (n !== 0 || len < 4) throw new Error("wasm bytes " + n + " " + len);
"#;
        run_npm(project.path(), cache.path(), script, false).expect("typed wasm bytes");
        let untyped = run_npm(
            project.path(),
            cache.path(),
            "import { n } from \"npm:boxes@1.0.0/bad.mjs\";\n",
            false,
        )
        .expect_err("untyped wasm");
        assert!(
            untyped.contains("WebAssembly") || untyped.contains("not implemented"),
            "{untyped}"
        );
    }
}
