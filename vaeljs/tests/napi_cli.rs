#![cfg(target_os = "linux")]

use std::process::Command;

const VJS: &str = env!("CARGO_BIN_EXE_vjs");

#[cfg(feature = "native-addons")]
#[path = "../../vaeljs-napi/tests/fixtures/support.rs"]
mod fixture;

#[cfg(feature = "native-addons")]
#[test]
fn runs_compiled_addons_and_exports_the_manifest() {
    use std::collections::BTreeSet;
    let dir = tempfile::tempdir().unwrap();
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

    let listed = include_str!("../../vaeljs-napi/exports.in")
        .lines()
        .filter_map(|line| line.trim().split_once("::"))
        .map(|(_, symbol)| symbol.trim_end_matches(','))
        .collect::<BTreeSet<_>>();
    let output = Command::new("nm")
        .args(["-D", "--defined-only", VJS])
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        text.lines()
            .filter_map(|line| line.split_whitespace().last())
            .filter(|symbol| symbol.starts_with("napi_") || symbol.starts_with("node_api_"))
            .collect::<BTreeSet<_>>(),
        listed,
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
    let symbols = Command::new("nm")
        .args(["-D", "--defined-only", VJS])
        .output()
        .unwrap();
    assert!(symbols.status.success());
    assert!(!String::from_utf8_lossy(&symbols.stdout).contains(" napi_"));
    assert!(!String::from_utf8_lossy(&symbols.stdout).contains(" node_api_"));
}
