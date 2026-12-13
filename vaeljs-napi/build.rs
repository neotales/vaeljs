use std::{env, fs, path::PathBuf, process::ExitCode};

/// Fails the build with a single readable line instead of a raw panic.
fn fail(message: impl std::fmt::Display) -> ExitCode {
    eprintln!("error: {message}");
    ExitCode::FAILURE
}

fn try_main() -> Result<(), String> {
    println!("cargo:rerun-if-changed=exports.in");
    let names = include_str!("exports.in").lines().filter_map(|line| {
        let (_, name) = line.trim().split_once("::")?;
        Some(name.trim_end_matches(','))
    });
    let target = env::var("CARGO_CFG_TARGET_OS")
        .map_err(|_| "Cargo did not set CARGO_CFG_TARGET_OS".to_owned())?;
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
        other => {
            return Err(format!(
                "native-addons has no executable export configuration for target `{other}` \
                 (supported: linux, macos, windows-msvc)"
            ));
        }
    };
    let out_dir = env::var_os("OUT_DIR").ok_or_else(|| "Cargo did not set OUT_DIR".to_owned())?;
    let path = PathBuf::from(out_dir).join(filename);
    let display = path.to_string_lossy();
    // Compiler drivers split `-Wl,...` on commas and whitespace, so a path with
    // those bytes would silently become extra linker inputs or flags.
    if display.contains([',', '\n', '\r', '\t', ' ']) {
        return Err(format!(
            "OUT_DIR contains a comma or whitespace, which cannot be passed safely to the \
             linker: {display}"
        ));
    }
    fs::write(&path, text).map_err(|err| format!("cannot write {display}: {err}"))?;
    println!("cargo::metadata=export_flag={flag}{display}");
    Ok(())
}

fn main() -> ExitCode {
    match try_main() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => fail(message),
    }
}
