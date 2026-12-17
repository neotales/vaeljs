#![no_main]

use libfuzzer_sys::fuzz_target;
use url::Url;
use vaeljs_remote::github_url;
use vaeljs_remote::jsr::{
    PackageId, PackageMetadata, PackageVersion, Specifier, VersionConstraint, VersionMetadata,
    file_url, parse_module_url, validate_manifest_path,
};
use vaeljs_remote::{diagnostic_url, display_url, validate_url};

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };

    let _ = Specifier::parse(text);
    let _ = VersionConstraint::parse(text);
    let _ = validate_manifest_path(text);
    let _ = PackageMetadata::parse(text);
    if let Ok(constraint) = VersionConstraint::parse("1.0.0")
        && let Some(version) = constraint.exact
        && let Ok(package) = PackageId::new("std", "fs")
    {
        let ver = PackageVersion { package, version };
        let _ = VersionMetadata::parse(text, ver.clone());
        let _ = file_url(&ver, text);
    }

    if let Some(Ok(gh)) = github_url(text) {
        assert_eq!(gh.scheme(), "https");
    }

    if let Ok(url) = Url::parse(text) {
        if validate_url(&url).is_ok() {
            assert_eq!(url.scheme(), "https");
            assert!(url.username().is_empty());
            assert!(url.password().is_none());
        }
        let diag = diagnostic_url(&url);
        assert!(diag.query().is_none());
        assert!(diag.fragment().is_none());
        let _ = display_url(&url);
        let _ = parse_module_url(&url);
    }
});
