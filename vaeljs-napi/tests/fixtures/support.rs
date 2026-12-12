use std::{fs, path::Path, process::Command};

pub const OUTPUT: &str = concat!(
    "sync=42 strings=native café,☃🙂 class=42 buffer=7,19,9\n",
    "exception=native throw resolve/reject=ok async=73 tsfn=99 constructor=17\n"
);

pub fn fixtures(dir: &Path) {
    fs::write(dir.join("napi.h"), include_bytes!("napi.h")).unwrap();
    fs::write(dir.join("direct.c"), include_bytes!("direct.c")).unwrap();
    fs::write(dir.join("constructor.c"), include_bytes!("constructor.c")).unwrap();
    fs::write(dir.join("exercise.mjs"), include_bytes!("exercise.mjs")).unwrap();
    fs::write(
        dir.join("invalid.c"),
        "int not_an_addon(void) { return 1; }\n",
    )
    .unwrap();
    fs::write(
        dir.join("too_new.c"),
        "#include <stdint.h>\nint32_t node_api_module_get_api_version_v1(void) { return 9; }\n",
    )
    .unwrap();
    fs::write(
        dir.join("throws.c"),
        "#include \"napi.h\"\nnapi_value napi_register_module_v1(napi_env env, napi_value exports) { (void)exports; napi_throw_error(env, \"FIXTURE_INIT\", \"initializer threw\"); return NULL; }\n",
    )
    .unwrap();
    for name in ["direct", "constructor", "invalid", "too_new", "throws"] {
        let output = Command::new("cc")
            .current_dir(dir)
            .args([
                "-std=c11", "-Wall", "-Wextra", "-Werror", "-shared", "-fPIC", "-pthread",
            ])
            .args([format!("{name}.c"), "-o".into(), format!("{name}.node")])
            .output()
            .expect("system CC is required for native-addon execution tests");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
