use std::{fs, path::Path, process::Command};

pub const OUTPUT: &str = concat!(
    "sync=42 strings=native café,☃🙂 class=42 buffer=7,19,9\n",
    "exception=native throw resolve/reject=ok async=73 tsfn=99 constructor=17\n"
);

pub fn fixtures(dir: &Path) {
    fs::write(dir.join("napi.h"), include_bytes!("napi.h")).unwrap();
    fs::write(dir.join("exercise.mjs"), include_bytes!("exercise.mjs")).unwrap();
    for (name, source) in [
        ("direct", include_str!("direct.c")),
        ("constructor", include_str!("constructor.c")),
        ("invalid", include_str!("invalid.c")),
        ("too_new", include_str!("too_new.c")),
        ("throws", include_str!("throws.c")),
    ] {
        fs::write(dir.join(format!("{name}.c")), source).unwrap();
        let output = compiler(name)
            .current_dir(dir)
            .output()
            .expect(if cfg!(windows) {
                "run native-addon tests from an MSVC developer shell (cl.exe and Windows SDK required)"
            } else {
                "system cc is required for native-addon execution tests"
            });
        assert!(
            output.status.success(),
            "compiling {name}.node failed ({})\n{}{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(dir.join(format!("{name}.node")).is_file());
    }
}

#[cfg(unix)]
fn compiler(name: &str) -> Command {
    let mut command = Command::new("cc");
    command.args([
        "-std=c11", "-Wall", "-Wextra", "-Werror", "-fPIC", "-pthread",
    ]);
    #[cfg(target_os = "linux")]
    command.arg("-shared");
    #[cfg(target_os = "macos")]
    command.args(["-dynamiclib", "-undefined", "dynamic_lookup"]);
    command.args([format!("{name}.c"), "-o".into(), format!("{name}.node")]);
    command
}

#[cfg(windows)]
fn compiler(name: &str) -> Command {
    // The Windows runner calls vcvars before Cargo and passes through its environment.
    let mut command = Command::new("cl.exe");
    command
        .args(["/nologo", "/LD", "/std:c11", "/W4", "/WX", "/utf-8"])
        .arg(format!("{name}.c"))
        .args(["/link".into(), format!("/OUT:{name}.node")]);
    command
}
