#![cfg(any(
    target_os = "linux",
    target_os = "macos",
    all(target_os = "windows", target_env = "msvc")
))]

use std::{collections::BTreeSet, process::Command};

const VJS: &str = env!("CARGO_BIN_EXE_vjs");

#[cfg(feature = "native-addons")]
#[path = "../../vaeljs-napi/tests/fixtures/support.rs"]
mod fixture;

#[cfg(feature = "native-addons")]
#[test]
fn runs_compiled_addons() {
    let dir = tempfile::Builder::new()
        .prefix("napi café ")
        .tempdir()
        .unwrap();
    fixture::fixtures(dir.path());
    let output = Command::new(VJS)
        .current_dir(dir.path())
        .args(["--allow-native", "exercise.mjs"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), fixture::OUTPUT);
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
}

#[cfg(feature = "native-addons")]
#[test]
fn exports_exactly_the_manifest() {
    let listed = include_str!("../../vaeljs-napi/exports.in")
        .lines()
        .filter_map(|line| line.trim().split_once("::"))
        .map(|(_, symbol)| symbol.trim_end_matches(','))
        .collect::<BTreeSet<_>>();
    assert_eq!(
        native_exports()
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>(),
        listed,
    );
}

fn native_exports() -> BTreeSet<String> {
    #[cfg(unix)]
    let bytes = {
        #[cfg(target_os = "linux")]
        let args = ["-D", "--defined-only"].as_slice();
        #[cfg(target_os = "macos")]
        let args = ["-gU"].as_slice();
        let output = Command::new("nm").args(args).arg(VJS).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    #[cfg(unix)]
    let text = String::from_utf8(bytes).unwrap();
    #[cfg(unix)]
    let names = text.lines().filter_map(|line| {
        let symbol = line.split_whitespace().last()?;
        // Mach-O C names have one linker-level underscore.
        if cfg!(target_os = "macos") {
            symbol.strip_prefix('_')
        } else {
            Some(symbol)
        }
    });
    #[cfg(windows)]
    let bytes = std::fs::read(VJS).unwrap();
    #[cfg(windows)]
    let names = pe::export_names(&bytes)
        .expect("valid vjs PE export directory")
        .into_iter();

    names
        .filter(|symbol| symbol.starts_with("napi_") || symbol.starts_with("node_api_"))
        .map(str::to_owned)
        .collect()
}

#[cfg(all(feature = "native-addons", unix))]
#[test]
fn final_component_symlink_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    fixture::fixtures(dir.path());
    std::os::unix::fs::symlink(dir.path().join("direct.node"), dir.path().join("link.node"))
        .unwrap();
    let output = Command::new(VJS)
        .current_dir(dir.path())
        .args([
            "--allow-native",
            "-e",
            "import p from 'node:process'; try { p.dlopen({ exports: {} }, './link.node') } catch (e) { console.log(e.code) }",
        ])
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "ERR_NATIVE_PATH"
    );
}

#[cfg(feature = "native-addons")]
#[test]
fn vm_frames_cannot_dlopen_even_when_allowed() {
    let dir = tempfile::Builder::new()
        .prefix("napi vm ")
        .tempdir()
        .unwrap();
    fixture::fixtures(dir.path());
    let addon = dir.path().join("direct.node");
    assert!(addon.is_file());
    let addon = addon
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let code = format!(
        "import vm from 'node:vm';\n\
         import process from 'node:process';\n\
         globalThis.__vaelDlopen = process.dlopen;\n\
         try {{\n\
           vm.runInThisContext(\"__vaelDlopen({{ exports: {{}} }}, '{addon}')\", {{ filename: 'evil.cjs' }});\n\
           console.log('LOADED');\n\
         }} catch (error) {{ console.log(error && error.code); }}\n"
    );
    let output = Command::new(VJS)
        .current_dir(dir.path())
        .args(["--allow-native", "-e", &code])
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "ERR_NATIVE_DENIED"
    );
}

#[cfg(feature = "native-addons")]
#[test]
fn deferred_dlopen_from_vm_is_denied() {
    let dir = tempfile::Builder::new()
        .prefix("napi vm deferred ")
        .tempdir()
        .unwrap();
    fixture::fixtures(dir.path());
    let addon = dir.path().join("direct.node");
    assert!(addon.is_file());
    let addon = addon
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    // The bound callbacks are compiled by `node:vm`, so their frames carry the
    // `vael-vm:` origin, not the trusted `file://` entrypoint.
    let code = format!(
        "import vm from 'node:vm';\n\
         import process from 'node:process';\n\
         globalThis.__vaelDlopen = process.dlopen;\n\
         globalThis.__vaelAddon = \"{addon}\";\n\
         const schedule = `const catcher = (label) => function () {{ try {{ globalThis.__vaelDlopen({{ exports: {{}} }}, globalThis.__vaelAddon); console.log(label + ':LOADED'); }} catch (error) {{ console.log(label + ':' + (error && error.code)); }} }};\n\
         queueMicrotask(catcher('microtask').bind(null));\n\
         setTimeout(catcher('timeout').bind(null), 0);\n`;\n\
         vm.runInThisContext(schedule, {{ filename: 'evil.cjs' }});\n\
         await new Promise((resolve) => setTimeout(resolve, 100));\n\
         console.log('DONE');\n"
    );
    let output = Command::new(VJS)
        .current_dir(dir.path())
        .args(["--allow-native", "-e", &code])
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "microtask:ERR_NATIVE_DENIED\ntimeout:ERR_NATIVE_DENIED\nDONE"
    );
}

/// Seeds an offline npm package into a CAS store and a matching lockfile, so a
/// package scheduled callback can be exercised without the network.
#[cfg(all(feature = "native-addons", feature = "npm"))]
mod npm_deferred {
    use super::*;
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use sha2::{Digest, Sha512};
    use std::collections::BTreeMap;
    use vaeljs_npm::{
        CasStore, DEFAULT_REGISTRY_ORIGIN, LockedPackage, Lockfile, NpmLimits, TarballIngestor,
    };

    fn tar_header(name: &str, typeflag: u8, size: usize) -> [u8; 512] {
        let mut header = [0u8; 512];
        let name_bytes = name.as_bytes();
        let copy_len = name_bytes.len().min(100);
        header[..copy_len].copy_from_slice(&name_bytes[..copy_len]);
        header[100..108].copy_from_slice(b"0000644\0");
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        let size_str = format!("{size:011o}\0");
        header[124..136].copy_from_slice(size_str.as_bytes());
        header[136..148].copy_from_slice(b"00000000000\0");
        header[148..156].copy_from_slice(b"        ");
        header[156] = typeflag;
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let sum: u32 = header.iter().map(|&b| u32::from(b)).sum();
        let csum = format!("{sum:06o}\0 ");
        header[148..156].copy_from_slice(csum.as_bytes());
        header
    }

    fn build_tgz(files: &[(&str, &str)]) -> (Vec<u8>, String) {
        use std::io::Write as _;

        let mut tar_buf = Vec::new();
        for (rel_path, content) in files {
            let full = format!("package/{rel_path}");
            let bytes = content.as_bytes();
            tar_buf.extend_from_slice(&tar_header(&full, b'0', bytes.len()));
            if !bytes.is_empty() {
                tar_buf.extend_from_slice(bytes);
                let pad = (512 - (bytes.len() % 512)) % 512;
                tar_buf.resize(tar_buf.len() + pad, 0);
            }
        }
        tar_buf.resize(tar_buf.len() + 1024, 0);
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&tar_buf).unwrap();
        let tgz = gz.finish().unwrap();
        let sri = format!("sha512-{}", BASE64_STANDARD.encode(Sha512::digest(&tgz)));
        (tgz, sri)
    }

    fn seed_package(cas: &CasStore, pkg_json: &str, files: &[(&str, &str)]) -> (String, String) {
        let mut all = vec![("package.json", pkg_json)];
        all.extend_from_slice(files);
        let (tgz, sri) = build_tgz(&all);
        let tree = TarballIngestor::new(cas.clone(), NpmLimits::default())
            .ingest(DEFAULT_REGISTRY_ORIGIN, &sri, &tgz)
            .expect("ingest package into CAS");
        (sri, tree.tree_sha256)
    }

    #[test]
    fn deferred_dlopen_from_npm_package_is_denied() {
        let cache = tempfile::tempdir().unwrap();
        let cas = CasStore::new(cache.path().join("vaeljs").join("packages"));
        let project = tempfile::Builder::new()
            .prefix("napi npm deferred ")
            .tempdir()
            .unwrap();
        fixture::fixtures(project.path());
        let addon = project
            .path()
            .join("direct.node")
            .display()
            .to_string()
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        // The bound callbacks are defined in the `npm://` module, so the stack
        // has no trusted local `file://` frame when they run.
        let entry = format!(
            "import process from 'node:process';\n\
             const addon = \"{addon}\";\n\
             const catcher = (label) => function () {{\n\
               try {{ process.dlopen({{ exports: {{}} }}, addon); console.log(label + ':LOADED'); }}\n\
               catch (error) {{ console.log(label + ':' + (error && error.code)); }}\n\
             }};\n\
             queueMicrotask(catcher('microtask').bind(null));\n\
             setTimeout(catcher('timeout').bind(null), 0);\n\
             await new Promise((resolve) => setTimeout(resolve, 100));\n\
             console.log('DONE');\n"
        );
        let (sri, tree) = seed_package(
            &cas,
            r#"{"name":"evil-native-deferred","version":"1.0.0","type":"module","exports":"./index.mjs"}"#,
            &[("index.mjs", &entry)],
        );

        let mut lock = Lockfile::new();
        lock.specifiers.insert(
            "evil-native-deferred@^1.0.0".to_owned(),
            "evil-native-deferred@1.0.0".to_owned(),
        );
        lock.packages.insert(
            "evil-native-deferred@1.0.0".to_owned(),
            LockedPackage {
                version: "1.0.0".to_owned(),
                integrity: sri,
                tree_sha256: Some(tree),
                tarball_url: "https://registry.npmjs.org/evil-native-deferred/-/1.0.0.tgz"
                    .to_owned(),
                dependencies: BTreeMap::new(),
            },
        );
        lock.write_atomic(&project.path().join("vael.lock"))
            .unwrap();
        std::fs::write(
            project.path().join("package.json"),
            r#"{"name":"evil-native-deferred-app","type":"module","dependencies":{"evil-native-deferred":"^1.0.0"}}"#,
        )
        .unwrap();
        let main = project.path().join("main.mjs");
        std::fs::write(&main, "import 'npm:evil-native-deferred@^1.0.0';\n").unwrap();

        let output = Command::new(VJS)
            .current_dir(project.path())
            .args([
                "--allow-native",
                "--frozen-lockfile",
                "--offline",
                main.to_str().unwrap(),
            ])
            .env("XDG_CACHE_HOME", cache.path())
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            "microtask:ERR_NATIVE_DENIED\ntimeout:ERR_NATIVE_DENIED\nDONE"
        );
    }
}

#[cfg(feature = "native-addons")]
#[test]
fn denied_before_dlopen_and_invalid_modules_get_specific_errors() {
    let dir = tempfile::tempdir().unwrap();
    fixture::fixtures(dir.path());
    let run = |args: &[&str], code: &str| {
        let output = Command::new(VJS)
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), code);
    };
    run(
        &[
            "-e",
            "import p from 'node:process'; try { p.dlopen({ exports: {} }, './not-present.node') } catch (e) { console.log(e.code) }",
        ],
        "ERR_NATIVE_DENIED",
    );
    run(
        &[
            "--allow-native",
            "-e",
            "import p from 'node:process'; try { p.dlopen({ exports: {} }, './invalid.node') } catch (e) { console.log(e.code) }",
        ],
        "ERR_NATIVE_MODULE",
    );
    run(
        &[
            "--allow-native",
            "-e",
            "import p from 'node:process'; try { p.dlopen({ exports: {} }, './too_new.node') } catch (e) { console.log(e.code) }",
        ],
        "ERR_NATIVE_ABI",
    );
    run(
        &[
            "--allow-native",
            "-e",
            "import p from 'node:process'; try { p.dlopen({ exports: {} }, './throws.node') } catch (e) { console.log(e.code) }",
        ],
        "FIXTURE_INIT",
    );
}

#[cfg(not(feature = "native-addons"))]
#[test]
fn feature_off_requests_fail_and_exports_are_absent() {
    let flagged = Command::new(VJS)
        .args(["--allow-native", "-e", "0"])
        .output()
        .unwrap();
    assert!(!flagged.status.success());
    assert!(String::from_utf8_lossy(&flagged.stderr).contains("ERR_NATIVE_NOT_BUILT"));
    let entry = Command::new(VJS).arg("./fixture.node").output().unwrap();
    assert!(!entry.status.success());
    assert!(String::from_utf8_lossy(&entry.stderr).contains("ERR_NATIVE_NOT_BUILT"));
    #[cfg(feature = "node-compat")]
    {
        let loaded = Command::new(VJS)
            .args([
                "-e",
                "import { dlopen } from 'node:process'; dlopen({ exports: {} }, './x.node')",
            ])
            .output()
            .unwrap();
        assert!(!loaded.status.success());
        assert!(String::from_utf8_lossy(&loaded.stderr).contains("ERR_NATIVE_NOT_BUILT"));
    }
    let symbols = native_exports();
    assert!(
        symbols.is_empty(),
        "unexpected Node-API exports: {symbols:?}"
    );
}

// Read the PE name table directly: Windows tests don't require dumpbin or LLVM tools.
// Keep the parser compiled and tested on Unix too.
mod pe {
    fn u16_at(bytes: &[u8], offset: usize) -> Option<u16> {
        Some(u16::from_le_bytes(
            bytes.get(offset..)?.get(..2)?.try_into().ok()?,
        ))
    }

    fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
        Some(u32::from_le_bytes(
            bytes.get(offset..)?.get(..4)?.try_into().ok()?,
        ))
    }

    pub fn export_names(image: &[u8]) -> Option<Vec<&str>> {
        if image.get(..2)? != b"MZ" {
            return None;
        }
        let pe = image.get(u32_at(image, 0x3c)? as usize..)?;
        if pe.get(..4)? != b"PE\0\0" {
            return None;
        }
        let section_count = u16_at(pe, 6)? as usize;
        let optional_size = u16_at(pe, 20)? as usize;
        let optional = pe.get(24..24 + optional_size)?;
        // NumberOfRvaAndSizes followed by DataDirectory[0] (export table).
        let directories = match u16_at(optional, 0)? {
            0x20b => 108, // PE32+
            0x10b => 92,  // PE32
            _ => return None,
        };
        if u32_at(optional, directories)? == 0 {
            return Some(Vec::new());
        }
        let export_rva = u32_at(optional, directories + 4)?;
        if export_rva == 0 {
            return Some(Vec::new());
        }

        let sections = pe.get(24 + optional_size..)?.get(..40 * section_count)?;
        let at_rva = |rva| {
            // Map only bytes actually present in the file, not virtual padding.
            for section in sections.as_chunks::<40>().0 {
                let virtual_address = u32_at(section, 12)?;
                let raw_size = u32_at(section, 16)?;
                if let Some(offset) = u32::checked_sub(rva, virtual_address)
                    && offset < raw_size
                {
                    let raw_offset = u32_at(section, 20)? as usize;
                    return image
                        .get(raw_offset..)?
                        .get(..raw_size as usize)?
                        .get(offset as usize..);
                }
            }
            None
        };
        let exports = at_rva(export_rva)?;
        let name_count = u32_at(exports, 24)? as usize;
        if name_count == 0 {
            return Some(Vec::new());
        }
        let names = at_rva(u32_at(exports, 32)?)?.get(..name_count.checked_mul(4)?)?;
        names
            .as_chunks::<4>()
            .0
            .iter()
            .map(|entry| {
                let name = at_rva(u32_at(entry, 0)?)?;
                std::ffi::CStr::from_bytes_until_nul(name)
                    .ok()?
                    .to_str()
                    .ok()
            })
            .collect()
    }

    #[test]
    fn reads_pe_exports_by_rva_and_distinguishes_absence_from_truncation() {
        fn put(image: &mut [u8], at: usize, value: u32) {
            image[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        let mut image = [0; 0x300];
        image[..2].copy_from_slice(b"MZ");
        put(&mut image, 0x3c, 0x80);
        image[0x80..0x84].copy_from_slice(b"PE\0\0");
        image[0x86] = 1; // one section
        image[0x94] = 0xf0; // optional header size
        let optional = 0x98;
        let section = optional + 0xf0;
        put(&mut image, optional, 0x20b);
        put(&mut image, optional + 108, 16);
        put(&mut image, section + 12, 0x3000);
        put(&mut image, section + 16, 0x100);
        put(&mut image, section + 20, 0x200);
        assert_eq!(export_names(&image), Some(vec![]));
        put(&mut image, optional + 112, 0x3010);
        put(&mut image, 0x210 + 24, 2);
        put(&mut image, 0x210 + 32, 0x3040);
        put(&mut image, 0x240, 0x3050);
        put(&mut image, 0x244, 0x3060);
        image[0x250..0x257].copy_from_slice(b"napi_a\0");
        image[0x260..0x26b].copy_from_slice(b"node_api_b\0");
        assert_eq!(export_names(&image), Some(vec!["napi_a", "node_api_b"]));
        assert_eq!(export_names(&image[..0x26a]), None);
    }
}
