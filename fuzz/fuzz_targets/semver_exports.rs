#![no_main]

use libfuzzer_sys::fuzz_target;
use vaeljs_npm::{
    ExportsResolver, NpmRange, NpmSpecifier, NpmVersion, PackageJson, VersionConstraint,
};

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };

    let _ = NpmVersion::parse(text);
    let _ = NpmRange::parse(text);
    let _ = VersionConstraint::parse(text);
    let _ = NpmSpecifier::parse(text);

    if let Ok(pkg) = PackageJson::parse_str(text)
        && let Some(exports) = &pkg.exports
    {
        let name = pkg.name.as_deref().unwrap_or("fuzz-pkg");
        for sub in [None, Some("index"), Some("sub/mod")] {
            if let Ok(target) = ExportsResolver::resolve_exports_target(exports, name, sub) {
                assert!(!target.starts_with('/'));
                assert!(target.split('/').all(|seg| seg != ".."));
            }
        }
    }
});
