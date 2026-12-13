use std::process::Command;

#[test]
fn native_addons_are_unsupported_without_a_loader() {
    let bin = env!("CARGO_BIN_EXE_vjs-lite");
    let flagged = Command::new(bin)
        .args(["--allow-native", "-e", "0"])
        .output()
        .unwrap();
    assert!(!flagged.status.success());
    assert!(String::from_utf8_lossy(&flagged.stderr).contains("ERR_NATIVE_UNSUPPORTED_ENGINE"));
    let entry = Command::new(bin).arg("./fixture.node").output().unwrap();
    assert!(!entry.status.success());
    assert!(String::from_utf8_lossy(&entry.stderr).contains("ERR_NATIVE_UNSUPPORTED_ENGINE"));
    #[cfg(feature = "node-compat")]
    {
        let output = Command::new(bin)
            .args([
                "-e",
                "import { dlopen } from 'node:process'; dlopen({ exports: {} }, './x.node')",
            ])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("ERR_NATIVE_UNSUPPORTED_ENGINE"));
    }
}
