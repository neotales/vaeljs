fn main() {
    if std::env::var_os("CARGO_FEATURE_NATIVE_ADDONS").is_some() {
        let flag = std::env::var("DEP_VAELJS_NODE_API_EXPORT_FLAG").expect("Node-API export flag");
        println!("cargo:rustc-link-arg-bin=vjs={flag}");
    }
}
