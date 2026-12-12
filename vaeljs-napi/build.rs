use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=exports.in");
    let names = include_str!("exports.in").lines().filter_map(|line| {
        let (_, name) = line.trim().split_once("::")?;
        Some(name.trim_end_matches(','))
    });
    let target = env::var("CARGO_CFG_TARGET_OS").expect("Cargo target OS");
    let (text, flag, filename) = match target.as_str() {
        "linux" => (
            format!("{{\n{};\n}};\n", names.collect::<Vec<_>>().join(";\n")),
            "-Wl,--export-dynamic-symbol-list=",
            "napi.exports",
        ),
        "macos" => (
            // LC_MAIN still points to the executable entry point; main does not
            // need to be a symbol visible to dynamic libraries.
            names.map(|name| format!("_{name}\n")).collect(),
            "-Wl,-exported_symbols_list,",
            "napi.exports",
        ),
        "windows" if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") => (
            // An executable needs only EXPORTS, not a DLL's LIBRARY directive.
            format!("EXPORTS\n{}\n", names.collect::<Vec<_>>().join("\n")),
            "/DEF:",
            "napi.def",
        ),
        _ => panic!("native-addons has no executable export configuration for this target"),
    };
    let path = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR")).join(filename);
    fs::write(&path, text).expect("write Node-API export manifest");
    println!("cargo::metadata=export_flag={flag}{}", path.display());
}
