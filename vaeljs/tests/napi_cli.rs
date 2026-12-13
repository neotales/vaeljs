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
