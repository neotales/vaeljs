fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // Windows defaults the main thread to 1 MiB. Linux and macOS give the
    // process 8 MiB, which deep nested `inspect` in `fmt.test.js` needs.
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os == "windows" && target_env == "msvc" {
        println!("cargo:rustc-link-arg-bin=vjs-lite=/STACK:8388608");
    } else if target_os == "windows" && target_env == "gnu" {
        println!("cargo:rustc-link-arg-bin=vjs-lite=-Wl,--stack,8388608");
    }
}
