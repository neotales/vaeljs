fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // Windows defaults the main thread to 1 MiB. Linux and macOS give the
    // process 8 MiB, which deep `inspect` walks in the CLI need.
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os == "windows" && target_env == "msvc" {
        println!("cargo:rustc-link-arg-bin=vjs=/STACK:8388608");
    } else if target_os == "windows" && target_env == "gnu" {
        println!("cargo:rustc-link-arg-bin=vjs=-Wl,--stack,8388608");
    }
    if std::env::var_os("CARGO_FEATURE_NATIVE_ADDONS").is_some() {
        let flag = std::env::var("DEP_VAELJS_NODE_API_EXPORT_FLAG").expect("Node-API export flag");
        println!("cargo:rustc-link-arg-bin=vjs={flag}");
    }
}
