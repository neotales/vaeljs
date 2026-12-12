use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=exports.in");
    let names = include_str!("exports.in").lines().filter_map(|line| {
        let (_, name) = line.trim().split_once("::")?;
        Some(name.trim_end_matches(','))
    });
    let path = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR")).join("napi.exports");
    let target = env::var("CARGO_CFG_TARGET_OS").expect("Cargo target OS");
    let (text, flag) = match target.as_str() {
        "linux" => (
            format!("{{\n{};\n}};\n", names.collect::<Vec<_>>().join(";\n")),
            "-Wl,--export-dynamic-symbol-list=",
        ),
        "macos" => (
            names.map(|name| format!("_{name}\n")).collect(),
            "-Wl,-exported_symbols_list,",
        ),
        "windows" if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") => (
            format!("EXPORTS\n{}\n", names.collect::<Vec<_>>().join("\n")),
            "/DEF:",
        ),
        _ => panic!("native-addons has no executable export configuration for this target"),
    };
    fs::write(&path, text).expect("write Node-API export manifest");
    println!("cargo::metadata=export_flag={flag}{}", path.display());
}
