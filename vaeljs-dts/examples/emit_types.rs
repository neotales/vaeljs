//! Zero-dependency declaration emitter example for `vaeljs-dts`.
//!
//! Used by release packaging and CI to stage `types/` directories without
//! compiling the full `vjs` or `vjs-lite` runtime binaries.

#![forbid(unsafe_code)]

use std::ffi::OsString;
use std::io::{ErrorKind, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;

use vaeljs_dts::{Profile, render_bundle, write_types_dir};

fn parse_profile(value: &str) -> Result<Profile, String> {
    match value {
        "lite" => Ok(Profile::Lite),
        "v8" => Ok(Profile::V8),
        _ => Err(format!(
            "invalid profile `{value}`: expected `lite` or `v8`"
        )),
    }
}

fn parse_args(args: &[OsString]) -> Result<Option<(Profile, Option<PathBuf>)>, String> {
    if args.len() == 1 && matches!(args[0].to_str(), Some("-h" | "--help")) {
        return Ok(None);
    }

    let mut profile: Option<Profile> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut index = 0;

    while let Some(arg) = args.get(index) {
        let Some(value) = arg.to_str() else {
            return Err("arguments must be valid UTF-8".to_string());
        };
        if value == "--profile" {
            if profile.is_some() {
                return Err("`--profile` cannot be specified more than once".to_string());
            }
            let raw = args
                .get(index + 1)
                .and_then(|s| s.to_str())
                .ok_or_else(|| "`--profile` requires `lite` or `v8`".to_string())?;
            profile = Some(parse_profile(raw)?);
            index += 2;
            continue;
        }
        if let Some(raw) = value.strip_prefix("--profile=") {
            if profile.is_some() {
                return Err("`--profile` cannot be specified more than once".to_string());
            }
            profile = Some(parse_profile(raw)?);
            index += 1;
            continue;
        }
        if value == "--out-dir" {
            if out_dir.is_some() {
                return Err("`--out-dir` cannot be specified more than once".to_string());
            }
            let raw = args
                .get(index + 1)
                .ok_or_else(|| "`--out-dir` requires a directory path".to_string())?;
            if raw.is_empty() {
                return Err("`--out-dir` requires a non-empty directory path".to_string());
            }
            out_dir = Some(PathBuf::from(raw));
            index += 2;
            continue;
        }
        if let Some(raw) = value.strip_prefix("--out-dir=") {
            if out_dir.is_some() {
                return Err("`--out-dir` cannot be specified more than once".to_string());
            }
            if raw.is_empty() {
                return Err("`--out-dir` requires a non-empty directory path".to_string());
            }
            out_dir = Some(PathBuf::from(raw));
            index += 1;
            continue;
        }
        return Err(format!("unexpected argument `{value}`"));
    }

    Ok(Some((profile.unwrap_or(Profile::Lite), out_dir)))
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let parsed = match parse_args(&args) {
        Ok(Some(v)) => v,
        Ok(None) => {
            println!("Usage: emit_types [--profile <lite|v8>] [--out-dir <dir>]");
            return ExitCode::SUCCESS;
        }
        Err(err) => {
            eprintln!("emit_types: {err}");
            return ExitCode::from(2);
        }
    };

    let (profile, out_dir) = parsed;
    match out_dir {
        Some(dir) => match write_types_dir(profile, &dir) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("emit_types: cannot write `{}`: {err}", dir.display());
                ExitCode::FAILURE
            }
        },
        None => {
            let bundle = render_bundle(profile);
            let mut stdout = std::io::stdout().lock();
            match stdout
                .write_all(bundle.as_bytes())
                .and_then(|()| stdout.flush())
            {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) if err.kind() == ErrorKind::BrokenPipe => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("emit_types: cannot write stdout: {err}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}
