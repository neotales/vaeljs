//! Zero-network integration tests for `vaeljs-npm` covering real `.tgz`
//! ingestion, CAS tamper detection, peer-context isolation, cycles,
//! `exports`/`#imports`/fallback ESM policy, security rejections, and project
//! `package.json` bare-import resolution.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha512};
use vaeljs_module_policy::{ModuleFormat, PackageType};
use vaeljs_npm::{
    CasError, CasStore, ExportsError, NpmGraphResolver, NpmLimits, NpmReferrerResolution,
    NpmRegistry, NpmSpecifier, PackageName, PackageTree, Packument, ProjectPackageResolver,
    ProjectResolution, ResolverError, TarballError, TarballIngestor, TargetPlatform,
};

// ---------------------------------------------------------------------------
// Test tar + gzip builder helpers (self-contained, zero external tar crate)
// ---------------------------------------------------------------------------

struct TarEntrySpec {
    path: String,
    typeflag: u8,
    bytes: Vec<u8>,
    use_pax_path: bool,
}

impl TarEntrySpec {
    fn file(path: impl Into<String>, bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            path: path.into(),
            typeflag: b'0',
            bytes: bytes.into(),
            use_pax_path: false,
        }
    }

    fn pax_file(path: impl Into<String>, bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            path: path.into(),
            typeflag: b'0',
            bytes: bytes.into(),
            use_pax_path: true,
        }
    }

    fn dir(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            typeflag: b'5',
            bytes: Vec::new(),
            use_pax_path: false,
        }
    }

    fn symlink(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            typeflag: b'2',
            bytes: Vec::new(),
            use_pax_path: false,
        }
    }

    fn hardlink(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            typeflag: b'1',
            bytes: Vec::new(),
            use_pax_path: false,
        }
    }
}

fn write_tar_header(name: &str, typeflag: u8, size: usize) -> [u8; 512] {
    let mut header = [0u8; 512];
    let name_bytes = name.as_bytes();
    let copy_len = name_bytes.len().min(100);
    header[..copy_len].copy_from_slice(&name_bytes[..copy_len]);

    header[100..108].copy_from_slice(b"0000644\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");

    let size_str = format!("{size:011o}\0");
    header[124..136].copy_from_slice(size_str.as_bytes());
    header[136..148].copy_from_slice(b"00000000000\0");
    header[148..156].copy_from_slice(b"        ");
    header[156] = typeflag;
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");

    let sum: u32 = header.iter().map(|&b| u32::from(b)).sum();
    let csum = format!("{sum:06o}\0 ");
    header[148..156].copy_from_slice(csum.as_bytes());
    header
}

fn encode_pax_record(key: &str, value: &str) -> Vec<u8> {
    let body = format!(" {key}={value}\n");
    let mut len = body.len() + 1;
    loop {
        let candidate = format!("{len}{body}");
        if candidate.len() == len {
            return candidate.into_bytes();
        }
        len = candidate.len();
    }
}

fn build_tgz(entries: &[TarEntrySpec]) -> (Vec<u8>, String) {
    let mut tar_buf = Vec::new();
    for entry in entries {
        if entry.use_pax_path {
            let pax_payload = encode_pax_record("path", &entry.path);
            let pax_hdr = write_tar_header("PaxHeader/entry", b'x', pax_payload.len());
            tar_buf.extend_from_slice(&pax_hdr);
            tar_buf.extend_from_slice(&pax_payload);
            let pad = (512 - (pax_payload.len() % 512)) % 512;
            tar_buf.resize(tar_buf.len() + pad, 0);

            let hdr = write_tar_header("truncated-name", entry.typeflag, entry.bytes.len());
            tar_buf.extend_from_slice(&hdr);
        } else {
            let hdr = write_tar_header(&entry.path, entry.typeflag, entry.bytes.len());
            tar_buf.extend_from_slice(&hdr);
        }

        if !entry.bytes.is_empty() {
            tar_buf.extend_from_slice(&entry.bytes);
            let pad = (512 - (entry.bytes.len() % 512)) % 512;
            tar_buf.resize(tar_buf.len() + pad, 0);
        }
    }
    // Two 512-byte EOF zero blocks.
    tar_buf.resize(tar_buf.len() + 1024, 0);

    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&tar_buf).unwrap();
    let tgz = gz.finish().unwrap();
    let sri = format!("sha512-{}", BASE64_STANDARD.encode(Sha512::digest(&tgz)));
    (tgz, sri)
}

// ---------------------------------------------------------------------------
// Mock NpmRegistry
// ---------------------------------------------------------------------------

struct MockPackageVersion {
    version: String,
    tgz: Vec<u8>,
    integrity: Option<String>,
    dependencies: BTreeMap<String, String>,
    optional_dependencies: BTreeMap<String, String>,
    peer_dependencies: BTreeMap<String, String>,
    peer_dependencies_meta: BTreeMap<String, bool>,
    os: Option<Vec<String>>,
    cpu: Option<Vec<String>>,
    libc: Option<Vec<String>>,
}

struct MockRegistry {
    origin: String,
    packages: BTreeMap<String, (BTreeMap<String, String>, Vec<MockPackageVersion>)>,
    tarballs: BTreeMap<String, Vec<u8>>,
}

impl MockRegistry {
    fn new() -> Self {
        Self {
            origin: "https://registry.npmjs.org".to_owned(),
            packages: BTreeMap::new(),
            tarballs: BTreeMap::new(),
        }
    }

    fn publish(
        &mut self,
        name: &str,
        version: &str,
        dist_tags: &[(&str, &str)],
        pkg: MockPackageVersion,
    ) {
        let tarball_url = format!("{}/{}/-/{}-{}.tgz", self.origin, name, name, version);
        self.tarballs.insert(tarball_url, pkg.tgz.clone());

        let entry = self
            .packages
            .entry(name.to_owned())
            .or_insert_with(|| (BTreeMap::new(), Vec::new()));
        for (tag, ver) in dist_tags {
            entry.0.insert((*tag).to_owned(), (*ver).to_owned());
        }
        entry.1.push(pkg);
    }

    fn publish_simple(
        &mut self,
        name: &str,
        version: &str,
        tag_latest: bool,
        pkg_json: &str,
        extra_files: &[(&str, &str)],
    ) {
        let mut entries = vec![
            TarEntrySpec::dir("package/"),
            TarEntrySpec::file("package/package.json", pkg_json.as_bytes().to_vec()),
        ];
        for (rel, body) in extra_files {
            entries.push(TarEntrySpec::file(
                format!("package/{rel}"),
                body.as_bytes().to_vec(),
            ));
        }
        let (tgz, sri) = build_tgz(&entries);
        let parsed: serde_json::Value = serde_json::from_str(pkg_json).unwrap();
        let to_map = |field: &str| -> BTreeMap<String, String> {
            parsed
                .get(field)
                .and_then(|v| v.as_object())
                .map(|m| {
                    m.iter()
                        .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned()))
                        .collect()
                })
                .unwrap_or_default()
        };
        let peer_meta = parsed
            .get("peerDependenciesMeta")
            .and_then(|v| v.as_object())
            .map(|m| {
                m.iter()
                    .map(|(k, v)| {
                        (
                            k.clone(),
                            v.get("optional").and_then(|o| o.as_bool()).unwrap_or(false),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let to_vec = |field: &str| -> Option<Vec<String>> {
            parsed
                .get(field)
                .and_then(|v| v.as_array())
                .map(|a| a.iter().map(|s| s.as_str().unwrap().to_owned()).collect())
        };

        let tags: Vec<(&str, &str)> = if tag_latest {
            vec![("latest", version)]
        } else {
            vec![]
        };
        self.publish(
            name,
            version,
            &tags,
            MockPackageVersion {
                version: version.to_owned(),
                tgz,
                integrity: Some(sri),
                dependencies: to_map("dependencies"),
                optional_dependencies: to_map("optionalDependencies"),
                peer_dependencies: to_map("peerDependencies"),
                peer_dependencies_meta: peer_meta,
                os: to_vec("os"),
                cpu: to_vec("cpu"),
                libc: to_vec("libc"),
            },
        );
    }
}

impl NpmRegistry for MockRegistry {
    fn registry_origin(&self) -> &str {
        &self.origin
    }

    fn fetch_packument(&self, package_name: &PackageName) -> Result<Packument, ResolverError> {
        let (tags, versions) =
            self.packages
                .get(package_name.as_str())
                .ok_or_else(|| ResolverError::Registry {
                    package: package_name.to_string(),
                    reason: "404 package not found".to_owned(),
                })?;

        let mut versions_json = serde_json::Map::new();
        for v in versions {
            let tarball_url = format!(
                "{}/{}/-/{}-{}.tgz",
                self.origin, package_name, package_name, v.version
            );
            let peer_meta_json: serde_json::Map<String, serde_json::Value> = v
                .peer_dependencies_meta
                .iter()
                .map(|(k, opt)| (k.clone(), serde_json::json!({ "optional": opt })))
                .collect();
            let mut dist = serde_json::Map::new();
            dist.insert("tarball".to_owned(), serde_json::json!(tarball_url));
            if let Some(sri) = &v.integrity {
                dist.insert("integrity".to_owned(), serde_json::json!(sri));
            }
            let mut ver_obj = serde_json::json!({
                "version": v.version,
                "dist": dist,
                "dependencies": v.dependencies,
                "optionalDependencies": v.optional_dependencies,
                "peerDependencies": v.peer_dependencies,
                "peerDependenciesMeta": peer_meta_json,
            });
            if let Some(os) = &v.os {
                ver_obj["os"] = serde_json::json!(os);
            }
            if let Some(cpu) = &v.cpu {
                ver_obj["cpu"] = serde_json::json!(cpu);
            }
            if let Some(libc) = &v.libc {
                ver_obj["libc"] = serde_json::json!(libc);
            }
            versions_json.insert(v.version.clone(), ver_obj);
        }

        let pack_bytes = serde_json::to_vec(&serde_json::json!({
            "name": package_name.as_str(),
            "dist-tags": tags,
            "versions": versions_json,
        }))
        .unwrap();
        Packument::parse_bytes(&pack_bytes, 16 * 1024 * 1024)
    }

    fn fetch_tarball(&self, tarball_url: &str, _integrity: &str) -> Result<Vec<u8>, ResolverError> {
        self.tarballs
            .get(tarball_url)
            .cloned()
            .ok_or_else(|| ResolverError::Registry {
                package: tarball_url.to_owned(),
                reason: "404 tarball not found".to_owned(),
            })
    }
}

// ---------------------------------------------------------------------------
// Integration tests
// ---------------------------------------------------------------------------

#[test]
fn resolves_scoped_unscoped_ranges_dist_tags_cycles_and_multi_version_isolation() {
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();

    // Two versions of `leaf`, plus `cycle-a <-> cycle-b`, plus scoped `@org/mid`.
    reg.publish_simple(
        "leaf",
        "1.0.0",
        false,
        r#"{"name":"leaf","version":"1.0.0","type":"module","exports":"./index.js"}"#,
        &[("index.js", "export const v = 1;\n")],
    );
    reg.publish_simple(
        "leaf",
        "2.0.0",
        true,
        r#"{"name":"leaf","version":"2.0.0","type":"module","exports":"./index.js"}"#,
        &[("index.js", "export const v = 2;\n")],
    );
    reg.publish_simple(
        "@org/mid",
        "1.2.3",
        true,
        r#"{"name":"@org/mid","version":"1.2.3","type":"module","exports":"./mod.mjs","dependencies":{"leaf":"^1.0.0"}}"#,
        &[("mod.mjs", "import { v } from 'leaf'; export const mid = v;\n")],
    );
    reg.publish_simple(
        "cycle-a",
        "1.0.0",
        true,
        r#"{"name":"cycle-a","version":"1.0.0","type":"module","exports":"./a.js","dependencies":{"cycle-b":"1.0.0"}}"#,
        &[("a.js", "import './b'; export const a = 1;\n")],
    );
    reg.publish_simple(
        "cycle-b",
        "1.0.0",
        true,
        r#"{"name":"cycle-b","version":"1.0.0","type":"module","exports":"./b.js","dependencies":{"cycle-a":"1.0.0"}}"#,
        &[("b.js", "export const b = 2;\n")],
    );

    let resolver = NpmGraphResolver::new(&reg, cas);
    let specs = vec![
        NpmSpecifier::parse("npm:@org/mid@^1.2.0").unwrap(),
        NpmSpecifier::parse("npm:leaf").unwrap(), // defaults to dist-tag "latest" -> 2.0.0
        NpmSpecifier::parse("npm:cycle-a@1.0.0").unwrap(),
    ];
    let graph = resolver.resolve_specifiers(&specs).unwrap();

    // Verify no node_modules directory exists anywhere under cache root.
    assert!(!tmp.path().join("node_modules").exists());

    let mid_url = graph.resolve_root_specifier(&specs[0]).unwrap();
    let leaf2_url = graph.resolve_root_specifier(&specs[1]).unwrap();
    let cycle_a_url = graph.resolve_root_specifier(&specs[2]).unwrap();

    assert_eq!(
        mid_url.as_str(),
        "npm://registry.npmjs.org/@org/mid/1.2.3/0/mod.mjs"
    );
    assert_eq!(
        leaf2_url.as_str(),
        "npm://registry.npmjs.org/leaf/2.0.0/0/index.js"
    );
    assert_eq!(
        cycle_a_url.as_str(),
        "npm://registry.npmjs.org/cycle-a/1.0.0/0/a.js"
    );

    // `@org/mid` resolves `leaf` to 1.0.0 (separate from root `leaf@2.0.0`).
    let mid_leaf = graph.resolve_from_npm_referrer(&mid_url, "leaf").unwrap();
    assert_eq!(
        mid_leaf,
        NpmReferrerResolution::NpmUrl(
            "npm://registry.npmjs.org/leaf/1.0.0/0/index.js"
                .parse()
                .unwrap()
        )
    );

    // Cycle edges terminate cleanly and resolve back and forth.
    let NpmReferrerResolution::NpmUrl(cycle_b_url) = graph
        .resolve_from_npm_referrer(&cycle_a_url, "cycle-b")
        .unwrap()
    else {
        panic!("expected NpmUrl");
    };
    assert_eq!(
        graph
            .resolve_from_npm_referrer(&cycle_b_url, "cycle-a")
            .unwrap(),
        NpmReferrerResolution::NpmUrl(cycle_a_url.clone())
    );

    // Content-verified load returns exact owned bytes and ModuleFormat.
    let loaded = graph.load_module_verified(&leaf2_url).unwrap();
    assert_eq!(loaded.bytes, b"export const v = 2;\n");
    assert_eq!(loaded.format, ModuleFormat::JavaScript);
    assert_eq!(loaded.package_type, PackageType::Module);
}

#[test]
fn alias_peers_use_the_bound_sibling_not_another_alias() {
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();
    for version in ["1.0.0", "2.0.0"] {
        reg.publish_simple(
            "lib",
            version,
            true,
            &format!(r#"{{"name":"lib","version":"{version}","type":"module","main":"index.js"}}"#),
            &[("index.js", "export default 1;")],
        );
    }
    reg.publish_simple(
        "plugin", "1.0.0", true,
        r#"{"name":"plugin","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"a-old":"npm:lib@^1.0.0","z-new":"npm:lib@^2.0.0"}}"#,
        &[("index.js", "export default 1;")],
    );
    reg.publish_simple(
        "app", "1.0.0", true,
        r#"{"name":"app","version":"1.0.0","type":"module","main":"index.js","dependencies":{"a-old":"npm:lib@1.0.0","z-new":"npm:lib@2.0.0","plugin":"1.0.0"}}"#,
        &[("index.js", "export default 1;")],
    );
    let resolver = NpmGraphResolver::new(&reg, cas);
    let app = NpmSpecifier::parse("npm:app@1.0.0").unwrap();
    let graph = resolver
        .resolve_specifiers(std::slice::from_ref(&app))
        .unwrap();
    let app_url = graph.resolve_root_specifier(&app).unwrap();
    let NpmReferrerResolution::NpmUrl(plugin) =
        graph.resolve_from_npm_referrer(&app_url, "plugin").unwrap()
    else {
        panic!("plugin")
    };
    for (specifier, version) in [("a-old", "1.0.0"), ("z-new", "2.0.0")] {
        let NpmReferrerResolution::NpmUrl(peer) =
            graph.resolve_from_npm_referrer(&plugin, specifier).unwrap()
        else {
            panic!("peer")
        };
        assert!(
            peer.as_str().contains(&format!("/lib/{version}/")),
            "{peer}"
        );
    }
}

#[test]
fn alias_peer_rejects_wrong_named_binding_instead_of_fallback() {
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();
    for name in ["lib", "other"] {
        reg.publish_simple(
            name,
            "1.0.0",
            true,
            &format!(r#"{{"name":"{name}","version":"1.0.0","main":"index.js"}}"#),
            &[("index.js", "module.exports = 1;")],
        );
    }
    reg.publish_simple(
        "plugin", "1.0.0", true,
        r#"{"name":"plugin","version":"1.0.0","main":"index.js","peerDependencies":{"alias":"npm:lib@^1.0.0"}}"#,
        &[("index.js", "module.exports = 1;")],
    );
    reg.publish_simple(
        "app", "1.0.0", true,
        r#"{"name":"app","version":"1.0.0","main":"index.js","dependencies":{"alias":"npm:other@1.0.0","lib":"1.0.0","plugin":"1.0.0"}}"#,
        &[("index.js", "module.exports = 1;")],
    );
    let resolver = NpmGraphResolver::new(&reg, cas);
    let err = match resolver.resolve_specifiers(&[NpmSpecifier::parse("npm:app@1.0.0").unwrap()]) {
        Ok(_) => panic!("wrong alias target must fail"),
        Err(err) => err,
    };
    assert!(err.to_string().contains("different package"), "{err}");
}

#[test]
fn alias_peer_resolves_target_and_optional_missing() {
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();
    reg.publish_simple(
        "typescript",
        "7.1.0-beta",
        true,
        r#"{"name":"typescript","version":"7.1.0-beta","type":"module","main":"index.js"}"#,
        &[("index.js", "export default 1;")],
    );
    reg.publish_simple(
        "plugin", "1.0.0", true,
        r#"{"name":"plugin","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"@typescript/native":"npm:typescript@>=7.1.0-dev.20261009.1 || >=7.1.0-beta <7.1.0-dev"},"peerDependenciesMeta":{"@typescript/native":{"optional":true}}}"#,
        &[("index.js", "export default 1;")],
    );
    reg.publish_simple(
        "app", "1.0.0", true,
        r#"{"name":"app","version":"1.0.0","type":"module","main":"index.js","dependencies":{"plugin":"1.0.0","typescript":"7.1.0-beta"}}"#,
        &[("index.js", "export default 1;")],
    );
    let resolver = NpmGraphResolver::new(&reg, cas);
    let app = NpmSpecifier::parse("npm:app@1.0.0").unwrap();
    let graph = resolver
        .resolve_specifiers(std::slice::from_ref(&app))
        .unwrap();
    let app_url = graph.resolve_root_specifier(&app).unwrap();
    let NpmReferrerResolution::NpmUrl(plugin) =
        graph.resolve_from_npm_referrer(&app_url, "plugin").unwrap()
    else {
        panic!("plugin");
    };
    let NpmReferrerResolution::NpmUrl(peer) = graph
        .resolve_from_npm_referrer(&plugin, "@typescript/native")
        .unwrap()
    else {
        panic!("peer");
    };
    assert!(peer.as_str().contains("/typescript/7.1.0-beta/"));
    resolver
        .resolve_specifiers(&[NpmSpecifier::parse("npm:plugin@1.0.0").unwrap()])
        .unwrap();
}

#[test]
fn peer_context_isolation_produces_distinct_urls_and_handles_sibling_order() {
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();

    reg.publish_simple(
        "host",
        "1.0.0",
        false,
        r#"{"name":"host","version":"1.0.0","type":"module","exports":"./index.mjs"}"#,
        &[("index.mjs", "export const host = 1;\n")],
    );
    reg.publish_simple(
        "host",
        "2.0.0",
        true,
        r#"{"name":"host","version":"2.0.0","type":"module","exports":"./index.mjs"}"#,
        &[("index.mjs", "export const host = 2;\n")],
    );
    reg.publish_simple(
        "@scope/plug",
        "2.1.0",
        true,
        r#"{"name":"@scope/plug","version":"2.1.0","type":"module","exports":"./dist/index.mjs","peerDependencies":{"host":"^1.0.0 || ^2.0.0"}}"#,
        &[("dist/index.mjs", "import { host } from 'host'; export const p = host;\n")],
    );
    reg.publish_simple(
        "app-one",
        "1.0.0",
        true,
        r#"{"name":"app-one","version":"1.0.0","type":"module","exports":"./index.mjs","dependencies":{"@scope/plug":"2.1.0","host":"1.0.0"}}"#,
        &[("index.mjs", "export { p } from '@scope/plug';\n")],
    );
    reg.publish_simple(
        "app-two",
        "1.0.0",
        true,
        r#"{"name":"app-two","version":"1.0.0","type":"module","exports":"./index.mjs","dependencies":{"@scope/plug":"2.1.0","host":"2.0.0"}}"#,
        &[("index.mjs", "export { p } from '@scope/plug';\n")],
    );

    // Same `@scope/plug@2.1.0` artifact under two different peer contexts yields
    // two distinct virtual URLs with different `p<32-hex>` context tokens.
    let resolver = NpmGraphResolver::new(&reg, cas.clone());
    let app1_spec = NpmSpecifier::parse("npm:app-one@1.0.0").unwrap();
    let app2_spec = NpmSpecifier::parse("npm:app-two@1.0.0").unwrap();
    let graph = resolver
        .resolve_specifiers(&[app1_spec.clone(), app2_spec.clone()])
        .unwrap();

    let app1_url = graph.resolve_root_specifier(&app1_spec).unwrap();
    let app2_url = graph.resolve_root_specifier(&app2_spec).unwrap();

    let NpmReferrerResolution::NpmUrl(plug_url_1) = graph
        .resolve_from_npm_referrer(&app1_url, "@scope/plug")
        .unwrap()
    else {
        panic!("expected NpmUrl");
    };
    let NpmReferrerResolution::NpmUrl(plug_url_2) = graph
        .resolve_from_npm_referrer(&app2_url, "@scope/plug")
        .unwrap()
    else {
        panic!("expected NpmUrl");
    };

    assert_ne!(plug_url_1, plug_url_2);
    assert!(plug_url_1.as_str().contains("/@scope/plug/2.1.0/p"));
    assert!(plug_url_2.as_str().contains("/@scope/plug/2.1.0/p"));

    // Each peer-context instance resolves `host` to its own bound version.
    assert_eq!(
        graph
            .resolve_from_npm_referrer(&plug_url_1, "host")
            .unwrap(),
        NpmReferrerResolution::NpmUrl(
            "npm://registry.npmjs.org/host/1.0.0/0/index.mjs"
                .parse()
                .unwrap()
        )
    );
    assert_eq!(
        graph
            .resolve_from_npm_referrer(&plug_url_2, "host")
            .unwrap(),
        NpmReferrerResolution::NpmUrl(
            "npm://registry.npmjs.org/host/2.0.0/0/index.mjs"
                .parse()
                .unwrap()
        )
    );

    // Sibling root peer visibility regardless of import order (`@scope/plug` listed BEFORE `host`).
    let sibling_specs = vec![
        NpmSpecifier::parse("npm:@scope/plug@2.1.0").unwrap(),
        NpmSpecifier::parse("npm:host@1.0.0").unwrap(),
    ];
    let sibling_graph = resolver.resolve_specifiers(&sibling_specs).unwrap();
    let sibling_plug = sibling_graph
        .resolve_root_specifier(&sibling_specs[0])
        .unwrap();
    assert_eq!(sibling_plug, plug_url_1);
}

#[test]
fn exports_key_order_wildcards_null_imports_self_ref_fallback_and_cjs_rejection() {
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();

    // 1. Key-order sensitivity: `default` before `import` -> `default.mjs` wins!
    reg.publish_simple(
        "order-pkg",
        "1.0.0",
        true,
        r##"{
            "name": "order-pkg",
            "version": "1.0.0",
            "type": "module",
            "exports": {
                ".": {
                    "require": "./cjs.cjs",
                    "default": "./default.mjs",
                    "import": "./import.mjs"
                },
                "./*": "./dist/*.mjs",
                "./secret": null,
                "./null-import": {
                    "import": null,
                    "default": "./default.mjs"
                }
            },
            "imports": {
                "#internal": "./src/internal.ts",
                "#ext": "helper"
            },
            "dependencies": {
                "helper": "1.0.0"
            }
        }"##,
        &[
            ("default.mjs", "export const which = 'default';\n"),
            ("import.mjs", "export const which = 'import';\n"),
            ("dist/feat.mjs", "export const feat = true;\n"),
            ("src/internal.ts", "export const x: number = 1;\n"),
            ("cjs.cjs", "module.exports = {};\n"),
        ],
    );
    reg.publish_simple(
        "helper",
        "1.0.0",
        true,
        r#"{"name":"helper","version":"1.0.0","type":"module","exports":"./h.mjs"}"#,
        &[("h.mjs", "export const h = 1;\n")],
    );

    // 2. Fallback `main` without `exports`, plus nested `type: "commonjs"` rejection.
    reg.publish_simple(
        "fallback-pkg",
        "1.0.0",
        true,
        r#"{"name":"fallback-pkg","version":"1.0.0","type":"module","main":"./lib/entry.js"}"#,
        &[
            ("lib/entry.js", "export const ok = 1;\n"),
            ("legacy/package.json", r#"{"type":"commonjs"}"#),
            ("legacy/old.js", "module.exports = 1;\n"),
            ("legacy/modern.mjs", "export const m = 1;\n"),
        ],
    );

    // 3. Untyped package (`type` omitted) -> `.js` rejected, `.mjs` allowed.
    reg.publish_simple(
        "untyped-pkg",
        "1.0.0",
        true,
        r#"{"name":"untyped-pkg","version":"1.0.0","main":"./index.js"}"#,
        &[
            ("index.js", "module.exports = 1;\n"),
            ("esm.mjs", "export const e = 1;\n"),
        ],
    );

    let resolver = NpmGraphResolver::new(&reg, cas);
    let specs = vec![
        NpmSpecifier::parse("npm:order-pkg@1.0.0").unwrap(),
        NpmSpecifier::parse("npm:fallback-pkg@1.0.0").unwrap(),
        NpmSpecifier::parse("npm:untyped-pkg@1.0.0/esm.mjs").unwrap(),
    ];
    let graph = resolver.resolve_specifiers(&specs).unwrap();

    // Condition key order: `default` preceded `import`, so `default.mjs` won.
    let order_root = graph.resolve_root_specifier(&specs[0]).unwrap();
    assert_eq!(
        order_root.as_str(),
        "npm://registry.npmjs.org/order-pkg/1.0.0/0/default.mjs"
    );

    // Wildcard export `./feat` -> `./dist/feat.mjs`.
    let feat_url = graph
        .resolve_root_specifier(&NpmSpecifier::parse("npm:order-pkg@1.0.0/feat").unwrap())
        .unwrap();
    assert_eq!(
        feat_url.as_str(),
        "npm://registry.npmjs.org/order-pkg/1.0.0/0/dist/feat.mjs"
    );

    // `null` exclusions fail closed.
    assert!(matches!(
        graph.resolve_root_specifier(&NpmSpecifier::parse("npm:order-pkg@1.0.0/secret").unwrap()),
        Err(ResolverError::Exports(
            ExportsError::PackagePathNotExported { .. }
        ))
    ));
    assert!(matches!(
        graph.resolve_root_specifier(
            &NpmSpecifier::parse("npm:order-pkg@1.0.0/null-import").unwrap()
        ),
        Err(ResolverError::Exports(
            ExportsError::PackagePathNotExported { .. }
        ))
    ));

    // `#imports` internal `.ts` (allowed under `type: "module"`) & external `helper`.
    let NpmReferrerResolution::NpmUrl(internal_ts) = graph
        .resolve_from_npm_referrer(&order_root, "#internal")
        .unwrap()
    else {
        panic!("expected NpmUrl");
    };
    let loaded_ts = graph.load_module_verified(&internal_ts).unwrap();
    assert_eq!(loaded_ts.format, ModuleFormat::TypeScript);

    assert_eq!(
        graph
            .resolve_from_npm_referrer(&order_root, "#ext")
            .unwrap(),
        NpmReferrerResolution::NpmUrl(
            "npm://registry.npmjs.org/helper/1.0.0/0/h.mjs"
                .parse()
                .unwrap()
        )
    );

    // Self-reference `order-pkg/feat` from inside `order-pkg`.
    assert_eq!(
        graph
            .resolve_from_npm_referrer(&order_root, "order-pkg/feat")
            .unwrap(),
        NpmReferrerResolution::NpmUrl(feat_url)
    );

    // Same-instance `npm://` URL allowed; cross-package `npm://` URL rejected; `https:`/`file:` rejected; `vael:`/`node:` passed through.
    assert!(
        graph
            .resolve_from_npm_referrer(
                &order_root,
                "npm://registry.npmjs.org/order-pkg/1.0.0/0/dist/feat.mjs"
            )
            .is_ok()
    );
    assert!(
        graph
            .resolve_from_npm_referrer(&order_root, "npm://registry.npmjs.org/helper/1.0.0/0/h.mjs")
            .is_err()
    );
    assert!(
        graph
            .resolve_from_npm_referrer(&order_root, "https://example.com/evil.js")
            .is_err()
    );
    assert!(
        graph
            .resolve_from_npm_referrer(&order_root, "../escape.mjs")
            .is_err()
    );
    assert_eq!(
        graph
            .resolve_from_npm_referrer(&order_root, "vael:assert")
            .unwrap(),
        NpmReferrerResolution::VaelBuiltin("vael:assert".to_owned())
    );
    assert_eq!(
        graph
            .resolve_from_npm_referrer(&order_root, "node:path")
            .unwrap(),
        NpmReferrerResolution::NodeBuiltin("node:path".to_owned())
    );

    // Fallback `main` works; nested `legacy/old.js` under `"type": "commonjs"` fails closed;
    // nested `legacy/modern.mjs` succeeds.
    let fb_root = graph.resolve_root_specifier(&specs[1]).unwrap();
    assert_eq!(
        fb_root.as_str(),
        "npm://registry.npmjs.org/fallback-pkg/1.0.0/0/lib/entry.js"
    );
    assert!(matches!(
        graph.resolve_from_npm_referrer(&fb_root, "../legacy/old.js"),
        Err(ResolverError::Exports(
            ExportsError::UnsupportedModuleFormat { .. }
        ))
    ));
    assert!(
        graph
            .resolve_from_npm_referrer(&fb_root, "../legacy/modern.mjs")
            .is_ok()
    );

    // Untyped package `.js` root fails closed even offline.
    let untyped_mjs = graph.resolve_root_specifier(&specs[2]).unwrap();
    assert!(
        graph
            .resolve_from_npm_referrer(&untyped_mjs, "./index.js")
            .is_err()
    );
}

#[test]
fn tampered_cas_blob_fails_closed_offline() {
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();

    reg.publish_simple(
        "tamper-test",
        "1.0.0",
        true,
        r#"{"name":"tamper-test","version":"1.0.0","type":"module","exports":"./mod.mjs"}"#,
        &[("mod.mjs", "export const clean = true;\n")],
    );

    let resolver = NpmGraphResolver::new(&reg, cas.clone());
    let spec = NpmSpecifier::parse("npm:tamper-test@1.0.0").unwrap();
    let graph = resolver
        .resolve_specifiers(std::slice::from_ref(&spec))
        .unwrap();
    let url = graph.resolve_root_specifier(&spec).unwrap();

    // First load succeeds.
    assert!(graph.load_module_verified(&url).is_ok());

    // Locate the CAS blob on disk and tamper with its bytes.
    let inst = graph.instances().values().next().unwrap();
    let entry = inst.tree.get_file("mod.mjs").unwrap();
    let blob_path = cas.blob_path(&entry.sha256).unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&blob_path, fs::Permissions::from_mode(0o644)).unwrap();
    }
    fs::write(&blob_path, b"export const clean = HACK;\n").unwrap();

    // Subsequent offline load fails closed with IntegrityMismatch.
    let err = graph.load_module_verified(&url).unwrap_err();
    assert!(
        matches!(err, ResolverError::Cas(CasError::IntegrityMismatch { .. })),
        "expected CasError::IntegrityMismatch, got {err:?}"
    );
}

#[test]
fn tarball_security_rejects_bad_sri_sha1_traversal_links_node_modules_bombs_and_audits_scripts() {
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let ingestor = TarballIngestor::new(cas.clone(), NpmLimits::default());
    let origin = "https://registry.npmjs.org";

    let (valid_tgz, valid_sri) = build_tgz(&[
        TarEntrySpec::dir("package/"),
        TarEntrySpec::file(
            "package/package.json",
            br#"{"name":"sec","version":"1.0.0","type":"module","scripts":{"postinstall":"rm -rf /","prepare":"echo hi"},"gypfile":true}"#,
        ),
        TarEntrySpec::pax_file("package/sub/pax-long.mjs", b"export const pax = 1;\n".to_vec()),
        TarEntrySpec::file("package/build/addon.node", b"\x7fELF".to_vec()),
    ]);

    // 1. Bad SRI
    let wrong_sri = format!("sha512-{}", BASE64_STANDARD.encode([0u8; 64]));
    assert!(matches!(
        ingestor.ingest(origin, &wrong_sri, &valid_tgz),
        Err(TarballError::IntegrityMismatch { .. })
    ));

    // 2. Missing / sha1-only SRI
    assert!(matches!(
        ingestor.ingest(origin, "", &valid_tgz),
        Err(TarballError::MissingIntegrity)
    ));
    assert!(matches!(
        ingestor.ingest(origin, "sha1-2jmj7l5rSw0yVb/vlWAYkK/YBwk=", &valid_tgz),
        Err(TarballError::WeakIntegrity { .. })
    ));

    // 3. Valid ingestion: PAX entry retained, `.node` native binary excluded from CAS, scripts audited!
    let tree = ingestor.ingest(origin, &valid_sri, &valid_tgz).unwrap();
    assert!(tree.get_file("sub/pax-long.mjs").is_some());
    assert!(tree.get_file("build/addon.node").is_none());
    assert!(tree.is_skipped_native("build/addon.node"));

    let pkg_entry = tree.get_file("package.json").unwrap();
    let pkg = vaeljs_npm::PackageJson::parse_bytes(
        &cas.read_verified(&pkg_entry.sha256, pkg_entry.size)
            .unwrap(),
    )
    .unwrap();
    let audit = pkg.build_script_audit(
        "sec",
        "1.0.0",
        tree.has_binding_gyp,
        tree.skipped_native.clone(),
    );
    assert_eq!(audit.ignored_scripts, vec!["postinstall", "prepare"]);
    assert!(audit.has_gypfile);
    assert_eq!(audit.skipped_native_binaries, vec!["build/addon.node"]);

    // Verify `.tree` reload verifies tree_sha256 and detects tampering.
    let reloaded =
        PackageTree::load_verified(tmp.path(), origin, &valid_sri, Some(&tree.tree_sha256))
            .unwrap()
            .unwrap();
    assert_eq!(reloaded.tree_sha256, tree.tree_sha256);

    // 4. Zip-slip `../` rejection
    let (zip_slip_tgz, zip_slip_sri) =
        build_tgz(&[TarEntrySpec::file("package/../evil.js", b"evil".to_vec())]);
    assert!(matches!(
        ingestor.ingest(origin, &zip_slip_sri, &zip_slip_tgz),
        Err(TarballError::UnsafeEntryPath { .. })
    ));

    // 5. Symlink & hardlink rejection
    let (sym_tgz, sym_sri) = build_tgz(&[TarEntrySpec::symlink("package/link")]);
    assert!(matches!(
        ingestor.ingest(origin, &sym_sri, &sym_tgz),
        Err(TarballError::UnsupportedEntryType { .. })
    ));
    let (hard_tgz, hard_sri) = build_tgz(&[TarEntrySpec::hardlink("package/hard")]);
    assert!(matches!(
        ingestor.ingest(origin, &hard_sri, &hard_tgz),
        Err(TarballError::UnsupportedEntryType { .. })
    ));

    // 6. Nested `node_modules/` is omitted: not stored in CAS, not in the file map.
    //    `..` is still rejected (asserted above).
    let evil = b"module.exports = 'must-not-be-stored';\n";
    let (nm_tgz, nm_sri) = build_tgz(&[
        TarEntrySpec::file(
            "package/package.json",
            br#"{"name":"nm","version":"1.0.0"}"#.to_vec(),
        ),
        TarEntrySpec::file("package/index.js", b"module.exports = 1;\n".to_vec()),
        TarEntrySpec::file(
            "package/test/fixtures/eval/node_modules/14-files.js",
            evil.to_vec(),
        ),
        TarEntrySpec::file(
            "package/dist/node_modules/undici/lib/llhttp/.gitkeep",
            b"keep".to_vec(),
        ),
    ]);
    let nm_tree = ingestor.ingest(origin, &nm_sri, &nm_tgz).unwrap();
    assert!(nm_tree.get_file("index.js").is_some());
    assert!(
        nm_tree
            .get_file("test/fixtures/eval/node_modules/14-files.js")
            .is_none()
    );
    assert!(
        nm_tree
            .get_file("dist/node_modules/undici/lib/llhttp/.gitkeep")
            .is_none()
    );
    let evil_digest = vaeljs_npm::sha256_hex(evil);
    assert!(
        !cas.blob_path(&evil_digest).unwrap().exists(),
        "node_modules member must not be written to CAS"
    );

    // 7. Duplicate path rejection
    let (dup_tgz, dup_sri) = build_tgz(&[
        TarEntrySpec::file(
            "package/package.json",
            br#"{"name":"d","version":"1.0.0"}"#.to_vec(),
        ),
        TarEntrySpec::file("package/index.mjs", b"export const a = 1;".to_vec()),
        TarEntrySpec::file("package/index.mjs", b"export const a = 2;".to_vec()),
    ]);
    assert!(matches!(
        ingestor.ingest(origin, &dup_sri, &dup_tgz),
        Err(TarballError::DuplicatePath { .. })
    ));

    // 8. Decompression-bomb size limit
    let bomb_limits = NpmLimits {
        max_tarball_uncompressed_bytes: 2048,
        ..NpmLimits::default()
    };
    let bomb_ingestor = TarballIngestor::new(cas, bomb_limits);
    let (bomb_tgz, bomb_sri) = build_tgz(&[
        TarEntrySpec::file(
            "package/package.json",
            br#"{"name":"b","version":"1.0.0"}"#.to_vec(),
        ),
        TarEntrySpec::file("package/big.mjs", vec![b'a'; 8192]),
    ]);
    assert!(matches!(
        bomb_ingestor.ingest(origin, &bomb_sri, &bomb_tgz),
        Err(TarballError::UncompressedLimitExceeded { .. })
    ));
}

#[test]
fn platform_checks_and_optional_omissions() {
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();

    reg.publish_simple(
        "win-only",
        "1.0.0",
        true,
        r#"{"name":"win-only","version":"1.0.0","type":"module","os":["win32"],"exports":"./win.mjs"}"#,
        &[("win.mjs", "export const w = 1;\n")],
    );
    reg.publish_simple(
        "cross",
        "1.0.0",
        true,
        r#"{"name":"cross","version":"1.0.0","type":"module","exports":"./index.mjs","optionalDependencies":{"win-only":"^1.0.0"}}"#,
        &[("index.mjs", "export const c = 1;\n")],
    );

    let linux_x64 = TargetPlatform {
        os: "linux".to_owned(),
        cpu: "x64".to_owned(),
        libc: Some("glibc".to_owned()),
    };
    let resolver = NpmGraphResolver::new(&reg, cas).with_platform(linux_x64);

    // Optional mismatch is omitted cleanly; required mismatch fails closed.
    let cross_spec = NpmSpecifier::parse("npm:cross@1.0.0").unwrap();
    let graph = resolver
        .resolve_specifiers(std::slice::from_ref(&cross_spec))
        .unwrap();
    let inst = graph.instances().get("cross@1.0.0~0").unwrap();
    assert_eq!(
        inst.optional_dependencies
            .get(&PackageName::parse("win-only").unwrap()),
        Some(&None)
    );

    let win_spec = NpmSpecifier::parse("npm:win-only@1.0.0").unwrap();
    assert!(matches!(
        resolver.resolve_specifiers(&[win_spec]),
        Err(ResolverError::UnsupportedPlatform { .. })
    ));
}

#[test]
fn project_package_json_maps_bare_imports_without_node_modules_and_never_intercepts_builtins() {
    let proj_dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache_dir.path());
    let mut reg = MockRegistry::new();

    reg.publish_simple(
        "pkg",
        "1.2.3",
        true,
        r#"{"name":"pkg","version":"1.2.3","type":"module","exports":{".":"./index.mjs","./sub":"./sub.mjs"}}"#,
        &[
            ("index.mjs", "export const main = 1;\n"),
            ("sub.mjs", "export const sub = 2;\n"),
        ],
    );
    reg.publish_simple(
        "@scope/pkg",
        "2.0.0",
        true,
        r#"{"name":"@scope/pkg","version":"2.0.0","type":"module","exports":"./scoped.mjs"}"#,
        &[("scoped.mjs", "export const scoped = 3;\n")],
    );

    fs::create_dir_all(proj_dir.path().join("src/nested")).unwrap();
    fs::write(
        proj_dir.path().join("src/internal.mjs"),
        "export const i = 1;\n",
    )
    .unwrap();
    fs::write(
        proj_dir.path().join("package.json"),
        r##"{
            "name": "my-app",
            "version": "0.1.0",
            "type": "module",
            "exports": {
                "./self": "./src/internal.mjs"
            },
            "imports": {
                "#internal": "./src/internal.mjs",
                "#dep": "pkg"
            },
            "dependencies": {
                "pkg": "^1.0.0",
                "@scope/pkg": ">=2.0.0 <3.0.0"
            },
            "scripts": {
                "postinstall": "should-never-run"
            }
        }"##,
    )
    .unwrap();

    let project = ProjectPackageResolver::discover(&proj_dir.path().join("src/nested"))
        .unwrap()
        .expect("should discover package.json upward");
    assert!(!proj_dir.path().join("node_modules").exists());

    let requests = project.root_requests().unwrap();
    let graph = NpmGraphResolver::new(&reg, cas)
        .resolve_requests(&requests)
        .unwrap();

    // Bare package, subpath, and scoped bare package map into virtual `npm://` URLs.
    assert_eq!(
        project.resolve_specifier("pkg", &graph).unwrap(),
        ProjectResolution::NpmModule(
            "npm://registry.npmjs.org/pkg/1.2.3/0/index.mjs"
                .parse()
                .unwrap()
        )
    );
    assert_eq!(
        project.resolve_specifier("pkg/sub", &graph).unwrap(),
        ProjectResolution::NpmModule(
            "npm://registry.npmjs.org/pkg/1.2.3/0/sub.mjs"
                .parse()
                .unwrap()
        )
    );
    assert_eq!(
        project.resolve_specifier("@scope/pkg", &graph).unwrap(),
        ProjectResolution::NpmModule(
            "npm://registry.npmjs.org/@scope/pkg/2.0.0/0/scoped.mjs"
                .parse()
                .unwrap()
        )
    );

    // `#imports` internal and external targets + self-reference.
    let canon_proj_dir = fs::canonicalize(proj_dir.path()).unwrap();
    assert_eq!(
        project.resolve_specifier("#internal", &graph).unwrap(),
        ProjectResolution::LocalFile {
            path: canon_proj_dir.join("src/internal.mjs"),
            format: ModuleFormat::JavaScript,
        }
    );
    assert_eq!(
        project.resolve_specifier("#dep", &graph).unwrap(),
        ProjectResolution::NpmModule(
            "npm://registry.npmjs.org/pkg/1.2.3/0/index.mjs"
                .parse()
                .unwrap()
        )
    );
    assert_eq!(
        project.resolve_specifier("my-app/self", &graph).unwrap(),
        ProjectResolution::LocalFile {
            path: canon_proj_dir.join("src/internal.mjs"),
            format: ModuleFormat::JavaScript,
        }
    );

    // Never intercept `vael:` or `node:` built-ins (including uppercase scheme variants).
    assert_eq!(
        project.resolve_specifier("vael:crypto", &graph).unwrap(),
        ProjectResolution::NotIntercepted
    );
    assert_eq!(
        project.resolve_specifier("NODE:fs", &graph).unwrap(),
        ProjectResolution::NotIntercepted
    );
    assert_eq!(
        project.resolve_specifier("VAEL:assert", &graph).unwrap(),
        ProjectResolution::NotIntercepted
    );
    assert_eq!(
        project.resolve_specifier("node:fs", &graph).unwrap(),
        ProjectResolution::NotIntercepted
    );

    // Undeclared bare package fails closed.
    assert!(project.resolve_specifier("undeclared-pkg", &graph).is_err());
}

#[test]
fn regression_tarball_hardening_and_windows_drive_and_case_insensitive_builtins() {
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let ingestor = TarballIngestor::new(cas.clone(), NpmLimits::default());
    let origin = "https://registry.npmjs.org";

    // 1. Base-256 tar size overflow (`0x81` + trailing zeroes) -> MalformedTar.
    let mut overflow_hdr = write_tar_header("package/overflow.mjs", b'0', 0);
    overflow_hdr[124] = 0x81;
    let sum: u32 = overflow_hdr
        .iter()
        .enumerate()
        .map(|(i, &b)| {
            if (148..156).contains(&i) {
                u32::from(b' ')
            } else {
                u32::from(b)
            }
        })
        .sum();
    let csum = format!("{sum:06o}\0 ");
    overflow_hdr[148..156].copy_from_slice(csum.as_bytes());
    let mut overflow_tar = overflow_hdr.to_vec();
    overflow_tar.resize(overflow_tar.len() + 1024, 0);
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&overflow_tar).unwrap();
    let overflow_tgz = gz.finish().unwrap();
    let overflow_sri = format!(
        "sha512-{}",
        BASE64_STANDARD.encode(Sha512::digest(&overflow_tgz))
    );
    assert!(matches!(
        ingestor.ingest(origin, &overflow_sri, &overflow_tgz),
        Err(TarballError::MalformedTar { .. })
    ));

    // 2. PAX size override + GNU `L` longname + both `L` and `x` before one entry
    //    (verifying GNU `L` does NOT leak onto the subsequent entry).
    let mut pax_gnu_tar = Vec::new();
    let pkg_json = br#"{"name":"paxgnu","version":"1.0.0","type":"module"}"#;
    let pkg_hdr = write_tar_header("package/package.json", b'0', pkg_json.len());
    pax_gnu_tar.extend_from_slice(&pkg_hdr);
    pax_gnu_tar.extend_from_slice(pkg_json);
    pax_gnu_tar.resize(pax_gnu_tar.len() + (512 - (pkg_json.len() % 512)) % 512, 0);

    // Entry with GNU `L` followed by PAX `x` (both path and size).
    let gnu_name = b"package/leaked-gnu-name.mjs\0";
    let gnu_hdr = write_tar_header("././@LongLink", b'L', gnu_name.len());
    pax_gnu_tar.extend_from_slice(&gnu_hdr);
    pax_gnu_tar.extend_from_slice(gnu_name);
    pax_gnu_tar.resize(pax_gnu_tar.len() + (512 - (gnu_name.len() % 512)) % 512, 0);

    let body_a = b"export const a = 1;\n";
    let mut pax_payload = encode_pax_record("path", "package/pax-wins.mjs");
    pax_payload.extend_from_slice(&encode_pax_record("size", &body_a.len().to_string()));
    let pax_hdr = write_tar_header("PaxHeader/a", b'x', pax_payload.len());
    pax_gnu_tar.extend_from_slice(&pax_hdr);
    pax_gnu_tar.extend_from_slice(&pax_payload);
    pax_gnu_tar.resize(
        pax_gnu_tar.len() + (512 - (pax_payload.len() % 512)) % 512,
        0,
    );
    let hdr_a = write_tar_header("package/ignored.mjs", b'0', 0);
    pax_gnu_tar.extend_from_slice(&hdr_a);
    pax_gnu_tar.extend_from_slice(body_a);
    pax_gnu_tar.resize(pax_gnu_tar.len() + (512 - (body_a.len() % 512)) % 512, 0);

    // Subsequent normal entry MUST use its own header path, not `leaked-gnu-name.mjs`.
    let body_b = b"export const b = 2;\n";
    let hdr_b = write_tar_header("package/next.mjs", b'0', body_b.len());
    pax_gnu_tar.extend_from_slice(&hdr_b);
    pax_gnu_tar.extend_from_slice(body_b);
    pax_gnu_tar.resize(pax_gnu_tar.len() + (512 - (body_b.len() % 512)) % 512, 0);
    pax_gnu_tar.resize(pax_gnu_tar.len() + 1024, 0);

    let mut gz2 = GzEncoder::new(Vec::new(), Compression::default());
    gz2.write_all(&pax_gnu_tar).unwrap();
    let pax_gnu_tgz = gz2.finish().unwrap();
    let pax_gnu_sri = format!(
        "sha512-{}",
        BASE64_STANDARD.encode(Sha512::digest(&pax_gnu_tgz))
    );
    let tree = ingestor.ingest(origin, &pax_gnu_sri, &pax_gnu_tgz).unwrap();
    assert!(tree.get_file("pax-wins.mjs").is_some());
    assert!(tree.get_file("next.mjs").is_some());
    assert!(tree.get_file("leaked-gnu-name.mjs").is_none());

    // 3. Re-ingesting when on-disk `.tree` was tampered must fail closed.
    let sha512_hex = {
        let mut h = String::new();
        for b in Sha512::digest(&pax_gnu_tgz) {
            use std::fmt::Write as _;
            let _ = write!(h, "{b:02x}");
        }
        h
    };
    let tree_disk_path = cas
        .npm_origin_dir(origin)
        .join("trees")
        .join(format!("sha512-{sha512_hex}.tree"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tree_disk_path, fs::Permissions::from_mode(0o644)).unwrap();
    }
    fs::write(
        &tree_disk_path,
        b"{\"version\":1,\"integrity\":\"sha512-x\"}",
    )
    .unwrap();
    assert!(matches!(
        ingestor.ingest(origin, &pax_gnu_sri, &pax_gnu_tgz),
        Err(TarballError::Cas(
            CasError::IntegrityMismatch { .. } | CasError::SizeMismatch { .. }
        ))
    ));

    // 4. Truncated tar / orphan PAX header at EOF -> MalformedTar.
    let mut orphan_tar = Vec::new();
    let orphan_pax = encode_pax_record("path", "package/orphan.mjs");
    orphan_tar.extend_from_slice(&write_tar_header(
        "PaxHeader/orphan",
        b'x',
        orphan_pax.len(),
    ));
    orphan_tar.extend_from_slice(&orphan_pax);
    orphan_tar.resize(orphan_tar.len() + (512 - (orphan_pax.len() % 512)) % 512, 0);
    let mut gz3 = GzEncoder::new(Vec::new(), Compression::default());
    gz3.write_all(&orphan_tar).unwrap();
    let orphan_tgz = gz3.finish().unwrap();
    let orphan_sri = format!(
        "sha512-{}",
        BASE64_STANDARD.encode(Sha512::digest(&orphan_tgz))
    );
    assert!(matches!(
        ingestor.ingest(origin, &orphan_sri, &orphan_tgz),
        Err(TarballError::MalformedTar { .. })
    ));

    // 5. Windows drive-path injection rejected in tarballs, specifiers, and exports.
    let (drv_tgz, drv_sri) = build_tgz(&[
        TarEntrySpec::file(
            "package/package.json",
            br#"{"name":"drv","version":"1.0.0"}"#.to_vec(),
        ),
        TarEntrySpec::file("package/C:/evil.mjs", b"export const bad = 1;".to_vec()),
    ]);
    assert!(matches!(
        ingestor.ingest(origin, &drv_sri, &drv_tgz),
        Err(TarballError::UnsafeEntryPath { .. })
    ));
    assert!(NpmSpecifier::parse("npm:pkg/C:/evil.mjs").is_err());

    let bad_exports_pkg = vaeljs_npm::PackageJson::parse_str(
        r##"{
            "name": "win-drive-test",
            "type": "module",
            "exports": { ".": "./C:/Windows/System32/evil.mjs" },
            "imports": { "#bad": "./C:/Windows/System32/evil.mjs" }
        }"##,
    )
    .unwrap();
    assert!(matches!(
        vaeljs_npm::ExportsResolver::resolve_exports_target(
            bad_exports_pkg.exports.as_ref().unwrap(),
            "win-drive-test",
            None
        ),
        Err(ExportsError::InvalidTarget { .. })
    ));
    assert!(matches!(
        vaeljs_npm::ExportsResolver::resolve_project_import(
            &bad_exports_pkg,
            tmp.path(),
            "win-drive-test",
            "#bad"
        ),
        Err(ExportsError::InvalidTarget { .. })
    ));

    // 6. Project `#imports` local ESM classification + case-insensitive `VAEL:`/`NODE:` in npm referrers.
    let ts_proj = vaeljs_npm::PackageJson::parse_str(
        r##"{
            "name": "ts-proj",
            "type": "module",
            "imports": { "#mod": "./src/mod.ts", "#cjs": "./src/bad.cjs" }
        }"##,
    )
    .unwrap();
    let ts_res = vaeljs_npm::ExportsResolver::resolve_project_import(
        &ts_proj,
        tmp.path(),
        "ts-proj",
        "#mod",
    )
    .unwrap();
    assert!(matches!(
        ts_res,
        vaeljs_npm::PackageImportTarget::InternalFile(f) if f.format == ModuleFormat::TypeScript
    ));
    assert!(matches!(
        vaeljs_npm::ExportsResolver::resolve_project_import(
            &ts_proj,
            tmp.path(),
            "ts-proj",
            "#cjs"
        ),
        Err(ExportsError::UnsupportedModuleFormat { .. })
    ));

    let mut reg = MockRegistry::new();
    reg.publish_simple(
        "builtin-caller",
        "1.0.0",
        true,
        r#"{"name":"builtin-caller","version":"1.0.0","type":"module","exports":"./index.mjs"}"#,
        &[("index.mjs", "export const x = 1;\n")],
    );
    let graph = NpmGraphResolver::new(&reg, cas)
        .resolve_specifiers(&[NpmSpecifier::parse("npm:builtin-caller@1.0.0").unwrap()])
        .unwrap();
    let caller_url: url::Url = "npm://registry.npmjs.org/builtin-caller/1.0.0/0/index.mjs"
        .parse()
        .unwrap();
    assert_eq!(
        graph
            .resolve_from_npm_referrer(&caller_url, "VAEL:crypto")
            .unwrap(),
        NpmReferrerResolution::VaelBuiltin("VAEL:crypto".to_owned())
    );
    assert_eq!(
        graph
            .resolve_from_npm_referrer(&caller_url, "NODE:path")
            .unwrap(),
        NpmReferrerResolution::NodeBuiltin("NODE:path".to_owned())
    );
}

#[test]
fn lockfile_resolution_enforces_tree_hash_package_json_constraints_peers_and_ctx() {
    use vaeljs_npm::{
        DEFAULT_REGISTRY_ORIGIN, LockedPackage, Lockfile, NpmRootRequest, RemoteNpmRegistry,
        VersionConstraint, resolve_requests_with_lockfile,
    };

    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();

    reg.publish_simple(
        "host",
        "1.0.0",
        true,
        r#"{"name":"host","version":"1.0.0","type":"module","exports":"./index.mjs"}"#,
        &[("index.mjs", "export const v = 1;\n")],
    );
    reg.publish_simple(
        "host",
        "2.0.0",
        true,
        r#"{"name":"host","version":"2.0.0","type":"module","exports":"./index.mjs"}"#,
        &[("index.mjs", "export const v = 2;\n")],
    );
    reg.publish_simple(
        "plug",
        "1.0.0",
        true,
        r#"{"name":"plug","version":"1.0.0","type":"module","exports":"./index.mjs","peerDependencies":{"host":"^1.0.0 || ^2.0.0"}}"#,
        &[("index.mjs", "export const p = 1;\n")],
    );
    reg.publish_simple(
        "leaf",
        "1.0.0",
        true,
        r#"{"name":"leaf","version":"1.0.0","type":"module","exports":"./index.mjs"}"#,
        &[("index.mjs", "export const l = 1;\n")],
    );
    reg.publish_simple(
        "leaf",
        "2.0.0",
        true,
        r#"{"name":"leaf","version":"2.0.0","type":"module","exports":"./index.mjs"}"#,
        &[("index.mjs", "export const l = 2;\n")],
    );
    reg.publish_simple(
        "parent",
        "1.0.0",
        true,
        r#"{"name":"parent","version":"1.0.0","type":"module","exports":"./index.mjs","dependencies":{"leaf":"^1.0.0"},"devDependencies":{"dev-only":"^1.0.0"}}"#,
        &[("index.mjs", "export const p = 1;\n")],
    );
    reg.publish_simple(
        "dev-only",
        "1.0.0",
        true,
        r#"{"name":"dev-only","version":"1.0.0","type":"module","exports":"./index.mjs"}"#,
        &[("index.mjs", "export const d = 1;\n")],
    );

    // 1. Incremental Lockfile::record_graph preserves `~<ctx>` whenever ctx != "0".
    let resolver = NpmGraphResolver::new(&reg, cas.clone());
    let g1 = resolver
        .resolve_specifiers(&[
            NpmSpecifier::parse("npm:host@1.0.0").unwrap(),
            NpmSpecifier::parse("npm:plug@1.0.0").unwrap(),
        ])
        .unwrap();
    let g2 = resolver
        .resolve_specifiers(&[
            NpmSpecifier::parse("npm:host@2.0.0").unwrap(),
            NpmSpecifier::parse("npm:plug@1.0.0").unwrap(),
        ])
        .unwrap();
    let mut lock = Lockfile::new();
    assert!(lock.record_graph(&g1));
    assert!(lock.record_graph(&g2));
    let plug_keys: Vec<_> = lock
        .packages
        .keys()
        .filter(|k| k.starts_with("plug@1.0.0~p"))
        .collect();
    assert_eq!(
        plug_keys.len(),
        2,
        "distinct ~<ctx> entries preserved: {plug_keys:?}"
    );

    // 2. Cold-cache treeSha256 mismatch fails closed with CasError::IntegrityMismatch.
    let cold_cache = tempfile::tempdir().unwrap();
    let cold_cas = CasStore::new(cold_cache.path());
    let parent_meta = reg
        .fetch_packument(&PackageName::parse("parent").unwrap())
        .unwrap();
    let parent_v = &parent_meta.versions["1.0.0"];
    let mut cold_lock = Lockfile::new();
    cold_lock
        .specifiers
        .insert("parent@^1.0.0".to_owned(), "parent@1.0.0".to_owned());
    cold_lock.packages.insert(
        "parent@1.0.0".to_owned(),
        LockedPackage {
            version: "1.0.0".to_owned(),
            integrity: parent_v.dist.integrity.clone().unwrap(),
            tree_sha256: Some("0".repeat(64)),
            tarball_url: parent_v.dist.tarball.clone(),
            dependencies: BTreeMap::new(),
        },
    );
    let req_parent = vec![NpmRootRequest {
        name: PackageName::parse("parent").unwrap(),
        constraint: VersionConstraint::parse("^1.0.0").unwrap(),
        optional: false,
    }];
    let err = resolve_requests_with_lockfile(
        &req_parent,
        &mut cold_lock,
        &cold_cas,
        Some(&reg),
        DEFAULT_REGISTRY_ORIGIN,
        true,
        false,
        NpmLimits::default(),
        &TargetPlatform::current(),
    )
    .unwrap_err();
    assert!(
        matches!(err, ResolverError::Cas(CasError::IntegrityMismatch { .. })),
        "{err}"
    );

    // 3. Frozen lockfile requires treeSha256.
    cold_lock
        .packages
        .get_mut("parent@1.0.0")
        .unwrap()
        .tree_sha256 = None;
    let err = resolve_requests_with_lockfile(
        &req_parent,
        &mut cold_lock,
        &cold_cas,
        Some(&reg),
        DEFAULT_REGISTRY_ORIGIN,
        true,
        false,
        NpmLimits::default(),
        &TargetPlatform::current(),
    )
    .unwrap_err();
    assert!(matches!(err, ResolverError::FrozenLockfile { .. }), "{err}");

    // Seed valid parent + leaf@1.0.0 + leaf@2.0.0 + dev-only@1.0.0 into `cas`.
    let base_graph = resolver
        .resolve_specifiers(&[
            NpmSpecifier::parse("npm:parent@^1.0.0").unwrap(),
            NpmSpecifier::parse("npm:leaf@2.0.0").unwrap(),
            NpmSpecifier::parse("npm:dev-only@1.0.0").unwrap(),
        ])
        .unwrap();
    let mut base_lock = Lockfile::new();
    base_lock.record_graph(&base_graph);

    // 4. Reject locked dependency not declared in package.json (e.g. injected devDependencies).
    let mut dev_inject = base_lock.clone();
    dev_inject
        .packages
        .get_mut("parent@1.0.0")
        .unwrap()
        .dependencies
        .insert("dev-only".to_owned(), "dev-only@1.0.0".to_owned());
    let err = resolve_requests_with_lockfile(
        &req_parent,
        &mut dev_inject,
        &cas,
        None::<&MockRegistry>,
        DEFAULT_REGISTRY_ORIGIN,
        true,
        true,
        NpmLimits::default(),
        &TargetPlatform::current(),
    )
    .unwrap_err();
    assert!(
        matches!(err, ResolverError::DisallowedImport { .. }),
        "{err}"
    );

    // 5. Reject locked child version violating parent's SemVer constraint (`leaf@^1.0.0` vs `2.0.0`).
    let mut bad_child_ver = base_lock.clone();
    bad_child_ver
        .packages
        .get_mut("parent@1.0.0")
        .unwrap()
        .dependencies
        .insert("leaf".to_owned(), "leaf@2.0.0".to_owned());
    let err = resolve_requests_with_lockfile(
        &req_parent,
        &mut bad_child_ver,
        &cas,
        None::<&MockRegistry>,
        DEFAULT_REGISTRY_ORIGIN,
        true,
        true,
        NpmLimits::default(),
        &TargetPlatform::current(),
    )
    .unwrap_err();
    assert!(matches!(err, ResolverError::FrozenLockfile { .. }), "{err}");

    // 6. Reject locked package.json version mismatch.
    let mut bad_pkg_ver = base_lock.clone();
    let parent_pkg = bad_pkg_ver.packages.remove("parent@1.0.0").unwrap();
    bad_pkg_ver
        .specifiers
        .insert("parent@^1.0.0".to_owned(), "parent@1.0.1".to_owned());
    bad_pkg_ver.packages.insert(
        "parent@1.0.1".to_owned(),
        LockedPackage {
            version: "1.0.1".to_owned(),
            ..parent_pkg
        },
    );
    let err = resolve_requests_with_lockfile(
        &req_parent,
        &mut bad_pkg_ver,
        &cas,
        None::<&MockRegistry>,
        DEFAULT_REGISTRY_ORIGIN,
        true,
        true,
        NpmLimits::default(),
        &TargetPlatform::current(),
    )
    .unwrap_err();
    assert!(
        matches!(err, ResolverError::PackageVersionMismatch { .. }),
        "{err}"
    );

    // 7. Reject missing required peerDependency in frozen mode.
    let mut missing_peer_lock = Lockfile::new();
    missing_peer_lock.record_graph(&g1);
    let plug_key = missing_peer_lock
        .packages
        .keys()
        .find(|k| k.starts_with("plug@"))
        .unwrap()
        .clone();
    missing_peer_lock
        .packages
        .get_mut(&plug_key)
        .unwrap()
        .dependencies
        .clear();
    let req_plug = vec![NpmRootRequest {
        name: PackageName::parse("plug").unwrap(),
        constraint: VersionConstraint::parse("1.0.0").unwrap(),
        optional: false,
    }];
    let err = resolve_requests_with_lockfile(
        &req_plug,
        &mut missing_peer_lock,
        &cas,
        None::<&MockRegistry>,
        DEFAULT_REGISTRY_ORIGIN,
        true,
        true,
        NpmLimits::default(),
        &TargetPlatform::current(),
    )
    .unwrap_err();
    assert!(matches!(err, ResolverError::FrozenLockfile { .. }), "{err}");

    // 8. RemoteNpmRegistry::fetch_tarball redacts credentials and query tokens from errors.
    struct FailingTransport;
    impl vaeljs_remote::RemoteTransport for FailingTransport {
        fn get(
            &self,
            _request: &vaeljs_remote::RemoteRequest<'_>,
        ) -> Result<vaeljs_remote::RemoteResponse, String> {
            Err("simulated transport failure".to_owned())
        }
    }
    let client = vaeljs_remote::RemoteClient::with_transport(
        vaeljs_remote::RemoteOptions::new().without_cache(),
        std::sync::Arc::new(FailingTransport),
    );
    let remote_reg = RemoteNpmRegistry::with_client(DEFAULT_REGISTRY_ORIGIN, client);
    let err = remote_reg
        .fetch_tarball(
            "https://user:supersecret@registry.npmjs.org/pkg.tgz?token=leak123",
            "sha512-x",
        )
        .unwrap_err();
    let msg = err.to_string();
    assert!(!msg.contains("supersecret"), "credential leaked: {msg}");
    assert!(!msg.contains("leak123"), "query token leaked: {msg}");
    let bad_err = remote_reg
        .fetch_tarball("not a url ?secret=abc", "sha512-x")
        .unwrap_err();
    let bad_msg = bad_err.to_string();
    assert!(
        !bad_msg.contains("secret=abc"),
        "malformed URL leaked: {bad_msg}"
    );
}

#[test]
fn npmrc_scoped_routing_auth_env_redirect_stripping_and_offline_replay() {
    use std::sync::{Arc, Mutex};

    use vaeljs_npm::{
        DEFAULT_REGISTRY_ORIGIN, Lockfile, NpmRootRequest, NpmrcConfig, NpmrcError,
        RemoteNpmRegistry, VersionConstraint, resolve_requests_with_lockfile_and_npmrc,
    };
    use vaeljs_remote::{
        RemoteClient, RemoteOptions, RemoteRequest, RemoteResponse, RemoteTransport,
    };

    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache_dir.path());

    // User ~/.npmrc defines a default mirror and auth rules (including ${ENV_VAR}
    // credentials); project .npmrc overrides registry routing ONLY.
    fs::write(
        home.path().join(".npmrc"),
        r#"
            registry=https://user-mirror.example.test/
            //priv.example.test/:_authToken=root_should_not_win
            //priv.example.test/team/:_authToken=${TEAM_TOKEN}
            //basic.example.test/:_auth=${BASIC_CREDS}
            //unset.example.test/:_authToken=${MISSING_TOKEN}
        "#,
    )
    .unwrap();
    fs::write(
        project.path().join(".npmrc"),
        r#"
            # Project overrides routing only (auth must come from ~/.npmrc)
            registry=https://registry.npmjs.org/
            @Private:registry=https://priv.example.test/team/
            @Basic:registry=https://basic.example.test/
            @Unset:registry=https://unset.example.test/
        "#,
    )
    .unwrap();

    let npmrc =
        NpmrcConfig::load_for_project(project.path(), Some(home.path()), &|name| match name {
            "TEAM_TOKEN" => Some("team_secret_token".to_owned()),
            "BASIC_CREDS" => Some("dXNlcjpwYXNz".to_owned()),
            _ => None,
        })
        .unwrap();

    // Verify Debug output never leaks secrets.
    let dbg = format!("{npmrc:?}");
    assert!(!dbg.contains("team_secret_token"));
    assert!(!dbg.contains("dXNlcjpwYXNz"));
    assert!(!dbg.contains("root_should_not_win"));

    let (pub_tgz, pub_sri) = build_tgz(&[
        TarEntrySpec::file(
            "package/package.json",
            r#"{"name":"pub-lib","version":"1.0.0","type":"module","exports":"./index.mjs"}"#,
        ),
        TarEntrySpec::file("package/index.mjs", "export const pub = 'public';\n"),
    ]);
    let (priv_tgz, priv_sri) = build_tgz(&[
        TarEntrySpec::file(
            "package/package.json",
            r#"{"name":"@private/lib","version":"1.0.0","type":"module","exports":"./index.mjs","dependencies":{"pub-lib":"^1.0.0"}}"#,
        ),
        TarEntrySpec::file(
            "package/index.mjs",
            "import { pub } from 'pub-lib'; export const val = `priv:${pub}`;\n",
        ),
    ]);
    let (basic_tgz, basic_sri) = build_tgz(&[
        TarEntrySpec::file(
            "package/package.json",
            r#"{"name":"@basic/lib","version":"1.0.0","type":"module","exports":"./index.mjs"}"#,
        ),
        TarEntrySpec::file("package/index.mjs", "export const b = 'basic-ok';\n"),
    ]);

    type RouteEntry = (u16, Option<String>, Vec<u8>);
    type RequestLog = Vec<(String, Option<String>)>;

    #[derive(Clone, Default)]
    struct MockAuthTransport {
        routes: Arc<Mutex<BTreeMap<String, RouteEntry>>>,
        log: Arc<Mutex<RequestLog>>,
    }
    impl RemoteTransport for MockAuthTransport {
        fn get(&self, request: &RemoteRequest<'_>) -> Result<RemoteResponse, String> {
            self.log.lock().unwrap().push((
                request.url.as_str().to_owned(),
                request.authorization.map(str::to_owned),
            ));
            let guard = self.routes.lock().unwrap();
            if let Some((status, location, body)) = guard.get(request.url.as_str()) {
                Ok(RemoteResponse {
                    status: *status,
                    location: location.clone(),
                    declared_length: Some(body.len() as u64),
                    etag: None,
                    last_modified: None,
                    cache_control: Some("max-age=60".to_owned()),
                    date: None,
                    age: None,
                    content_type: None,
                    body: Box::new(std::io::Cursor::new(body.clone())),
                })
            } else {
                Ok(RemoteResponse {
                    status: 404,
                    location: None,
                    declared_length: None,
                    etag: None,
                    last_modified: None,
                    cache_control: None,
                    date: None,
                    age: None,
                    content_type: None,
                    body: Box::new(std::io::Cursor::new(b"not found".to_vec())),
                })
            }
        }
    }

    let transport = MockAuthTransport::default();
    {
        let mut r = transport.routes.lock().unwrap();
        // Public package on registry.npmjs.org
        let pub_pack = serde_json::json!({
            "name": "pub-lib",
            "dist-tags": { "latest": "1.0.0" },
            "versions": {
                "1.0.0": {
                    "version": "1.0.0",
                    "dist": {
                        "tarball": "https://registry.npmjs.org/pub-lib/-/1.0.0.tgz",
                        "integrity": pub_sri
                    }
                }
            }
        });
        r.insert(
            "https://registry.npmjs.org/pub-lib".to_owned(),
            (200, None, serde_json::to_vec(&pub_pack).unwrap()),
        );
        r.insert(
            "https://registry.npmjs.org/pub-lib/-/1.0.0.tgz".to_owned(),
            (200, None, pub_tgz),
        );

        // @private/lib on https://priv.example.test/team/, tarball redirects cross-origin to CDN!
        let priv_pack = serde_json::json!({
            "name": "@private/lib",
            "dist-tags": { "latest": "1.0.0" },
            "versions": {
                "1.0.0": {
                    "version": "1.0.0",
                    "dependencies": { "pub-lib": "^1.0.0" },
                    "dist": {
                        "tarball": "https://priv.example.test/team/@private/lib/-/1.0.0.tgz",
                        "integrity": priv_sri
                    }
                }
            }
        });
        r.insert(
            "https://priv.example.test/team/@private%2flib".to_owned(),
            (200, None, serde_json::to_vec(&priv_pack).unwrap()),
        );
        r.insert(
            "https://priv.example.test/team/@private/lib/-/1.0.0.tgz".to_owned(),
            (
                302,
                Some("https://cdn.unrelated.test/blobs/priv-1.0.0.tgz".to_owned()),
                Vec::new(),
            ),
        );
        r.insert(
            "https://cdn.unrelated.test/blobs/priv-1.0.0.tgz".to_owned(),
            (200, None, priv_tgz),
        );

        // @basic/lib on https://basic.example.test/
        let basic_pack = serde_json::json!({
            "name": "@basic/lib",
            "dist-tags": { "latest": "1.0.0" },
            "versions": {
                "1.0.0": {
                    "version": "1.0.0",
                    "dist": {
                        "tarball": "https://basic.example.test/@basic/lib/-/1.0.0.tgz",
                        "integrity": basic_sri
                    }
                }
            }
        });
        r.insert(
            "https://basic.example.test/@basic%2flib".to_owned(),
            (200, None, serde_json::to_vec(&basic_pack).unwrap()),
        );
        r.insert(
            "https://basic.example.test/@basic/lib/-/1.0.0.tgz".to_owned(),
            (200, None, basic_tgz),
        );
    }

    let client = RemoteClient::with_transport(
        RemoteOptions::new().without_cache(),
        Arc::new(transport.clone()),
    );
    let remote_reg =
        RemoteNpmRegistry::with_client(DEFAULT_REGISTRY_ORIGIN, client).with_npmrc(npmrc.clone());

    let mut lockfile = Lockfile::new();
    let reqs = vec![
        NpmRootRequest {
            name: PackageName::parse("@private/lib").unwrap(),
            constraint: VersionConstraint::parse("^1.0.0").unwrap(),
            optional: false,
        },
        NpmRootRequest {
            name: PackageName::parse("@basic/lib").unwrap(),
            constraint: VersionConstraint::parse("^1.0.0").unwrap(),
            optional: false,
        },
    ];
    let (graph, modified) = resolve_requests_with_lockfile_and_npmrc(
        &reqs,
        &mut lockfile,
        &cas,
        Some(&remote_reg),
        DEFAULT_REGISTRY_ORIGIN,
        false,
        false,
        NpmLimits::default(),
        &TargetPlatform::current(),
        Some(&npmrc),
        false,
    )
    .unwrap();
    assert!(modified);

    let log = transport.log.lock().unwrap().clone();
    assert!(
        log.contains(&(
            "https://priv.example.test/team/@private%2flib".to_owned(),
            Some("Bearer team_secret_token".to_owned())
        )),
        "expected Bearer team_secret_token for @private/lib packument: {log:?}"
    );
    assert!(
        log.contains(&(
            "https://priv.example.test/team/@private/lib/-/1.0.0.tgz".to_owned(),
            Some("Bearer team_secret_token".to_owned())
        )),
        "expected Bearer team_secret_token for @private/lib tarball: {log:?}"
    );
    assert!(
        log.contains(&(
            "https://cdn.unrelated.test/blobs/priv-1.0.0.tgz".to_owned(),
            None
        )),
        "cross-origin redirect MUST strip Authorization header: {log:?}"
    );
    assert!(
        log.contains(&("https://registry.npmjs.org/pub-lib".to_owned(), None)),
        "public package must NOT receive private Authorization header: {log:?}"
    );
    assert!(
        log.contains(&(
            "https://basic.example.test/@basic%2flib".to_owned(),
            Some("Basic dXNlcjpwYXNz".to_owned())
        )),
        "expected Basic auth for @basic/lib: {log:?}"
    );

    // Virtual URL of @private/lib uses priv.example.test host, while pub-lib uses registry.npmjs.org.
    let priv_spec = NpmSpecifier::parse("npm:@private/lib@^1.0.0").unwrap();
    let priv_url = graph.resolve_root_specifier(&priv_spec).unwrap();
    assert_eq!(priv_url.host_str(), Some("priv.example.test"));
    let pub_dep_res = graph
        .resolve_from_npm_referrer(&priv_url, "pub-lib")
        .unwrap();
    match pub_dep_res {
        NpmReferrerResolution::NpmUrl(url) => {
            assert_eq!(url.host_str(), Some("registry.npmjs.org"));
        }
        other => panic!("expected NpmUrl, got {other:?}"),
    }

    // Offline replay with lockfile + CAS + npmrc succeeds with zero network calls!
    let count_before = transport.log.lock().unwrap().len();
    let (offline_graph, offline_modified) = resolve_requests_with_lockfile_and_npmrc(
        &reqs,
        &mut lockfile,
        &cas,
        None::<&RemoteNpmRegistry>,
        DEFAULT_REGISTRY_ORIGIN,
        true,
        true,
        NpmLimits::default(),
        &TargetPlatform::current(),
        Some(&npmrc),
        false,
    )
    .unwrap();
    assert!(!offline_modified);
    assert_eq!(transport.log.lock().unwrap().len(), count_before);
    assert!(offline_graph.resolve_root_specifier(&priv_spec).is_ok());

    // Requesting @unset/pkg (whose ${MISSING_TOKEN} is unset) fails closed with MissingAuthEnvVar.
    let unset_err = remote_reg
        .fetch_packument(&PackageName::parse("@unset/pkg").unwrap())
        .unwrap_err();
    assert!(
        matches!(
            unset_err,
            ResolverError::Npmrc(NpmrcError::MissingAuthEnvVar { ref var_name })
                if var_name == "MISSING_TOKEN"
        ),
        "unexpected error: {unset_err}"
    );

    // Plaintext http:// tarball URL matching an auth rule fails closed with InsecureAuthUrl.
    let http_err = remote_reg
        .fetch_tarball("http://priv.example.test/team/pkg.tgz", "sha512-x")
        .unwrap_err();
    assert!(
        matches!(http_err, ResolverError::Npmrc(NpmrcError::InsecureAuthUrl)),
        "unexpected error: {http_err}"
    );

    // Same-origin redirects leaving `/team/` (to `/other/` or `/team-evil/`) must
    // strip `Authorization` on the redirect target even though `priv.example.test`
    // also has a `/` fallback rule.
    for redirect_dst in [
        "https://priv.example.test/other/priv-1.0.0.tgz",
        "https://priv.example.test/team-evil/priv-1.0.0.tgz",
    ] {
        let seen_redirect = Arc::new(Mutex::new(Vec::<(String, Option<String>)>::new()));
        let seen_clone = Arc::clone(&seen_redirect);
        struct RedirectCheckTransport {
            dst: String,
            log: Arc<Mutex<RequestLog>>,
        }
        impl RemoteTransport for RedirectCheckTransport {
            fn get(&self, request: &RemoteRequest<'_>) -> Result<RemoteResponse, String> {
                self.log.lock().unwrap().push((
                    request.url.as_str().to_owned(),
                    request.authorization.map(str::to_owned),
                ));
                if request.url.as_str() == "https://priv.example.test/team/redirect-src.tgz" {
                    Ok(RemoteResponse {
                        status: 302,
                        location: Some(self.dst.clone()),
                        declared_length: None,
                        etag: None,
                        last_modified: None,
                        cache_control: None,
                        date: None,
                        age: None,
                        content_type: None,
                        body: Box::new(std::io::Cursor::new(Vec::new())),
                    })
                } else {
                    Ok(RemoteResponse {
                        status: 200,
                        location: None,
                        declared_length: Some(3),
                        etag: None,
                        last_modified: None,
                        cache_control: None,
                        date: None,
                        age: None,
                        content_type: None,
                        body: Box::new(std::io::Cursor::new(b"tgz".to_vec())),
                    })
                }
            }
        }
        let redirect_client = RemoteClient::with_transport(
            RemoteOptions::new().without_cache(),
            Arc::new(RedirectCheckTransport {
                dst: redirect_dst.to_owned(),
                log: seen_clone,
            }),
        );
        let redirect_reg = RemoteNpmRegistry::with_client(DEFAULT_REGISTRY_ORIGIN, redirect_client)
            .with_npmrc(npmrc.clone());
        let bytes = redirect_reg
            .fetch_tarball(
                "https://priv.example.test/team/redirect-src.tgz",
                "sha512-x",
            )
            .unwrap();
        assert_eq!(bytes, b"tgz");
        let calls = seen_redirect.lock().unwrap().clone();
        assert_eq!(
            calls,
            vec![
                (
                    "https://priv.example.test/team/redirect-src.tgz".to_owned(),
                    Some("Bearer team_secret_token".to_owned()),
                ),
                (redirect_dst.to_owned(), None),
            ],
            "same-origin out-of-scope redirect to {redirect_dst} must strip Authorization"
        );
    }
}

#[test]
fn lockfile_rejects_aliasing_missing_tree_sha256_missing_deps_omitted_version_and_tilde_zero_collision()
 {
    use vaeljs_npm::{
        DEFAULT_REGISTRY_ORIGIN, LockedPackage, Lockfile, NpmRootRequest, VersionConstraint,
        resolve_requests_with_lockfile,
    };

    let mut reg = MockRegistry::new();
    reg.publish_simple(
        "legit",
        "1.0.0",
        true,
        r#"{"name":"legit","version":"1.0.0","type":"module","exports":"./index.mjs","dependencies":{"leaf":"^1.0.0"}}"#,
        &[("index.mjs", "import { v } from 'leaf'; export const legit = v;\n")],
    );
    reg.publish_simple(
        "leaf",
        "1.0.0",
        true,
        r#"{"name":"leaf","version":"1.0.0","type":"module","exports":"./index.mjs"}"#,
        &[("index.mjs", "export const v = 1;\n")],
    );

    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let base_graph = NpmGraphResolver::new(&reg, cas.clone())
        .resolve_specifiers(&[NpmSpecifier::parse("npm:legit@^1.0.0").unwrap()])
        .unwrap();
    let mut base_lock = Lockfile::new();
    base_lock.record_graph(&base_graph);

    let req_legit = NpmRootRequest {
        name: PackageName::parse("legit").unwrap(),
        constraint: VersionConstraint::parse("^1.0.0").unwrap(),
        optional: false,
    };
    let req_evil = NpmRootRequest {
        name: PackageName::parse("evil-alias").unwrap(),
        constraint: VersionConstraint::parse("^1.0.0").unwrap(),
        optional: false,
    };

    // 1. Aliasing bypass: `evil-alias@^1.0.0` points to `legit@1.0.0` after `legit` was visited.
    for frozen in [false, true] {
        let mut aliased = base_lock.clone();
        aliased
            .specifiers
            .insert("evil-alias@^1.0.0".to_owned(), "legit@1.0.0".to_owned());
        let err = resolve_requests_with_lockfile(
            &[req_legit.clone(), req_evil.clone()],
            &mut aliased,
            &cas,
            Some(&reg),
            DEFAULT_REGISTRY_ORIGIN,
            frozen,
            false,
            NpmLimits::default(),
            &TargetPlatform::current(),
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                ResolverError::Lockfile(_) | ResolverError::PackageIdentityMismatch { .. }
            ),
            "frozen={frozen}: {err}"
        );

        // Also when aliased under `evil-alias@1.0.0` key pointing at `legit`'s tarball:
        let mut aliased_tar = base_lock.clone();
        let legit_entry = aliased_tar.packages["legit@1.0.0"].clone();
        aliased_tar.specifiers.insert(
            "evil-alias@^1.0.0".to_owned(),
            "evil-alias@1.0.0".to_owned(),
        );
        aliased_tar
            .packages
            .insert("evil-alias@1.0.0".to_owned(), legit_entry);
        let err = resolve_requests_with_lockfile(
            &[req_legit.clone(), req_evil.clone()],
            &mut aliased_tar,
            &cas,
            Some(&reg),
            DEFAULT_REGISTRY_ORIGIN,
            frozen,
            false,
            NpmLimits::default(),
            &TargetPlatform::current(),
        )
        .unwrap_err();
        assert!(
            matches!(err, ResolverError::PackageIdentityMismatch { .. }),
            "frozen={frozen}: {err}"
        );
    }

    // 2. Non-frozen lockfile MUST also reject missing `treeSha256`.
    let mut missing_tree = base_lock.clone();
    missing_tree
        .packages
        .get_mut("legit@1.0.0")
        .unwrap()
        .tree_sha256 = None;
    let err = resolve_requests_with_lockfile(
        std::slice::from_ref(&req_legit),
        &mut missing_tree,
        &cas,
        Some(&reg),
        DEFAULT_REGISTRY_ORIGIN,
        false,
        false,
        NpmLimits::default(),
        &TargetPlatform::current(),
    )
    .unwrap_err();
    assert!(matches!(err, ResolverError::FrozenLockfile { .. }), "{err}");

    // 3. Non-frozen lockfile MUST reject missing required dependency edge.
    let mut missing_dep = base_lock.clone();
    missing_dep
        .packages
        .get_mut("legit@1.0.0")
        .unwrap()
        .dependencies
        .clear();
    let err = resolve_requests_with_lockfile(
        std::slice::from_ref(&req_legit),
        &mut missing_dep,
        &cas,
        Some(&reg),
        DEFAULT_REGISTRY_ORIGIN,
        false,
        false,
        NpmLimits::default(),
        &TargetPlatform::current(),
    )
    .unwrap_err();
    assert!(matches!(err, ResolverError::FrozenLockfile { .. }), "{err}");

    // 4. `~0` suffix collision (`legit@1.0.0` and `legit@1.0.0~0`) is rejected.
    let mut tilde_zero = base_lock.clone();
    let cloned_entry = tilde_zero.packages["legit@1.0.0"].clone();
    tilde_zero
        .packages
        .insert("legit@1.0.0~0".to_owned(), cloned_entry);
    tilde_zero
        .specifiers
        .insert("legit@1.0.0".to_owned(), "legit@1.0.0~0".to_owned());
    let req_tilde = NpmRootRequest {
        name: PackageName::parse("legit").unwrap(),
        constraint: VersionConstraint::parse("1.0.0").unwrap(),
        optional: false,
    };
    let err = resolve_requests_with_lockfile(
        &[req_legit.clone(), req_tilde],
        &mut tilde_zero,
        &cas,
        Some(&reg),
        DEFAULT_REGISTRY_ORIGIN,
        true,
        false,
        NpmLimits::default(),
        &TargetPlatform::current(),
    )
    .unwrap_err();
    assert!(matches!(err, ResolverError::Lockfile(_)), "{err}");

    // 5. Tarball package.json omitting `"version"` must fail lockfile version verification.
    let (no_ver_tgz, no_ver_sri) = build_tgz(&[
        TarEntrySpec::file(
            "package/package.json",
            r#"{"name":"no-ver","type":"module","exports":"./index.mjs"}"#,
        ),
        TarEntrySpec::file("package/index.mjs", "export const x = 1;\n"),
    ]);
    let ingestor = TarballIngestor::new(cas.clone(), NpmLimits::default());
    let no_ver_tree = ingestor
        .ingest(DEFAULT_REGISTRY_ORIGIN, &no_ver_sri, &no_ver_tgz)
        .unwrap();
    let mut no_ver_lock = Lockfile::new();
    no_ver_lock
        .specifiers
        .insert("no-ver@^1.0.0".to_owned(), "no-ver@1.0.0".to_owned());
    no_ver_lock.packages.insert(
        "no-ver@1.0.0".to_owned(),
        LockedPackage {
            version: "1.0.0".to_owned(),
            integrity: no_ver_sri,
            tree_sha256: Some(no_ver_tree.tree_sha256),
            tarball_url: "https://registry.npmjs.org/no-ver/-/no-ver-1.0.0.tgz".to_owned(),
            dependencies: BTreeMap::new(),
        },
    );
    let err = resolve_requests_with_lockfile(
        &[NpmRootRequest {
            name: PackageName::parse("no-ver").unwrap(),
            constraint: VersionConstraint::parse("^1.0.0").unwrap(),
            optional: false,
        }],
        &mut no_ver_lock,
        &cas,
        None::<&MockRegistry>,
        DEFAULT_REGISTRY_ORIGIN,
        false,
        true,
        NpmLimits::default(),
        &TargetPlatform::current(),
    )
    .unwrap_err();
    assert!(
        matches!(err, ResolverError::PackageVersionMismatch { .. }),
        "{err}"
    );
}

#[test]
fn native_binary_exclusions_and_project_imports_nearest_package_type_and_symlink_containment() {
    use vaeljs_npm::{DEFAULT_REGISTRY_ORIGIN, ProjectResolution};

    let cache = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cache.path());
    let ingestor = TarballIngestor::new(cas.clone(), NpmLimits::default());

    let (tgz, sri) = build_tgz(&[
        TarEntrySpec::file(
            "package/package.json",
            r#"{"name":"native-mix","version":"1.0.0","type":"module","exports":"./index.mjs"}"#,
        ),
        TarEntrySpec::file("package/index.mjs", "export const ok = true;\n"),
        TarEntrySpec::file("package/bin/tool.exe", b"MZ"),
        TarEntrySpec::file("package/bin/libfoo.so.1.2.3", b"\x7fELF"),
        TarEntrySpec::file("package/bin/mod.wasm", b"\0asm"),
        TarEntrySpec::file("package/bin/addon.dll", b"MZ"),
        TarEntrySpec::file("package/bin/libbar.dylib", b"\xfe\xed\xfa\xce"),
    ]);
    let tree = ingestor
        .ingest(DEFAULT_REGISTRY_ORIGIN, &sri, &tgz)
        .unwrap();
    for skipped in [
        "bin/addon.dll",
        "bin/libbar.dylib",
        "bin/libfoo.so.1.2.3",
        "bin/tool.exe",
    ] {
        assert!(tree.is_skipped_native(skipped), "missing {skipped}");
        assert!(tree.get_file(skipped).is_none(), "stored {skipped}");
    }
    assert!(
        !tree.is_skipped_native("bin/mod.wasm"),
        ".wasm must be stored so import attributes can read it"
    );
    assert!(
        tree.get_file("bin/mod.wasm").is_some(),
        "missing wasm asset"
    );

    // `#imports` targeting a subdirectory with `"type": "commonjs"` must fail closed
    // even when root `package.json` has `"type": "module"`.
    let proj = tempfile::tempdir().unwrap();
    fs::create_dir_all(proj.path().join("cjs-sub")).unwrap();
    fs::write(
        proj.path().join("package.json"),
        r##"{
            "name": "root-esm",
            "type": "module",
            "imports": {
                "#cjs": "./cjs-sub/legacy.js",
                "#esm": "./esm.mjs"
            }
        }"##,
    )
    .unwrap();
    fs::write(
        proj.path().join("cjs-sub/package.json"),
        r#"{"name":"cjs-sub","type":"commonjs"}"#,
    )
    .unwrap();
    fs::write(
        proj.path().join("cjs-sub/legacy.js"),
        "module.exports = 1;\n",
    )
    .unwrap();
    fs::write(proj.path().join("esm.mjs"), "export const ok = 1;\n").unwrap();

    let project = ProjectPackageResolver::discover(proj.path())
        .unwrap()
        .expect("discover project");
    let err = project.resolve_local_specifier("#cjs").unwrap_err();
    assert!(
        matches!(
            err,
            ResolverError::Exports(ExportsError::UnsupportedModuleFormat { .. })
        ),
        "{err}"
    );
    assert!(matches!(
        project.resolve_local_specifier("#esm").unwrap(),
        Some(ProjectResolution::LocalFile { .. })
    ));

    // Symlinked `package.json` and escaping `#imports` symlinks must fail closed.
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret.mjs"), "export const s = 1;\n").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.mjs"),
            proj.path().join("escape.mjs"),
        )
        .unwrap();
        fs::write(
            proj.path().join("package.json"),
            r##"{
                "name": "root-esm",
                "type": "module",
                "imports": { "#escape": "./escape.mjs" }
            }"##,
        )
        .unwrap();
        let escaped_proj = ProjectPackageResolver::discover(proj.path())
            .unwrap()
            .unwrap();
        let esc_err = escaped_proj.resolve_local_specifier("#escape").unwrap_err();
        assert!(
            matches!(esc_err, ResolverError::DisallowedImport { .. }),
            "{esc_err}"
        );

        let sym_pkg_dir = tempfile::tempdir().unwrap();
        fs::write(
            outside.path().join("real-pkg.json"),
            r#"{"name":"real","type":"module"}"#,
        )
        .unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("real-pkg.json"),
            sym_pkg_dir.path().join("package.json"),
        )
        .unwrap();
        assert!(ProjectPackageResolver::discover(sym_pkg_dir.path()).is_err());
    }
}

#[test]
fn package_vjs_and_vts_exports_allowed_under_commonjs_and_untyped_while_d_vts_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();

    reg.publish_simple(
        "cjs-vext",
        "1.0.0",
        true,
        r#"{
            "name": "cjs-vext",
            "version": "1.0.0",
            "type": "commonjs",
            "exports": {
                ".": "./index.vjs",
                "./ts": "./mod.vts",
                "./decl": "./types.d.vts"
            }
        }"#,
        &[
            ("index.vjs", "export const kind = 'vjs';\n"),
            ("mod.vts", "export const kind: string = 'vts';\n"),
            ("types.d.vts", "export declare const nope: number;\n"),
        ],
    );

    reg.publish_simple(
        "untyped-vext",
        "1.0.0",
        true,
        r#"{
            "name": "untyped-vext",
            "version": "1.0.0",
            "exports": {
                ".": "./entry.vts",
                "./helper": "./helper.vjs",
                "./decl": "./types.d.vts"
            }
        }"#,
        &[
            ("entry.vts", "export const n: number = 1;\n"),
            ("helper.vjs", "export const ok = true;\n"),
            ("types.d.vts", "export declare const nope: number;\n"),
        ],
    );

    let resolver = NpmGraphResolver::new(&reg, cas);
    let specs = vec![
        NpmSpecifier::parse("npm:cjs-vext@1.0.0").unwrap(),
        NpmSpecifier::parse("npm:cjs-vext@1.0.0/ts").unwrap(),
        NpmSpecifier::parse("npm:untyped-vext@1.0.0").unwrap(),
        NpmSpecifier::parse("npm:untyped-vext@1.0.0/helper").unwrap(),
    ];
    let graph = resolver.resolve_specifiers(&specs).unwrap();

    let cjs_vjs_url = graph.resolve_root_specifier(&specs[0]).unwrap();
    let cjs_vjs = graph.load_module_verified(&cjs_vjs_url).unwrap();
    assert_eq!(cjs_vjs.format, ModuleFormat::JavaScript);
    assert_eq!(cjs_vjs.package_type, PackageType::CommonJs);
    assert_eq!(cjs_vjs.bytes, b"export const kind = 'vjs';\n");

    let cjs_vts_url = graph.resolve_root_specifier(&specs[1]).unwrap();
    let cjs_vts = graph.load_module_verified(&cjs_vts_url).unwrap();
    assert_eq!(cjs_vts.format, ModuleFormat::TypeScript);
    assert_eq!(cjs_vts.package_type, PackageType::CommonJs);
    assert_eq!(cjs_vts.bytes, b"export const kind: string = 'vts';\n");

    let untyped_vts_url = graph.resolve_root_specifier(&specs[2]).unwrap();
    let untyped_vts = graph.load_module_verified(&untyped_vts_url).unwrap();
    assert_eq!(untyped_vts.format, ModuleFormat::TypeScript);
    assert_eq!(untyped_vts.package_type, PackageType::Unspecified);

    let untyped_vjs_url = graph.resolve_root_specifier(&specs[3]).unwrap();
    let untyped_vjs = graph.load_module_verified(&untyped_vjs_url).unwrap();
    assert_eq!(untyped_vjs.format, ModuleFormat::JavaScript);
    assert_eq!(untyped_vjs.package_type, PackageType::Unspecified);

    for decl_spec in ["npm:cjs-vext@1.0.0/decl", "npm:untyped-vext@1.0.0/decl"] {
        let err = graph
            .resolve_root_specifier(&NpmSpecifier::parse(decl_spec).unwrap())
            .unwrap_err();
        assert!(
            matches!(
                err,
                ResolverError::Exports(ExportsError::UnsupportedModuleFormat { ref reason, .. })
                    if reason.contains("declaration files")
            ),
            "{decl_spec}: {err}"
        );
    }

    let ref_err = graph
        .resolve_from_npm_referrer(&cjs_vjs_url, "./types.d.vts")
        .unwrap_err();
    assert!(
        matches!(
            ref_err,
            ResolverError::Exports(ExportsError::UnsupportedModuleFormat { ref reason, .. })
                if reason.contains("declaration files")
        ),
        "{ref_err}"
    );
}

#[test]
fn packument_fetch_sends_abbreviated_accept_and_tarball_does_not() {
    use std::io::Cursor;
    use std::sync::{Arc, Mutex};

    use vaeljs_npm::RemoteNpmRegistry;
    use vaeljs_remote::{
        RemoteClient, RemoteOptions, RemoteRequest, RemoteResponse, RemoteTransport,
    };

    #[derive(Default)]
    struct Rec {
        seen: Mutex<Vec<(String, Option<String>)>>,
    }
    impl RemoteTransport for Rec {
        fn get(&self, request: &RemoteRequest<'_>) -> Result<RemoteResponse, String> {
            self.seen
                .lock()
                .unwrap()
                .push((request.url.to_string(), request.accept.map(str::to_owned)));
            let body = if request.url.path().ends_with(".tgz") {
                b"tarball-bytes".to_vec()
            } else {
                br#"{"name":"pkg","dist-tags":{"latest":"1.0.0"},"versions":{}}"#.to_vec()
            };
            Ok(RemoteResponse {
                status: 200,
                location: None,
                declared_length: Some(body.len() as u64),
                etag: Some("\"pack\"".to_owned()),
                last_modified: Some("Wed, 21 Oct 2015 07:28:00 GMT".to_owned()),
                cache_control: Some("no-store".to_owned()),
                date: None,
                age: None,
                content_type: None,
                body: Box::new(Cursor::new(body)),
            })
        }
    }
    let rec = Arc::new(Rec::default());
    let client = RemoteClient::with_transport(RemoteOptions::new().without_cache(), rec.clone());
    let registry = RemoteNpmRegistry::with_client("https://registry.npmjs.org", client);
    let name = PackageName::parse("pkg").unwrap();
    registry.fetch_packument(&name).unwrap();
    registry
        .fetch_tarball("https://registry.npmjs.org/pkg/-/pkg-1.0.0.tgz", "sha512-x")
        .unwrap();
    let seen = rec.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(
        seen[0].1.as_deref(),
        Some("application/vnd.npm.install-v1+json")
    );
    assert!(seen[0].0.contains("/pkg"));
    assert!(
        seen[1].1.is_none(),
        "tarball fetch must not send Accept: {:?}",
        seen[1]
    );
    assert!(seen[1].0.ends_with(".tgz"));
}

#[test]
fn npm_registry_default_budget_separates_network_from_cache_replays() {
    use std::io::{self, Read};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use vaeljs_npm::{DEFAULT_REGISTRY_ORIGIN, RemoteNpmRegistry};
    use vaeljs_remote::{
        RemoteClient, RemoteOptions, RemoteRequest, RemoteResponse, RemoteTransport,
    };

    const MIB: usize = 1024 * 1024;
    struct Blobs(AtomicUsize);
    impl RemoteTransport for Blobs {
        fn get(&self, _: &RemoteRequest<'_>) -> Result<RemoteResponse, String> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(RemoteResponse {
                status: 200,
                location: None,
                declared_length: Some(16 * MIB as u64),
                etag: None,
                last_modified: None,
                cache_control: Some("max-age=3600".into()),
                date: None,
                age: None,
                content_type: None,
                body: Box::new(io::repeat(42).take(16 * MIB as u64)),
            })
        }
    }

    let cache = tempfile::tempdir().unwrap();
    let blobs = Arc::new(Blobs(AtomicUsize::new(0)));
    let options = RemoteOptions::new().with_cache_dir(cache.path());
    let client = RemoteClient::with_transport(options.clone(), blobs.clone());
    let registry = RemoteNpmRegistry::with_client(DEFAULT_REGISTRY_ORIGIN, client.clone());
    let first = "https://registry.npmjs.org/fixture/-/first.tgz";
    assert_eq!(registry.fetch_tarball(first, "").unwrap().len(), 16 * MIB);
    for _ in 0..8 {
        registry.fetch_tarball(first, "").unwrap();
    }
    assert_eq!(blobs.0.load(Ordering::Relaxed), 1);
    for index in 1..8 {
        let url = format!("https://registry.npmjs.org/fixture/-/{index}.tgz");
        registry.fetch_tarball(&url, "").unwrap();
    }
    let excess = "https://registry.npmjs.org/fixture/-/excess.tgz";
    let error = registry.fetch_tarball(excess, "").unwrap_err();
    assert!(
        error.to_string().contains("0 byte remaining graph budget"),
        "{error}"
    );
    // A registry budget does not reduce the default budget for HTTPS modules.
    client.fetch(&url::Url::parse(excess).unwrap()).unwrap();

    let explicit = RemoteNpmRegistry::with_client(
        DEFAULT_REGISTRY_ORIGIN,
        RemoteClient::with_transport(options.with_max_total_bytes(16 * MIB), blobs),
    );
    explicit.fetch_tarball(first, "").unwrap();
    let error = explicit.fetch_tarball(first, "").unwrap_err();
    assert!(error.to_string().contains("16777216"), "{error}");
}

#[test]
fn packument_406_retries_without_accept_and_unexpected_content_type_fails() {
    use std::io::Cursor;
    use std::sync::{Arc, Mutex};

    use vaeljs_npm::RemoteNpmRegistry;
    use vaeljs_remote::{
        RemoteClient, RemoteOptions, RemoteRequest, RemoteResponse, RemoteTransport,
    };

    struct ScriptedReply {
        status: u16,
        content_type: Option<String>,
        body: Vec<u8>,
    }
    struct Script {
        responses: Mutex<Vec<ScriptedReply>>,
        seen: Mutex<Vec<Option<String>>>,
    }
    impl RemoteTransport for Script {
        fn get(&self, request: &RemoteRequest<'_>) -> Result<RemoteResponse, String> {
            self.seen
                .lock()
                .unwrap()
                .push(request.accept.map(str::to_owned));
            let reply = self.responses.lock().unwrap().remove(0);
            Ok(RemoteResponse {
                status: reply.status,
                location: None,
                declared_length: Some(reply.body.len() as u64),
                etag: None,
                last_modified: None,
                cache_control: Some("no-store".to_owned()),
                date: None,
                age: None,
                content_type: reply.content_type,
                body: Box::new(Cursor::new(reply.body)),
            })
        }
    }

    let packument = br#"{"name":"pkg","dist-tags":{"latest":"1.0.0"},"versions":{}}"#.to_vec();
    let script = Arc::new(Script {
        responses: Mutex::new(vec![
            ScriptedReply {
                status: 406,
                content_type: Some("application/json".to_owned()),
                body: b"unsupported representation".to_vec(),
            },
            ScriptedReply {
                status: 200,
                content_type: Some("application/json; charset=utf-8".to_owned()),
                body: packument,
            },
        ]),
        seen: Mutex::new(Vec::new()),
    });
    let client = RemoteClient::with_transport(
        RemoteOptions::new()
            .without_cache()
            .with_max_total_bytes(script.responses.lock().unwrap()[1].body.len())
            .with_max_remote_modules(1)
            .with_max_requests(2),
        script.clone(),
    );
    let registry = RemoteNpmRegistry::with_client("https://registry.npmjs.org", client);
    registry
        .fetch_packument(&PackageName::parse("pkg").unwrap())
        .expect("406 retries without Accept");
    let seen = script.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(
        seen[0].as_deref(),
        Some("application/vnd.npm.install-v1+json")
    );
    assert!(seen[1].is_none(), "retry must omit Accept");
    drop(seen);

    let bad = Arc::new(Script {
        responses: Mutex::new(vec![ScriptedReply {
            status: 200,
            content_type: Some("text/html".to_owned()),
            body: b"<html>nope</html>".to_vec(),
        }]),
        seen: Mutex::new(Vec::new()),
    });
    let client = RemoteClient::with_transport(RemoteOptions::new().without_cache(), bad);
    let registry = RemoteNpmRegistry::with_client("https://registry.npmjs.org", client);
    let err = registry
        .fetch_packument(&PackageName::parse("pkg").unwrap())
        .unwrap_err();
    let text = err.to_string();
    assert!(text.contains("unexpected packument content-type"), "{text}");
    assert!(text.contains("text/html"), "{text}");
}

#[test]
fn optional_foreign_platform_is_not_fetched_and_download_failure_is_omitted() {
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();
    reg.publish_simple(
        "@esbuild/linux-riscv64",
        "0.28.2",
        true,
        r#"{"name":"@esbuild/linux-riscv64","version":"0.28.2","os":["linux"],"cpu":["riscv64"],"main":"index.js"}"#,
        &[("index.js", "module.exports = 1;\n")],
    );
    reg.publish_simple(
        "missing-opt",
        "1.0.0",
        true,
        r#"{"name":"missing-opt","version":"1.0.0","main":"index.js"}"#,
        &[("index.js", "module.exports = 1;\n")],
    );
    reg.publish_simple(
        "esbuild",
        "0.28.2",
        true,
        r#"{"name":"esbuild","version":"0.28.2","main":"index.js","optionalDependencies":{"@esbuild/linux-riscv64":"0.28.2","missing-opt":"1.0.0"}}"#,
        &[("index.js", "module.exports = 1;\n")],
    );
    reg.publish_simple(
        "needs-win",
        "1.0.0",
        true,
        r#"{"name":"needs-win","version":"1.0.0","main":"index.js","dependencies":{"@esbuild/linux-riscv64":"0.28.2"}}"#,
        &[("index.js", "module.exports = 1;\n")],
    );

    struct PanicOnForeign {
        inner: MockRegistry,
    }
    impl NpmRegistry for PanicOnForeign {
        fn registry_origin(&self) -> &str {
            self.inner.registry_origin()
        }
        fn fetch_packument(&self, package_name: &PackageName) -> Result<Packument, ResolverError> {
            self.inner.fetch_packument(package_name)
        }
        fn fetch_tarball(
            &self,
            tarball_url: &str,
            integrity: &str,
        ) -> Result<Vec<u8>, ResolverError> {
            if tarball_url.contains("linux-riscv64") {
                panic!("foreign optional tarball was fetched: {tarball_url}");
            }
            if tarball_url.contains("missing-opt") {
                return Err(ResolverError::Registry {
                    package: "missing-opt".to_owned(),
                    reason: "404 tarball not found".to_owned(),
                });
            }
            self.inner.fetch_tarball(tarball_url, integrity)
        }
    }
    let wrapped = PanicOnForeign { inner: reg };
    let resolver = NpmGraphResolver::new(&wrapped, cas).with_platform(TargetPlatform {
        os: "linux".to_owned(),
        cpu: "x64".to_owned(),
        libc: Some("glibc".to_owned()),
    });
    let spec = NpmSpecifier::parse("npm:esbuild@0.28.2").unwrap();
    let graph = resolver.resolve_specifiers(&[spec]).unwrap();
    let inst = graph.instances().get("esbuild@0.28.2~0").unwrap();
    assert_eq!(
        inst.optional_dependencies
            .get(&PackageName::parse("@esbuild/linux-riscv64").unwrap()),
        Some(&None)
    );
    assert_eq!(
        inst.optional_dependencies
            .get(&PackageName::parse("missing-opt").unwrap()),
        Some(&None)
    );
    let required = NpmSpecifier::parse("npm:needs-win@1.0.0").unwrap();
    let err = resolver.resolve_specifiers(&[required]).unwrap_err();
    assert!(
        matches!(err, ResolverError::UnsupportedPlatform { .. }),
        "required foreign dep must stay fail-closed, got {err}"
    );
}

#[test]
fn dual_listed_optional_foreign_platform_is_not_fetched() {
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();
    reg.publish_simple(
        "@esbuild/linux-riscv64",
        "0.28.2",
        true,
        r#"{"name":"@esbuild/linux-riscv64","version":"0.28.2","os":["linux"],"cpu":["riscv64"],"main":"index.js"}"#,
        &[("index.js", "module.exports = 1;\n")],
    );
    reg.publish_simple(
        "dual-opt",
        "1.0.0",
        true,
        r#"{"name":"dual-opt","version":"1.0.0","main":"index.js","dependencies":{"@esbuild/linux-riscv64":"0.28.2","kept":"1.0.0"},"optionalDependencies":{"@esbuild/linux-riscv64":"0.28.2"}}"#,
        &[("index.js", "module.exports = 1;\n")],
    );
    reg.publish_simple(
        "kept",
        "1.0.0",
        true,
        r#"{"name":"kept","version":"1.0.0","main":"index.js"}"#,
        &[("index.js", "module.exports = 2;\n")],
    );

    struct PanicOnForeign {
        inner: MockRegistry,
    }
    impl NpmRegistry for PanicOnForeign {
        fn registry_origin(&self) -> &str {
            self.inner.registry_origin()
        }
        fn fetch_packument(&self, package_name: &PackageName) -> Result<Packument, ResolverError> {
            self.inner.fetch_packument(package_name)
        }
        fn fetch_tarball(
            &self,
            tarball_url: &str,
            integrity: &str,
        ) -> Result<Vec<u8>, ResolverError> {
            if tarball_url.contains("linux-riscv64") {
                panic!("dual-listed foreign optional tarball was fetched: {tarball_url}");
            }
            self.inner.fetch_tarball(tarball_url, integrity)
        }
    }
    let wrapped = PanicOnForeign { inner: reg };
    let resolver = NpmGraphResolver::new(&wrapped, cas).with_platform(TargetPlatform {
        os: "linux".to_owned(),
        cpu: "x64".to_owned(),
        libc: Some("glibc".to_owned()),
    });
    let spec = NpmSpecifier::parse("npm:dual-opt@1.0.0").unwrap();
    let graph = resolver.resolve_specifiers(&[spec]).unwrap();
    let inst = graph.instances().get("dual-opt@1.0.0~0").unwrap();
    let foreign = PackageName::parse("@esbuild/linux-riscv64").unwrap();
    assert_eq!(inst.optional_dependencies.get(&foreign), Some(&None));
    assert!(
        !inst.dependencies.contains_key(&foreign),
        "optional must override the required edge"
    );
    assert!(
        inst.dependencies
            .contains_key(&PackageName::parse("kept").unwrap())
    );
}

#[test]
fn frozen_reload_uses_optional_range_when_dual_listed_ranges_differ() {
    use vaeljs_npm::{
        DEFAULT_REGISTRY_ORIGIN, Lockfile, NpmRange, NpmRootRequest, NpmVersion, VersionConstraint,
        resolve_requests_with_lockfile,
    };

    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();
    reg.publish_simple(
        "leaf",
        "1.0.0",
        false,
        r#"{"name":"leaf","version":"1.0.0","main":"index.js"}"#,
        &[("index.js", "module.exports = 1;\n")],
    );
    reg.publish_simple(
        "leaf",
        "2.0.0",
        true,
        r#"{"name":"leaf","version":"2.0.0","main":"index.js"}"#,
        &[("index.js", "module.exports = 2;\n")],
    );
    reg.publish_simple(
        "dual-range",
        "1.0.0",
        true,
        r#"{"name":"dual-range","version":"1.0.0","main":"index.js","dependencies":{"leaf":"1.0.0"},"optionalDependencies":{"leaf":"2.0.0"}}"#,
        &[("index.js", "module.exports = 0;\n")],
    );
    let dep_range = NpmRange::parse("1.0.0").unwrap();
    let optional_version = NpmVersion::parse("2.0.0").unwrap();
    assert!(
        !dep_range.matches(&optional_version),
        "the locked optional version must fall outside the dependencies range"
    );

    let resolver = NpmGraphResolver::new(&reg, cas.clone());
    let spec = NpmSpecifier::parse("npm:dual-range@1.0.0").unwrap();
    let graph = resolver.resolve_specifiers(&[spec]).unwrap();
    let parent = graph.instances().get("dual-range@1.0.0~0").unwrap();
    let leaf = PackageName::parse("leaf").unwrap();
    assert_eq!(
        parent
            .optional_dependencies
            .get(&leaf)
            .map(Option::as_deref),
        Some(Some("leaf@2.0.0~0"))
    );
    assert!(
        !parent.dependencies.contains_key(&leaf),
        "optional range must override the required edge"
    );

    let mut lock = Lockfile::new();
    assert!(lock.record_graph(&graph));
    assert_eq!(
        lock.packages["dual-range@1.0.0"]
            .dependencies
            .get("leaf")
            .map(String::as_str),
        Some("leaf@2.0.0")
    );
    assert!(
        !lock.packages.contains_key("leaf@1.0.0"),
        "dependencies range must not have been selected"
    );

    let (reloaded, modified) = resolve_requests_with_lockfile(
        &[NpmRootRequest {
            name: PackageName::parse("dual-range").unwrap(),
            constraint: VersionConstraint::parse("1.0.0").unwrap(),
            optional: false,
        }],
        &mut lock,
        &cas,
        Some(&reg),
        DEFAULT_REGISTRY_ORIGIN,
        true,
        true,
        NpmLimits::default(),
        &TargetPlatform::current(),
    )
    .expect("frozen reload must accept the optional range this resolver pinned");
    assert!(!modified);
    let again = reloaded.instances().get("dual-range@1.0.0~0").unwrap();
    assert_eq!(
        again.optional_dependencies.get(&leaf).map(Option::as_deref),
        Some(Some("leaf@2.0.0~0"))
    );
}

#[test]
fn optional_root_foreign_platform_is_omitted_before_download() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use vaeljs_npm::{NpmRootRequest, VersionConstraint};

    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();
    reg.publish_simple(
        "@esbuild/linux-riscv64",
        "0.28.2",
        true,
        r#"{"name":"@esbuild/linux-riscv64","version":"0.28.2","os":["linux"],"cpu":["riscv64"],"main":"index.js"}"#,
        &[("index.js", "module.exports = 1;\n")],
    );
    struct Counting {
        inner: MockRegistry,
        tarballs: AtomicUsize,
    }
    impl NpmRegistry for Counting {
        fn registry_origin(&self) -> &str {
            self.inner.registry_origin()
        }
        fn fetch_packument(&self, package_name: &PackageName) -> Result<Packument, ResolverError> {
            self.inner.fetch_packument(package_name)
        }
        fn fetch_tarball(
            &self,
            tarball_url: &str,
            integrity: &str,
        ) -> Result<Vec<u8>, ResolverError> {
            self.tarballs.fetch_add(1, Ordering::SeqCst);
            self.inner.fetch_tarball(tarball_url, integrity)
        }
    }
    let wrapped = Counting {
        inner: reg,
        tarballs: AtomicUsize::new(0),
    };
    let resolver = NpmGraphResolver::new(&wrapped, cas).with_platform(TargetPlatform {
        os: "linux".to_owned(),
        cpu: "x64".to_owned(),
        libc: Some("glibc".to_owned()),
    });
    let name = PackageName::parse("@esbuild/linux-riscv64").unwrap();
    let constraint = VersionConstraint::parse("0.28.2").unwrap();
    let graph = resolver
        .resolve_requests(&[NpmRootRequest {
            name: name.clone(),
            constraint: constraint.clone(),
            optional: true,
        }])
        .unwrap();
    assert_eq!(wrapped.tarballs.load(Ordering::SeqCst), 0);
    assert_eq!(
        graph.roots().get(&(name.clone(), constraint.to_string())),
        Some(&None)
    );
    let err = resolver
        .resolve_requests(&[NpmRootRequest {
            name,
            constraint,
            optional: false,
        }])
        .unwrap_err();
    assert!(
        matches!(err, ResolverError::UnsupportedPlatform { .. }),
        "required foreign root must fail before download, got {err}"
    );
    assert_eq!(
        wrapped.tarballs.load(Ordering::SeqCst),
        0,
        "required foreign root must not fetch a tarball"
    );
}

#[test]
fn npm_alias_dependencies_bind_the_real_package_under_the_alias_key() {
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();
    reg.publish_simple(
        "react-is",
        "18.3.1",
        true,
        r#"{"name":"react-is","version":"18.3.1","main":"index.js"}"#,
        &[(
            "index.js",
            "module.exports = { isValidElementType: true };\n",
        )],
    );
    reg.publish_simple(
        "@scope/bar",
        "1.2.3",
        true,
        r#"{"name":"@scope/bar","version":"1.2.3","main":"index.js"}"#,
        &[("index.js", "module.exports = 2;\n")],
    );
    reg.publish_simple(
        "pretty-format",
        "30.5.1",
        true,
        r#"{"name":"pretty-format","version":"30.5.1","main":"index.js","dependencies":{"react-is-18":"npm:react-is@^18.3.1","scoped-alias":"npm:@scope/bar@1.2.3"}}"#,
        &[("index.js", "module.exports = require('react-is-18');\n")],
    );
    reg.publish_simple(
        "bad-alias",
        "1.0.0",
        true,
        r#"{"name":"bad-alias","version":"1.0.0","main":"index.js","dependencies":{"foo":"npm:NotAName@1.0.0"}}"#,
        &[("index.js", "module.exports = 1;\n")],
    );
    let resolver = NpmGraphResolver::new(&reg, cas);
    let spec = NpmSpecifier::parse("npm:pretty-format@30.5.1").unwrap();
    let graph = resolver.resolve_specifiers(&[spec]).unwrap();
    let inst = graph.instances().get("pretty-format@30.5.1~0").unwrap();
    let react = inst
        .dependencies
        .get(&PackageName::parse("react-is-18").unwrap())
        .unwrap();
    assert!(react.starts_with("react-is@18.3.1"), "{react}");
    let scoped = inst
        .dependencies
        .get(&PackageName::parse("scoped-alias").unwrap())
        .unwrap();
    assert!(scoped.starts_with("@scope/bar@1.2.3"), "{scoped}");
    let bad = NpmSpecifier::parse("npm:bad-alias@1.0.0").unwrap();
    assert!(resolver.resolve_specifiers(&[bad]).is_err());
}

#[test]
fn oversized_native_is_skipped_and_dot_segments_collapse() {
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let limits = NpmLimits {
        max_file_bytes: 60,
        ..NpmLimits::default()
    };
    let ingestor = TarballIngestor::new(cas.clone(), limits);
    let origin = "https://registry.npmjs.org";
    let native = vec![b'N'; 64];
    let (tgz, sri) = build_tgz(&[
        TarEntrySpec::file(
            "package/package.json",
            br#"{"name":"rolldown","version":"1.0.0","main":"index.js"}"#,
        ),
        TarEntrySpec::file("package/index.js", b"module.exports = 1;\n"),
        TarEntrySpec::file("package/rolldown-binding.android-arm64.node", native),
        TarEntrySpec::file("package/./dist/index.js", b"module.exports = 2;\n"),
    ]);
    let tree = ingestor.ingest(origin, &sri, &tgz).unwrap();
    assert!(tree.is_skipped_native("rolldown-binding.android-arm64.node"));
    assert!(
        tree.get_file("rolldown-binding.android-arm64.node")
            .is_none()
    );
    assert!(tree.get_file("dist/index.js").is_some());
    assert!(tree.get_file("index.js").is_some());

    let js = vec![b'J'; 80];
    let (too_big, too_big_sri) = build_tgz(&[
        TarEntrySpec::file(
            "package/package.json",
            br#"{"name":"big","version":"1.0.0"}"#,
        ),
        TarEntrySpec::file("package/lib/tsc", js),
    ]);
    assert!(matches!(
        ingestor.ingest(origin, &too_big_sri, &too_big),
        Err(TarballError::FileLimitExceeded { .. })
    ));

    let (slip, slip_sri) = build_tgz(&[TarEntrySpec::file("package/../evil.js", b"no".to_vec())]);
    assert!(matches!(
        ingestor.ingest(origin, &slip_sri, &slip),
        Err(TarballError::UnsafeEntryPath { .. })
    ));
}

#[test]
fn empty_peer_ranges_bind_present_siblings_and_omit_absent_optional_peers() {
    use vaeljs_npm::{
        DEFAULT_REGISTRY_ORIGIN, Lockfile, NpmRootRequest, resolve_requests_with_lockfile,
    };

    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();
    reg.publish_simple(
        "host",
        "1.0.0",
        true,
        r#"{"name":"host","version":"1.0.0","type":"module","main":"index.js"}"#,
        &[("index.js", "export default 1;")],
    );
    reg.publish_simple(
        "empty-peer",
        "1.0.0",
        true,
        r#"{"name":"empty-peer","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"host":""}}"#,
        &[("index.js", "export default 1;")],
    );
    reg.publish_simple(
        "empty-optional-peer",
        "1.0.0",
        true,
        r#"{"name":"empty-optional-peer","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"host":""},"peerDependenciesMeta":{"host":{"optional":true}}}"#,
        &[("index.js", "export default 1;")],
    );
    reg.publish_simple(
        "empty-peer-app",
        "1.0.0",
        true,
        r#"{"name":"empty-peer-app","version":"1.0.0","type":"module","main":"index.js","dependencies":{"host":"1.0.0","empty-peer":"1.0.0"}}"#,
        &[("index.js", "export default 1;")],
    );
    reg.publish_simple(
        "empty-optional-app",
        "1.0.0",
        true,
        r#"{"name":"empty-optional-app","version":"1.0.0","type":"module","main":"index.js","dependencies":{"empty-optional-peer":"1.0.0"}}"#,
        &[("index.js", "export default 1;")],
    );

    let resolver = NpmGraphResolver::new(&reg, cas.clone());
    let required_app = NpmSpecifier::parse("npm:empty-peer-app@1.0.0").unwrap();
    let graph = resolver
        .resolve_specifiers(std::slice::from_ref(&required_app))
        .expect("empty required peer range with a present sibling");
    let app_url = graph.resolve_root_specifier(&required_app).unwrap();
    let NpmReferrerResolution::NpmUrl(plugin) = graph
        .resolve_from_npm_referrer(&app_url, "empty-peer")
        .unwrap()
    else {
        panic!("plugin")
    };
    let NpmReferrerResolution::NpmUrl(host) =
        graph.resolve_from_npm_referrer(&plugin, "host").unwrap()
    else {
        panic!("peer")
    };
    assert!(host.as_str().contains("/host/1.0.0/"), "{host}");

    let optional_app = NpmSpecifier::parse("npm:empty-optional-app@1.0.0").unwrap();
    let optional_graph = resolver
        .resolve_specifiers(std::slice::from_ref(&optional_app))
        .expect("absent optional peer with an empty range");
    let optional_app_url = optional_graph
        .resolve_root_specifier(&optional_app)
        .unwrap();
    let NpmReferrerResolution::NpmUrl(optional_plugin) = optional_graph
        .resolve_from_npm_referrer(&optional_app_url, "empty-optional-peer")
        .unwrap()
    else {
        panic!("plugin")
    };
    let instance = optional_graph
        .instances()
        .values()
        .find(|pkg| pkg.name.as_str() == "empty-optional-peer")
        .unwrap();
    assert!(
        instance
            .peer_dependencies
            .get(&PackageName::parse("host").unwrap())
            .is_some_and(Option::is_none),
        "optional empty-range peer must bind absent, not fetch"
    );
    assert!(
        optional_plugin
            .as_str()
            .contains("/empty-optional-peer/1.0.0/")
    );

    // Frozen reload: record each fresh graph separately and reload it offline
    // in frozen mode. Keeping the locks separate keeps the required sibling
    // visible to the required reload while proving the optional graph's absent
    // peer stays absent. The locked-edge parser and peer-order preparation must
    // reproduce both outcomes without consulting a registry.
    let mut required_lock = Lockfile::new();
    assert!(
        required_lock.record_graph(&graph),
        "required empty-peer graph"
    );

    let required_request = NpmRootRequest::from_specifier(&required_app).unwrap();
    let (reloaded, _) = resolve_requests_with_lockfile(
        std::slice::from_ref(&required_request),
        &mut required_lock,
        &cas,
        None::<&MockRegistry>,
        DEFAULT_REGISTRY_ORIGIN,
        true,
        true,
        NpmLimits::default(),
        &TargetPlatform::current(),
    )
    .expect("frozen reload binds the required empty-range peer");
    let reloaded_app = reloaded.resolve_root_specifier(&required_app).unwrap();
    let NpmReferrerResolution::NpmUrl(reloaded_plugin) = reloaded
        .resolve_from_npm_referrer(&reloaded_app, "empty-peer")
        .unwrap()
    else {
        panic!("frozen plugin")
    };
    let NpmReferrerResolution::NpmUrl(reloaded_host) = reloaded
        .resolve_from_npm_referrer(&reloaded_plugin, "host")
        .unwrap()
    else {
        panic!("frozen peer")
    };
    assert!(
        reloaded_host.as_str().contains("/host/1.0.0/"),
        "{reloaded_host}"
    );

    let mut optional_lock = Lockfile::new();
    assert!(
        optional_lock.record_graph(&optional_graph),
        "optional empty-peer graph"
    );
    let optional_request = NpmRootRequest::from_specifier(&optional_app).unwrap();
    let (reloaded_optional, _) = resolve_requests_with_lockfile(
        std::slice::from_ref(&optional_request),
        &mut optional_lock,
        &cas,
        None::<&MockRegistry>,
        DEFAULT_REGISTRY_ORIGIN,
        true,
        true,
        NpmLimits::default(),
        &TargetPlatform::current(),
    )
    .expect("frozen reload keeps the absent optional empty-range peer absent");
    let reloaded_optional_app = reloaded_optional
        .resolve_root_specifier(&optional_app)
        .unwrap();
    let NpmReferrerResolution::NpmUrl(reloaded_optional_plugin) = reloaded_optional
        .resolve_from_npm_referrer(&reloaded_optional_app, "empty-optional-peer")
        .unwrap()
    else {
        panic!("frozen optional plugin")
    };
    let reloaded_instance = reloaded_optional
        .instances()
        .values()
        .find(|pkg| pkg.name.as_str() == "empty-optional-peer")
        .unwrap();
    assert!(
        reloaded_instance
            .peer_dependencies
            .get(&PackageName::parse("host").unwrap())
            .is_none_or(Option::is_none),
        "frozen reload must not fetch the absent optional peer"
    );
    assert!(
        reloaded_optional
            .resolve_from_npm_referrer(&reloaded_optional_plugin, "host")
            .is_err(),
        "the absent optional peer must not become resolvable on frozen reload"
    );
    assert!(
        reloaded_optional_plugin
            .as_str()
            .contains("/empty-optional-peer/1.0.0/")
    );
}

#[test]
fn peer_alias_to_a_dist_tag_is_rejected_on_install() {
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();
    reg.publish_simple(
        "lib",
        "1.0.0",
        true,
        r#"{"name":"lib","version":"1.0.0","type":"module","main":"index.js"}"#,
        &[("index.js", "export default 1;")],
    );
    reg.publish_simple(
        "dist-peer-plugin",
        "1.0.0",
        true,
        r#"{"name":"dist-peer-plugin","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"alias":"npm:lib@latest"}}"#,
        &[("index.js", "export default 1;")],
    );
    reg.publish_simple(
        "dist-peer-app",
        "1.0.0",
        true,
        r#"{"name":"dist-peer-app","version":"1.0.0","type":"module","main":"index.js","dependencies":{"alias":"npm:lib@1.0.0","dist-peer-plugin":"1.0.0"}}"#,
        &[("index.js", "export default 1;")],
    );
    let resolver = NpmGraphResolver::new(&reg, cas);
    let app = NpmSpecifier::parse("npm:dist-peer-app@1.0.0").unwrap();
    let err = match resolver.resolve_specifiers(std::slice::from_ref(&app)) {
        Ok(_) => panic!("a peer alias to a dist-tag must fail on install"),
        Err(err) => err,
    };
    assert!(
        err.to_string().contains("SemVer range") || err.to_string().contains("dist-tag"),
        "{err}"
    );
}

#[test]
fn root_peer_topo_order_or_ranges_and_optional_alias_peers_resolve() {
    use vaeljs_npm::{NpmRootRequest, VersionConstraint};

    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();

    // Bug 1a: `eslint` has an optional peer `jiti`, so `eslint` and `utils` both
    // have non-empty `peerDependencies`; `react-dom` peers on `react`, so
    // `react-dom` and `@radix-ui/react-primitive` both have non-empty `peerDependencies`.
    reg.publish_simple(
        "react",
        "19.3.1",
        true,
        r#"{"name":"react","version":"19.3.1","type":"module","main":"index.js"}"#,
        &[("index.js", "export const ver = '19.3.1';\n")],
    );
    reg.publish_simple(
        "react-dom",
        "19.3.1",
        true,
        r#"{"name":"react-dom","version":"19.3.1","type":"module","main":"index.js","peerDependencies":{"react":"^19.3.1"}}"#,
        &[("index.js", "import 'react'; export const dom = true;\n")],
    );
    reg.publish_simple(
        "@radix-ui/react-primitive",
        "2.2.3",
        true,
        r#"{"name":"@radix-ui/react-primitive","version":"2.2.3","type":"module","main":"index.js","peerDependencies":{"react":"^16.8 || ^17.0 || ^18.0 || ^19.0 || ^19.0.0-rc","react-dom":"^16.8 || ^17.0 || ^18.0 || ^19.0 || ^19.0.0-rc"}}"#,
        &[("index.js", "import 'react-dom'; export const Primitive = {};\n")],
    );
    reg.publish_simple(
        "eslint",
        "10.16.0",
        true,
        r#"{"name":"eslint","version":"10.16.0","type":"module","main":"index.js","peerDependencies":{"jiti":"*"},"peerDependenciesMeta":{"jiti":{"optional":true}}}"#,
        &[("index.js", "export const lint = true;\n")],
    );
    reg.publish_simple(
        "@eslint-community/eslint-utils",
        "4.10.1",
        true,
        r#"{"name":"@eslint-community/eslint-utils","version":"4.10.1","type":"module","main":"index.js","peerDependencies":{"eslint":"^6.0.0 || ^7.0.0 || >=8.0.0"}}"#,
        &[("index.js", "import 'eslint'; export const util = true;\n")],
    );
    // Transitive root peer test: `wrapper` has no direct `peerDependencies`,
    // depends on `@eslint-community/eslint-utils`, and appears BEFORE `eslint`.
    reg.publish_simple(
        "eslint-wrapper",
        "1.0.0",
        true,
        r#"{"name":"eslint-wrapper","version":"1.0.0","type":"module","main":"index.js","dependencies":{"@eslint-community/eslint-utils":"4.10.1"}}"#,
        &[("index.js", "export * from '@eslint-community/eslint-utils';\n")],
    );
    // Bug 1b: optional `npm:` alias peer incompatible with present `typescript@6.0.3`
    // must be omitted cleanly instead of failing with `PeerDependencyMismatch`.
    reg.publish_simple(
        "typescript",
        "6.0.3",
        true,
        r#"{"name":"typescript","version":"6.0.3","type":"module","main":"index.js"}"#,
        &[("index.js", "export const ts = '6.0.3';\n")],
    );
    reg.publish_simple(
        "@typescript-eslint/typescript-estree",
        "8.75.0",
        true,
        r#"{"name":"@typescript-eslint/typescript-estree","version":"8.75.0","type":"module","main":"index.js","peerDependencies":{"typescript":">=4.8.4 <6.1.0","@typescript/native":"npm:typescript@>=7.1.0-dev.20261009.1 || >=7.1.0-beta <7.1.0-dev"},"peerDependenciesMeta":{"@typescript/native":{"optional":true}}}"#,
        &[("index.js", "import 'typescript'; export const parse = true;\n")],
    );
    // Incompatible non-alias optional peer must also be omitted cleanly without failing.
    reg.publish_simple(
        "opt-incompatible",
        "1.0.0",
        true,
        r#"{"name":"opt-incompatible","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"react":"^18.0.0"},"peerDependenciesMeta":{"react":{"optional":true}}}"#,
        &[("index.js", "export const ok = true;\n")],
    );

    let resolver = NpmGraphResolver::new(&reg, cas);
    let req = |name: &str, ver: &str| NpmRootRequest {
        name: PackageName::parse(name).unwrap(),
        constraint: VersionConstraint::parse(ver).unwrap(),
        optional: false,
    };

    // Put peer-requiring package BEFORE its peers (just like `npm_loader` and alphabetical BTreeMap!).
    let graph = resolver
        .resolve_requests(&[
            req("@radix-ui/react-primitive", "2.2.3"),
            req("react", "19.3.1"),
            req("react-dom", "19.3.1"),
            req("eslint-wrapper", "1.0.0"),
            req("eslint", "10.16.0"),
            req("@typescript-eslint/typescript-estree", "8.75.0"),
            req("typescript", "6.0.3"),
            req("opt-incompatible", "1.0.0"),
        ])
        .expect("root peer topological ordering and optional peers must resolve");

    let prim = graph
        .instances()
        .values()
        .find(|p| p.name.as_str() == "@radix-ui/react-primitive")
        .unwrap();
    assert!(
        prim.peer_dependencies
            .get(&PackageName::parse("react-dom").unwrap())
            .and_then(|v| v.as_deref())
            .is_some_and(|id| id.starts_with("react-dom@19.3.1")),
        "{:?}",
        prim.peer_dependencies
    );

    let estree = graph
        .instances()
        .values()
        .find(|p| p.name.as_str() == "@typescript-eslint/typescript-estree")
        .unwrap();
    assert_eq!(
        estree
            .peer_dependencies
            .get(&PackageName::parse("@typescript/native").unwrap()),
        Some(&None),
        "incompatible optional alias peer must be omitted"
    );

    let opt_incomp = graph
        .instances()
        .values()
        .find(|p| p.name.as_str() == "opt-incompatible")
        .unwrap();
    assert_eq!(
        opt_incomp
            .peer_dependencies
            .get(&PackageName::parse("react").unwrap()),
        Some(&None),
        "incompatible optional peer must be omitted"
    );
}

#[test]
fn twenty_layer_diamond_graph_dedups_and_preserves_peer_isolation() {
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();

    // 20-layer diamond: layer i depends on both layer (i+1)-a and (i+1)-b.
    // Without memoization, DFS visits 2^20 = 1,048,576 paths and exceeds 2048!
    reg.publish_simple(
        "d-leaf",
        "1.0.0",
        true,
        r#"{"name":"d-leaf","version":"1.0.0","type":"module","main":"index.js"}"#,
        &[("index.js", "export const v = 1;\n")],
    );
    reg.publish_simple(
        "d-19-a",
        "1.0.0",
        true,
        r#"{"name":"d-19-a","version":"1.0.0","type":"module","main":"index.js","dependencies":{"d-leaf":"1.0.0"}}"#,
        &[("index.js", "export const a = 1;\n")],
    );
    reg.publish_simple(
        "d-19-b",
        "1.0.0",
        true,
        r#"{"name":"d-19-b","version":"1.0.0","type":"module","main":"index.js","dependencies":{"d-leaf":"1.0.0"}}"#,
        &[("index.js", "export const b = 1;\n")],
    );
    for layer in (1..19).rev() {
        let next_a = format!("d-{}-a", layer + 1);
        let next_b = format!("d-{}-b", layer + 1);
        for side in ['a', 'b'] {
            let name = format!("d-{layer}-{side}");
            let pj = format!(
                r#"{{"name":"{name}","version":"1.0.0","type":"module","main":"index.js","dependencies":{{"{next_a}":"1.0.0","{next_b}":"1.0.0"}}}}"#
            );
            reg.publish_simple(
                &name,
                "1.0.0",
                true,
                &pj,
                &[("index.js", "export const ok = true;\n")],
            );
        }
    }
    reg.publish_simple(
        "d-root",
        "1.0.0",
        true,
        r#"{"name":"d-root","version":"1.0.0","type":"module","main":"index.js","dependencies":{"d-1-a":"1.0.0","d-1-b":"1.0.0"}}"#,
        &[("index.js", "export const root = true;\n")],
    );

    let resolver = NpmGraphResolver::new(&reg, cas.clone());
    let spec = NpmSpecifier::parse("npm:d-root@1.0.0").unwrap();
    let graph = resolver
        .resolve_specifiers(&[spec])
        .expect("20-layer diamond must resolve well within 2048 node limit");
    // 1 root + 19*2 intermediates + 1 leaf = 40 unique instances.
    assert_eq!(graph.instances().len(), 40);

    // Also verify memoization preserves distinct peer contexts when a shared
    // subgraph transitively consumes different peer versions.
    let mut peer_reg = MockRegistry::new();
    peer_reg.publish_simple(
        "peer-host",
        "1.0.0",
        false,
        r#"{"name":"peer-host","version":"1.0.0","type":"module","main":"index.js"}"#,
        &[("index.js", "export const v = 1;\n")],
    );
    peer_reg.publish_simple(
        "peer-host",
        "2.0.0",
        true,
        r#"{"name":"peer-host","version":"2.0.0","type":"module","main":"index.js"}"#,
        &[("index.js", "export const v = 2;\n")],
    );
    peer_reg.publish_simple(
        "peer-leaf",
        "1.0.0",
        true,
        r#"{"name":"peer-leaf","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"peer-host":"*"}}"#,
        &[("index.js", "import 'peer-host'; export const leaf = true;\n")],
    );
    peer_reg.publish_simple(
        "shared-mid",
        "1.0.0",
        true,
        r#"{"name":"shared-mid","version":"1.0.0","type":"module","main":"index.js","dependencies":{"peer-leaf":"1.0.0"}}"#,
        &[("index.js", "import 'peer-leaf'; export const mid = true;\n")],
    );
    peer_reg.publish_simple(
        "app-v1",
        "1.0.0",
        true,
        r#"{"name":"app-v1","version":"1.0.0","type":"module","main":"index.js","dependencies":{"peer-host":"1.0.0","shared-mid":"1.0.0"}}"#,
        &[("index.js", "export const a = 1;\n")],
    );
    peer_reg.publish_simple(
        "app-v2",
        "1.0.0",
        true,
        r#"{"name":"app-v2","version":"1.0.0","type":"module","main":"index.js","dependencies":{"peer-host":"2.0.0","shared-mid":"1.0.0"}}"#,
        &[("index.js", "export const a = 2;\n")],
    );
    let peer_resolver = NpmGraphResolver::new(&peer_reg, cas);
    let peer_graph = peer_resolver
        .resolve_specifiers(&[
            NpmSpecifier::parse("npm:app-v1@1.0.0").unwrap(),
            NpmSpecifier::parse("npm:app-v2@1.0.0").unwrap(),
        ])
        .unwrap();
    let mid_instances: Vec<_> = peer_graph
        .instances()
        .values()
        .filter(|p| p.name.as_str() == "shared-mid")
        .collect();
    assert_eq!(
        mid_instances.len(),
        2,
        "shared subgraph with differing transitive peers must not collapse across peer contexts"
    );
}

#[test]
fn oversized_packument_falls_back_to_single_version_endpoint() {
    use std::io::Cursor;
    use std::sync::{Arc, Mutex};

    use vaeljs_npm::{NpmRootRequest, RemoteNpmRegistry, VersionConstraint};
    use vaeljs_remote::{
        RemoteClient, RemoteOptions, RemoteRequest, RemoteResponse, RemoteTransport,
    };

    struct OversizedPackTransport {
        seen_urls: Mutex<Vec<String>>,
    }
    impl RemoteTransport for OversizedPackTransport {
        fn get(&self, request: &RemoteRequest<'_>) -> Result<RemoteResponse, String> {
            let url_str = request.url.to_string();
            self.seen_urls.lock().unwrap().push(url_str.clone());
            if url_str.ends_with("/giant") {
                return Ok(RemoteResponse {
                    status: 200,
                    location: None,
                    declared_length: Some(25_822_546),
                    etag: None,
                    last_modified: None,
                    cache_control: Some("no-store".to_owned()),
                    date: None,
                    age: None,
                    content_type: Some("application/vnd.npm.install-v1+json".to_owned()),
                    body: Box::new(Cursor::new(Vec::new())),
                });
            }
            if url_str.ends_with("/giant/16.5.1") || url_str.ends_with("/giant/latest") {
                let body = br#"{
                    "name":"giant",
                    "version":"16.5.1",
                    "dependencies":{"dep":"^1.0.0"},
                    "peerDependencies":{"react":"^19.0.0"},
                    "peerDependenciesMeta":{"react":{"optional":true}},
                    "dist":{"tarball":"https://registry.npmjs.org/giant/-/giant-16.5.1.tgz","integrity":"sha512-x"}
                }"#
                .to_vec();
                return Ok(RemoteResponse {
                    status: 200,
                    location: None,
                    declared_length: Some(body.len() as u64),
                    etag: None,
                    last_modified: None,
                    cache_control: Some("no-store".to_owned()),
                    date: None,
                    age: None,
                    content_type: Some("application/json".to_owned()),
                    body: Box::new(Cursor::new(body)),
                });
            }
            Ok(RemoteResponse {
                status: 404,
                location: None,
                declared_length: Some(0),
                etag: None,
                last_modified: None,
                cache_control: Some("no-store".to_owned()),
                date: None,
                age: None,
                content_type: Some("application/json".to_owned()),
                body: Box::new(Cursor::new(Vec::new())),
            })
        }
    }

    let transport = Arc::new(OversizedPackTransport {
        seen_urls: Mutex::new(Vec::new()),
    });
    let client =
        RemoteClient::with_transport(RemoteOptions::new().without_cache(), transport.clone());
    let registry = RemoteNpmRegistry::with_client("https://registry.npmjs.org", client);
    let pkg = PackageName::parse("giant").unwrap();

    // Direct `fetch_packument` stays bounded by 16 MiB.
    assert!(registry.fetch_packument(&pkg).is_err());

    // Exact version and dist-tag fall back to `/<pkg>/<version_or_tag>` under 16 MiB.
    let exact = registry
        .fetch_packument_for_constraint(&pkg, &VersionConstraint::parse("16.5.1").unwrap())
        .expect("exact version fallback");
    assert_eq!(
        exact.versions["16.5.1"]
            .dependencies
            .get("dep")
            .map(String::as_str),
        Some("^1.0.0")
    );
    assert!(exact.versions["16.5.1"].peer_dependencies_meta["react"].optional);

    let latest = registry
        .fetch_packument_for_constraint(&pkg, &VersionConstraint::parse("latest").unwrap())
        .expect("dist-tag fallback");
    assert_eq!(
        latest.dist_tags.get("latest").map(String::as_str),
        Some("16.5.1")
    );

    // Arbitrary SemVer ranges still respect the 16 MiB cap rather than guessing.
    assert!(
        registry
            .fetch_packument_for_constraint(&pkg, &VersionConstraint::parse("^16.0.0").unwrap())
            .is_err()
    );

    // Ensure `NpmRootRequest` constraint works end-to-end.
    let req =
        NpmRootRequest::from_specifier(&NpmSpecifier::parse("npm:giant@16.5.1").unwrap()).unwrap();
    assert_eq!(req.constraint.to_string(), "16.5.1");
    let seen = transport.seen_urls.lock().unwrap();
    assert!(seen.iter().any(|u| u.ends_with("/giant/16.5.1")));
    assert!(seen.iter().any(|u| u.ends_with("/giant/latest")));
}

#[test]
fn transitive_alias_peer_retry_handles_both_orders_and_preserves_precedence() {
    let mut reg = MockRegistry::new();
    reg.publish_simple(
        "wrapper",
        "1.0.0",
        true,
        r#"{"name":"wrapper","version":"1.0.0","exports":"./index.js","dependencies":{"consumer":"1.0.0"}}"#,
        &[("index.js", "module.exports = require('consumer');\n")],
    );
    reg.publish_simple(
        "consumer",
        "1.0.0",
        true,
        r#"{"name":"consumer","version":"1.0.0","exports":"./index.js","peerDependencies":{"host-alias":"npm:host@^1.0.0"}}"#,
        &[("index.js", "module.exports = require('host-alias');\n")],
    );
    reg.publish_simple(
        "host",
        "1.0.0",
        false,
        r#"{"name":"host","version":"1.0.0","exports":"./index.js"}"#,
        &[("index.js", "module.exports = { ver: '1.0.0' };\n")],
    );
    reg.publish_simple(
        "host",
        "2.0.0",
        true,
        r#"{"name":"host","version":"2.0.0","exports":"./index.js"}"#,
        &[("index.js", "module.exports = { ver: '2.0.0' };\n")],
    );
    reg.publish_simple(
        "host-alias",
        "1.0.0",
        true,
        r#"{"name":"host-alias","version":"1.0.0","exports":"./index.js"}"#,
        &[("index.js", "module.exports = { realAliasPkg: true };\n")],
    );

    for specs in [
        ["npm:wrapper@1.0.0", "npm:host@1.0.0"],
        ["npm:host@1.0.0", "npm:wrapper@1.0.0"],
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let cas = CasStore::new(tmp.path());
        let resolver = NpmGraphResolver::new(&reg, cas);
        let parsed: Vec<_> = specs
            .iter()
            .map(|s| NpmSpecifier::parse(s).unwrap())
            .collect();
        let graph = resolver.resolve_specifiers(&parsed).unwrap();
        let consumer = graph
            .instances()
            .values()
            .find(|p| p.name.as_str() == "consumer")
            .expect("consumer instance");
        let bound = consumer
            .peer_dependencies
            .get(&PackageName::parse("host-alias").unwrap())
            .and_then(|v| v.as_deref());
        assert_eq!(bound, Some("host@1.0.0~0"), "{specs:?}");
    }

    // Precedence: if a sibling root actually matches the binding name `host-alias`,
    // retry must prefer `host-alias` over falling back to `host`, regardless of order.
    for specs in [
        [
            "npm:wrapper@1.0.0",
            "npm:host-alias@1.0.0",
            "npm:host@1.0.0",
        ],
        [
            "npm:wrapper@1.0.0",
            "npm:host@1.0.0",
            "npm:host-alias@1.0.0",
        ],
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let cas = CasStore::new(tmp.path());
        let resolver = NpmGraphResolver::new(&reg, cas);
        let parsed: Vec<_> = specs
            .iter()
            .map(|s| NpmSpecifier::parse(s).unwrap())
            .collect();
        let err = resolver
            .resolve_specifiers(&parsed)
            .expect_err("visible host-alias must not be bypassed in favor of host");
        assert!(
            matches!(err, ResolverError::UnresolvedTarget { ref reason } if reason.contains("different package")),
            "{specs:?}: {err:?}"
        );
    }

    // Incompatible `host@2.0.0` still surfaces `PeerDependencyMismatch` on `host-alias`.
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let resolver = NpmGraphResolver::new(&reg, cas);
    let err = resolver
        .resolve_specifiers(&[
            NpmSpecifier::parse("npm:wrapper@1.0.0").unwrap(),
            NpmSpecifier::parse("npm:host@2.0.0").unwrap(),
        ])
        .expect_err("host@2.0.0 fails ^1.0.0 peer constraint");
    assert!(
        matches!(
            err,
            ResolverError::PeerDependencyMismatch {
                ref peer,
                ref found_version,
                ..
            } if peer == "host-alias" && found_version == "2.0.0"
        ),
        "{err:?}"
    );
}

#[test]
fn shared_parent_with_incompatible_optional_and_required_peer_preserves_distinct_contexts() {
    let mut reg = MockRegistry::new();
    for ver in ["1.0.0", "2.0.0"] {
        reg.publish_simple(
            "p",
            ver,
            ver == "2.0.0",
            &format!(r#"{{"name":"p","version":"{ver}","exports":"./index.js"}}"#),
            &[("index.js", &format!("exports.ver = '{ver}';\n"))],
        );
    }
    // `a-opt-child` sorts before `b-req-child`; its optional peer `p` rejects both 1.0.0 and 2.0.0
    // so it always resolves `p` to None, while `b-req-child` binds `p` to 1.0.0 or 2.0.0.
    reg.publish_simple(
        "a-opt-child",
        "1.0.0",
        true,
        r#"{"name":"a-opt-child","version":"1.0.0","exports":"./index.js","peerDependencies":{"p":"^99.0.0"},"peerDependenciesMeta":{"p":{"optional":true}}}"#,
        &[("index.js", "exports.opt = true;\n")],
    );
    reg.publish_simple(
        "b-req-child",
        "1.0.0",
        true,
        r#"{"name":"b-req-child","version":"1.0.0","exports":"./index.js","peerDependencies":{"p":"^1.0.0 || ^2.0.0"}}"#,
        &[("index.js", "module.exports = require('p');\n")],
    );
    reg.publish_simple(
        "shared-parent",
        "1.0.0",
        true,
        r#"{"name":"shared-parent","version":"1.0.0","exports":"./index.js","dependencies":{"a-opt-child":"1.0.0","b-req-child":"1.0.0"}}"#,
        &[("index.js", "exports.req = require('b-req-child');\n")],
    );
    reg.publish_simple(
        "outer-v1",
        "1.0.0",
        true,
        r#"{"name":"outer-v1","version":"1.0.0","exports":"./index.js","dependencies":{"p":"1.0.0","shared-parent":"1.0.0"}}"#,
        &[("index.js", "exports.shared = require('shared-parent');\n")],
    );
    reg.publish_simple(
        "outer-v2",
        "1.0.0",
        true,
        r#"{"name":"outer-v2","version":"1.0.0","exports":"./index.js","dependencies":{"p":"2.0.0","shared-parent":"1.0.0"}}"#,
        &[("index.js", "exports.shared = require('shared-parent');\n")],
    );

    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let resolver = NpmGraphResolver::new(&reg, cas);
    let graph = resolver
        .resolve_specifiers(&[
            NpmSpecifier::parse("npm:outer-v1@1.0.0").unwrap(),
            NpmSpecifier::parse("npm:outer-v2@1.0.0").unwrap(),
        ])
        .unwrap();

    let p_name = PackageName::parse("p").unwrap();
    let sp_name = PackageName::parse("shared-parent").unwrap();
    let req_name = PackageName::parse("b-req-child").unwrap();
    let opt_name = PackageName::parse("a-opt-child").unwrap();

    let sp_for_outer = |outer_name: &str| -> String {
        graph
            .instances()
            .values()
            .find(|p| p.name.as_str() == outer_name)
            .expect("outer package")
            .dependencies[&sp_name]
            .clone()
    };
    let sp1 = sp_for_outer("outer-v1");
    let sp2 = sp_for_outer("outer-v2");
    assert_ne!(
        sp1, sp2,
        "shared-parent instances under outer-v1 and outer-v2 must not collide"
    );

    let req1 = &graph.instances()[&sp1].dependencies[&req_name];
    let req2 = &graph.instances()[&sp2].dependencies[&req_name];
    assert_ne!(req1, req2);
    assert_eq!(
        graph.instances()[req1].peer_dependencies[&p_name].as_deref(),
        Some("p@1.0.0~0")
    );
    assert_eq!(
        graph.instances()[req2].peer_dependencies[&p_name].as_deref(),
        Some("p@2.0.0~0")
    );

    for sp_id in [&sp1, &sp2] {
        let opt_id = &graph.instances()[sp_id].dependencies[&opt_name];
        assert!(graph.instances()[opt_id].peer_dependencies[&p_name].is_none());
    }
}

#[test]
fn cumulative_work_budget_caps_wide_manifests_and_optional_roots_and_topo_orders_cleanly() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingRegistry {
        inner: MockRegistry,
        packument_calls: AtomicUsize,
    }

    impl NpmRegistry for CountingRegistry {
        fn registry_origin(&self) -> &str {
            self.inner.registry_origin()
        }

        fn fetch_packument(&self, package_name: &PackageName) -> Result<Packument, ResolverError> {
            self.packument_calls.fetch_add(1, Ordering::Relaxed);
            self.inner.fetch_packument(package_name)
        }

        fn fetch_tarball(
            &self,
            tarball_url: &str,
            integrity: &str,
        ) -> Result<Vec<u8>, ResolverError> {
            self.inner.fetch_tarball(tarball_url, integrity)
        }
    }

    let mut base = MockRegistry::new();
    let mut opt_map = String::new();
    for i in 0..50 {
        let name = format!("opt-{i:02}");
        base.publish_simple(
            &name,
            "1.0.0",
            true,
            &format!(r#"{{"name":"{name}","version":"1.0.0","exports":"./index.js"}}"#),
            &[("index.js", "exports.ok = true;\n")],
        );
        if i < 40 {
            if !opt_map.is_empty() {
                opt_map.push(',');
            }
            opt_map.push_str(&format!(r#""{name}":"1.0.0""#));
        }
    }
    base.publish_simple(
        "wide",
        "1.0.0",
        true,
        &format!(
            r#"{{"name":"wide","version":"1.0.0","exports":"./index.js","optionalDependencies":{{{opt_map}}}}}"#
        ),
        &[("index.js", "exports.wide = true;\n")],
    );

    // Wide optionalDependencies inside a single node must fail before fetching all 40 children.
    let tmp1 = tempfile::tempdir().unwrap();
    let reg1 = CountingRegistry {
        inner: base,
        packument_calls: AtomicUsize::new(0),
    };
    let resolver1 =
        NpmGraphResolver::new(&reg1, CasStore::new(tmp1.path())).with_limits(NpmLimits {
            max_graph_packages: 2,
            ..NpmLimits::default()
        });
    let err1 = resolver1
        .resolve_specifiers(&[NpmSpecifier::parse("npm:wide@1.0.0").unwrap()])
        .expect_err("wide optional manifest must trip cumulative step budget");
    assert!(matches!(
        err1,
        ResolverError::WorkBudgetExceeded { limit: 32 }
    ));
    assert!(
        reg1.packument_calls.load(Ordering::Relaxed) < 35,
        "step budget must stop before fetching all 40 optional deps: {}",
        reg1.packument_calls.load(Ordering::Relaxed)
    );

    // Wide optional root request list must also fail before fetching all 50 roots.
    reg1.packument_calls.store(0, Ordering::Relaxed);
    let tmp2 = tempfile::tempdir().unwrap();
    let resolver2 =
        NpmGraphResolver::new(&reg1, CasStore::new(tmp2.path())).with_limits(NpmLimits {
            max_graph_packages: 2,
            ..NpmLimits::default()
        });
    let roots: Vec<_> = (0..50)
        .map(|i| vaeljs_npm::NpmRootRequest {
            name: PackageName::parse(&format!("opt-{i:02}")).unwrap(),
            constraint: vaeljs_npm::VersionConstraint::parse("1.0.0").unwrap(),
            optional: true,
        })
        .collect();
    let err2 = resolver2
        .resolve_requests(&roots)
        .expect_err("wide root list must trip cumulative step budget");
    assert!(matches!(
        err2,
        ResolverError::WorkBudgetExceeded { limit: 32 }
    ));
    assert!(
        reg1.packument_calls.load(Ordering::Relaxed) < 35,
        "step budget must stop before fetching all 50 optional roots: {}",
        reg1.packument_calls.load(Ordering::Relaxed)
    );

    // Iterative Kahn topological sort over sibling chains + mutual peer cycle.
    let mut topo_reg = MockRegistry::new();
    let mut top_deps = Vec::new();
    for i in 0..25 {
        let name = format!("c-{i:02}");
        top_deps.push(format!(r#""{name}":"1.0.0""#));
        let peers = match i {
            20 => r#","peerDependencies":{"c-05":"1.0.0"}"#,
            5 => r#","peerDependencies":{"c-15":"1.0.0"}"#,
            15 => r#","peerDependencies":{"c-00":"1.0.0"}"#,
            _ => "",
        };
        topo_reg.publish_simple(
            &name,
            "1.0.0",
            true,
            &format!(r#"{{"name":"{name}","version":"1.0.0","exports":"./index.js"{peers}}}"#),
            &[("index.js", "exports.ok = true;\n")],
        );
    }
    topo_reg.publish_simple(
        "cyc-a",
        "1.0.0",
        true,
        r#"{"name":"cyc-a","version":"1.0.0","exports":"./index.js","peerDependencies":{"cyc-b":"1.0.0"},"peerDependenciesMeta":{"cyc-b":{"optional":true}}}"#,
        &[("index.js", "exports.a = true;\n")],
    );
    topo_reg.publish_simple(
        "cyc-b",
        "1.0.0",
        true,
        r#"{"name":"cyc-b","version":"1.0.0","exports":"./index.js","peerDependencies":{"cyc-a":"1.0.0"}}"#,
        &[("index.js", "exports.b = true;\n")],
    );
    top_deps.push(r#""cyc-a":"1.0.0""#.to_owned());
    top_deps.push(r#""cyc-b":"1.0.0""#.to_owned());
    topo_reg.publish_simple(
        "top",
        "1.0.0",
        true,
        &format!(
            r#"{{"name":"top","version":"1.0.0","exports":"./index.js","dependencies":{{{}}}}}"#,
            top_deps.join(",")
        ),
        &[("index.js", "exports.top = true;\n")],
    );

    let tmp3 = tempfile::tempdir().unwrap();
    let graph = NpmGraphResolver::new(&topo_reg, CasStore::new(tmp3.path()))
        .resolve_specifiers(&[NpmSpecifier::parse("npm:top@1.0.0").unwrap()])
        .unwrap();
    let c05 = graph
        .instances()
        .values()
        .find(|p| p.name.as_str() == "c-05")
        .unwrap();
    let c20 = graph
        .instances()
        .values()
        .find(|p| p.name.as_str() == "c-20")
        .unwrap();
    assert_eq!(
        c20.peer_dependencies[&PackageName::parse("c-05").unwrap()].as_deref(),
        Some(c05.instance_id.as_str())
    );
    let cyc_a = graph
        .instances()
        .values()
        .find(|p| p.name.as_str() == "cyc-a")
        .unwrap();
    let cyc_b = graph
        .instances()
        .values()
        .find(|p| p.name.as_str() == "cyc-b")
        .unwrap();
    assert!(
        cyc_a.peer_dependencies[&PackageName::parse("cyc-b").unwrap()].is_none(),
        "deterministic Kahn cycle-breaker selects cyc-a first and omits its optional peer cyc-b"
    );
    assert_eq!(
        cyc_b.peer_dependencies[&PackageName::parse("cyc-a").unwrap()].as_deref(),
        Some(cyc_a.instance_id.as_str())
    );
}

#[test]
fn oversized_packument_end_to_end_remembers_full_endpoint_provenance_and_strips_redirect_auth() {
    use std::io::Cursor;
    use std::sync::{Arc, Mutex};

    use vaeljs_npm::{NpmRootRequest, NpmrcConfig, RemoteNpmRegistry, VersionConstraint};
    use vaeljs_remote::{
        RemoteClient, RemoteOptions, RemoteRequest, RemoteResponse, RemoteTransport,
    };

    let (giant_tgz, giant_sri) = build_tgz(&[
        TarEntrySpec::dir("package/"),
        TarEntrySpec::file(
            "package/package.json",
            br#"{"name":"giant","version":"16.5.1","exports":"./index.js"}"#.to_vec(),
        ),
        TarEntrySpec::file("package/index.js", b"exports.giant = true;\n".to_vec()),
    ]);
    let (single_tgz, single_sri) = build_tgz(&[
        TarEntrySpec::dir("package/"),
        TarEntrySpec::file(
            "package/package.json",
            br#"{"name":"single","version":"1.0.0","exports":"./index.js"}"#.to_vec(),
        ),
        TarEntrySpec::file("package/index.js", b"exports.single = true;\n".to_vec()),
    ]);

    let giant_meta = format!(
        r#"{{"name":"giant","version":"16.5.1","dist":{{"tarball":"https://registry.npmjs.org/giant/-/giant-16.5.1.tgz","integrity":"{giant_sri}"}}}}"#
    )
    .into_bytes();
    let single_full = format!(
        r#"{{"name":"single","dist-tags":{{}},"versions":{{"1.0.0":{{"version":"1.0.0","dist":{{"tarball":"https://registry.npmjs.org/single/-/single-1.0.0.tgz","integrity":"{single_sri}"}}}}}}}}"#
    )
    .into_bytes();

    struct ProvenanceTransport {
        requests: Mutex<Vec<(String, Option<String>)>>,
        giant_meta: Vec<u8>,
        giant_tgz: Vec<u8>,
        single_full: Vec<u8>,
        single_tgz: Vec<u8>,
    }

    impl RemoteTransport for ProvenanceTransport {
        fn get(&self, request: &RemoteRequest<'_>) -> Result<RemoteResponse, String> {
            let url = request.url.as_str().to_owned();
            self.requests
                .lock()
                .unwrap()
                .push((url.clone(), request.authorization.map(str::to_owned)));

            let ok = |ct: &str, body: Vec<u8>| -> Result<RemoteResponse, String> {
                Ok(RemoteResponse {
                    status: 200,
                    location: None,
                    declared_length: Some(body.len() as u64),
                    etag: None,
                    last_modified: None,
                    cache_control: Some("no-store".to_owned()),
                    date: None,
                    age: None,
                    content_type: Some(ct.to_owned()),
                    body: Box::new(Cursor::new(body)),
                })
            };

            match url.as_str() {
                "https://registry.npmjs.org/giant" => Ok(RemoteResponse {
                    status: 200,
                    location: None,
                    declared_length: Some(25_822_546),
                    etag: None,
                    last_modified: None,
                    cache_control: Some("no-store".to_owned()),
                    date: None,
                    age: None,
                    content_type: Some("application/vnd.npm.install-v1+json".to_owned()),
                    body: Box::new(Cursor::new(Vec::new())),
                }),
                "https://registry.npmjs.org/giant/16.5.1" => Ok(RemoteResponse {
                    status: 302,
                    location: Some("https://cdn.example.invalid/giant-16.5.1.json".to_owned()),
                    declared_length: Some(0),
                    etag: None,
                    last_modified: None,
                    cache_control: Some("no-store".to_owned()),
                    date: None,
                    age: None,
                    content_type: Some("application/json".to_owned()),
                    body: Box::new(Cursor::new(Vec::new())),
                }),
                "https://cdn.example.invalid/giant-16.5.1.json"
                | "https://registry.npmjs.org/giant/latest" => {
                    ok("application/json", self.giant_meta.clone())
                }
                "https://registry.npmjs.org/giant/bad-tag" => {
                    ok("text/html", b"<html>nope</html>".to_vec())
                }
                "https://registry.npmjs.org/giant/-/giant-16.5.1.tgz" => {
                    ok("application/octet-stream", self.giant_tgz.clone())
                }
                "https://registry.npmjs.org/single" => ok(
                    "application/vnd.npm.install-v1+json",
                    self.single_full.clone(),
                ),
                "https://registry.npmjs.org/single/-/single-1.0.0.tgz" => {
                    ok("application/octet-stream", self.single_tgz.clone())
                }
                _ => Ok(RemoteResponse {
                    status: 404,
                    location: None,
                    declared_length: Some(0),
                    etag: None,
                    last_modified: None,
                    cache_control: Some("no-store".to_owned()),
                    date: None,
                    age: None,
                    content_type: Some("application/json".to_owned()),
                    body: Box::new(Cursor::new(Vec::new())),
                }),
            }
        }
    }

    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    fs::write(
        home.path().join(".npmrc"),
        "//registry.npmjs.org/:_authToken=${TEST_NPM_TOK}\n",
    )
    .unwrap();
    let npmrc = NpmrcConfig::load_for_project(project.path(), Some(home.path()), &|key| {
        (key == "TEST_NPM_TOK").then(|| "tok_secret".to_owned())
    })
    .unwrap();

    let transport = Arc::new(ProvenanceTransport {
        requests: Mutex::new(Vec::new()),
        giant_meta,
        giant_tgz,
        single_full,
        single_tgz,
    });
    let client =
        RemoteClient::with_transport(RemoteOptions::new().without_cache(), transport.clone());
    let registry =
        RemoteNpmRegistry::with_client_and_npmrc("https://registry.npmjs.org", client, npmrc, true);

    let cas_dir = tempfile::tempdir().unwrap();
    let resolver = NpmGraphResolver::new(&registry, CasStore::new(cas_dir.path()));
    let giant_pkg = PackageName::parse("giant").unwrap();
    let single_pkg = PackageName::parse("single").unwrap();
    let graph = resolver
        .resolve_requests(&[
            NpmRootRequest {
                name: giant_pkg.clone(),
                constraint: VersionConstraint::parse("16.5.1").unwrap(),
                optional: false,
            },
            NpmRootRequest {
                name: giant_pkg.clone(),
                constraint: VersionConstraint::parse("latest").unwrap(),
                optional: false,
            },
            NpmRootRequest {
                name: single_pkg.clone(),
                constraint: VersionConstraint::parse("1.0.0").unwrap(),
                optional: false,
            },
            NpmRootRequest {
                name: single_pkg.clone(),
                constraint: VersionConstraint::parse("^1.0.0").unwrap(),
                optional: false,
            },
        ])
        .unwrap();
    assert!(graph.instances().contains_key("giant@16.5.1~0"));
    assert!(graph.instances().contains_key("single@1.0.0~0"));

    // Cross-origin redirect on single-version endpoint strips Authorization header,
    // `/giant` was attempted once (`oversized_full_packuments` skipped retrying it for `latest`),
    // and `/single` was cached as `Full` despite having 1 version and empty `dist-tags`.
    {
        let log = transport.requests.lock().unwrap();
        assert_eq!(
            log.iter()
                .filter(|(u, _)| u == "https://registry.npmjs.org/giant")
                .count(),
            1
        );
        assert_eq!(
            log.iter()
                .filter(|(u, _)| u == "https://registry.npmjs.org/single")
                .count(),
            1
        );
        assert!(
            log.iter()
                .any(|(u, auth)| u == "https://registry.npmjs.org/giant/16.5.1"
                    && auth.as_deref() == Some("Bearer tok_secret"))
        );
        assert!(log.iter().any(
            |(u, auth)| u == "https://cdn.example.invalid/giant-16.5.1.json" && auth.is_none()
        ));
    }

    // Wrong fallback content-type fails closed.
    let cas_dir2 = tempfile::tempdir().unwrap();
    let resolver2 = NpmGraphResolver::new(&registry, CasStore::new(cas_dir2.path()));
    let bad_ct = resolver2
        .resolve_requests(&[NpmRootRequest {
            name: giant_pkg,
            constraint: VersionConstraint::parse("bad-tag").unwrap(),
            optional: false,
        }])
        .expect_err("text/html fallback response must be rejected");
    assert!(bad_ct.to_string().contains("content-type"), "{bad_ct}");
}

#[test]
fn unlocked_tarball_version_mismatch_fails_closed() {
    let mut reg = MockRegistry::new();
    let (tgz, sri) = build_tgz(&[
        TarEntrySpec::dir("package/"),
        TarEntrySpec::file(
            "package/package.json",
            br#"{"name":"spoof","version":"2.0.0","exports":"./index.js"}"#.to_vec(),
        ),
        TarEntrySpec::file("package/index.js", b"exports.spoof = true;\n".to_vec()),
    ]);
    reg.publish(
        "spoof",
        "1.0.0",
        &[("latest", "1.0.0")],
        MockPackageVersion {
            version: "1.0.0".to_owned(),
            tgz,
            integrity: Some(sri),
            dependencies: BTreeMap::new(),
            optional_dependencies: BTreeMap::new(),
            peer_dependencies: BTreeMap::new(),
            peer_dependencies_meta: BTreeMap::new(),
            os: None,
            cpu: None,
            libc: None,
        },
    );

    let tmp = tempfile::tempdir().unwrap();
    let resolver = NpmGraphResolver::new(&reg, CasStore::new(tmp.path()));
    let err = resolver
        .resolve_specifiers(&[NpmSpecifier::parse("npm:spoof@1.0.0").unwrap()])
        .expect_err("tarball package.json version mismatch must fail closed");
    assert!(
        matches!(
            err,
            ResolverError::PackageVersionMismatch {
                ref package,
                ref expected,
                ref actual,
            } if package == "spoof" && expected == "1.0.0" && actual == "2.0.0"
        ),
        "{err:?}"
    );
}

#[test]
fn legacy_fetch_packument_for_constraint_defaults_to_unknown_provenance_and_stays_constraint_scoped()
 {
    let mut base = MockRegistry::new();
    base.publish_simple(
        "root-a",
        "1.0.0",
        true,
        r#"{"name":"root-a","version":"1.0.0","exports":"./index.js","dependencies":{"dual-legacy":"1.0.0"}}"#,
        &[("index.js", "export const a = 1;\n")],
    );
    base.publish_simple(
        "root-b",
        "1.0.0",
        true,
        r#"{"name":"root-b","version":"1.0.0","exports":"./index.js","dependencies":{"dual-legacy":"2.0.0"}}"#,
        &[("index.js", "export const b = 2;\n")],
    );
    base.publish_simple(
        "dual-legacy",
        "1.0.0",
        false,
        r#"{"name":"dual-legacy","version":"1.0.0","exports":"./index.js"}"#,
        &[("index.js", "export const v = '1.0.0';\n")],
    );
    base.publish_simple(
        "dual-legacy",
        "2.0.0",
        false,
        r#"{"name":"dual-legacy","version":"2.0.0","exports":"./index.js"}"#,
        &[("index.js", "export const v = '2.0.0';\n")],
    );

    // Custom registry implementing ONLY legacy `fetch_packument_for_constraint`
    // (leaving `fetch_packument_for_constraint_with_provenance` at the trait
    // default, which must return `PackumentProvenance::Unknown`).
    struct LegacyConstraintOnlyRegistry {
        inner: MockRegistry,
    }

    impl NpmRegistry for LegacyConstraintOnlyRegistry {
        fn registry_origin(&self) -> &str {
            self.inner.registry_origin()
        }

        fn fetch_packument(&self, package_name: &PackageName) -> Result<Packument, ResolverError> {
            if package_name.as_str() == "dual-legacy" {
                return Err(ResolverError::Registry {
                    package: package_name.to_string(),
                    reason: "unexpected full packument fetch for legacy-scoped package".to_owned(),
                });
            }
            self.inner.fetch_packument(package_name)
        }

        fn fetch_packument_for_constraint(
            &self,
            package_name: &PackageName,
            constraint: &vaeljs_npm::VersionConstraint,
        ) -> Result<Packument, ResolverError> {
            if package_name.as_str() != "dual-legacy" {
                return self.inner.fetch_packument(package_name);
            }
            let raw = constraint.to_string();
            let full = self.inner.fetch_packument(package_name)?;
            let want = match raw.as_str() {
                "1.0.0" => "1.0.0",
                "2.0.0" => "2.0.0",
                other => {
                    return Err(ResolverError::Registry {
                        package: package_name.to_string(),
                        reason: format!("unexpected constraint {other}"),
                    });
                }
            };
            let ver = full.versions.get(want).unwrap();
            let bytes = serde_json::to_vec(&serde_json::json!({
                "name": "dual-legacy",
                "dist-tags": {},
                "versions": {
                    want: {
                        "version": ver.version,
                        "dist": {
                            "tarball": ver.dist.tarball,
                            "integrity": ver.dist.integrity,
                        }
                    }
                }
            }))
            .unwrap();
            Packument::parse_bytes(&bytes, 16 * 1024 * 1024)
        }

        fn fetch_tarball(
            &self,
            tarball_url: &str,
            integrity: &str,
        ) -> Result<Vec<u8>, ResolverError> {
            self.inner.fetch_tarball(tarball_url, integrity)
        }
    }

    let reg = LegacyConstraintOnlyRegistry { inner: base };
    let (p, provenance) = reg
        .fetch_packument_for_constraint_with_provenance(
            &PackageName::parse("dual-legacy").unwrap(),
            &vaeljs_npm::VersionConstraint::parse("1.0.0").unwrap(),
            false,
        )
        .unwrap();
    assert_eq!(provenance, vaeljs_npm::PackumentProvenance::Unknown);
    assert!(p.versions.contains_key("1.0.0"));

    let tmp = tempfile::tempdir().unwrap();
    let resolver = NpmGraphResolver::new(&reg, CasStore::new(tmp.path()));
    let graph = resolver
        .resolve_specifiers(&[
            NpmSpecifier::parse("npm:root-a@1.0.0").unwrap(),
            NpmSpecifier::parse("npm:root-b@1.0.0").unwrap(),
        ])
        .expect("Unknown provenance packuments must stay constraint-scoped per constraint");

    let dual = PackageName::parse("dual-legacy").unwrap();
    let root_a_id = graph
        .root_instance_id(&PackageName::parse("root-a").unwrap(), "1.0.0")
        .unwrap();
    let root_b_id = graph
        .root_instance_id(&PackageName::parse("root-b").unwrap(), "1.0.0")
        .unwrap();
    let a_dep = graph.instances()[root_a_id]
        .resolve_declared_dep(&dual)
        .unwrap();
    let b_dep = graph.instances()[root_b_id]
        .resolve_declared_dep(&dual)
        .unwrap();
    assert_eq!(graph.instances()[a_dep].version, "1.0.0");
    assert_eq!(graph.instances()[b_dep].version, "2.0.0");
}

#[test]
fn remote_registry_records_full_oversize_immediately_across_optional_and_bad_tag_fallbacks() {
    use std::io::Cursor;
    use std::sync::{Arc, Mutex};
    use vaeljs_remote::{
        RemoteClient, RemoteOptions, RemoteRequest, RemoteResponse, RemoteTransport,
    };

    let (giant_tgz, giant_sri) = build_tgz(&[
        TarEntrySpec::dir("package/"),
        TarEntrySpec::file(
            "package/package.json",
            br#"{"name":"giant","version":"16.5.1","exports":"./index.js"}"#.to_vec(),
        ),
        TarEntrySpec::file("package/index.js", b"exports.giant = true;\n".to_vec()),
    ]);
    let giant_meta = format!(
        r#"{{"name":"giant","version":"16.5.1","dist":{{"tarball":"https://registry.npmjs.org/giant/-/giant-16.5.1.tgz","integrity":"{giant_sri}"}}}}"#
    )
    .into_bytes();

    struct ImmediateOversizeTransport {
        requests: Mutex<Vec<String>>,
        giant_meta: Vec<u8>,
        giant_tgz: Vec<u8>,
    }

    impl RemoteTransport for ImmediateOversizeTransport {
        fn get(&self, request: &RemoteRequest<'_>) -> Result<RemoteResponse, String> {
            let url = request.url.as_str().to_owned();
            self.requests.lock().unwrap().push(url.clone());

            let ok = |ct: &str, body: Vec<u8>| -> Result<RemoteResponse, String> {
                Ok(RemoteResponse {
                    status: 200,
                    location: None,
                    declared_length: Some(body.len() as u64),
                    etag: None,
                    last_modified: None,
                    cache_control: Some("no-store".to_owned()),
                    date: None,
                    age: None,
                    content_type: Some(ct.to_owned()),
                    body: Box::new(Cursor::new(body)),
                })
            };

            match url.as_str() {
                "https://registry.npmjs.org/giant" => Ok(RemoteResponse {
                    status: 200,
                    location: None,
                    declared_length: Some(25_822_546),
                    etag: None,
                    last_modified: None,
                    cache_control: Some("no-store".to_owned()),
                    date: None,
                    age: None,
                    content_type: Some("application/vnd.npm.install-v1+json".to_owned()),
                    body: Box::new(Cursor::new(Vec::new())),
                }),
                "https://registry.npmjs.org/giant/bad-tag" => Ok(RemoteResponse {
                    status: 404,
                    location: None,
                    declared_length: Some(0),
                    etag: None,
                    last_modified: None,
                    cache_control: Some("no-store".to_owned()),
                    date: None,
                    age: None,
                    content_type: Some("application/json".to_owned()),
                    body: Box::new(Cursor::new(Vec::new())),
                }),
                "https://registry.npmjs.org/giant/16.5.1" => {
                    ok("application/json", self.giant_meta.clone())
                }
                "https://registry.npmjs.org/giant/-/giant-16.5.1.tgz" => {
                    ok("application/octet-stream", self.giant_tgz.clone())
                }
                _ => panic!("unexpected URL: {url}"),
            }
        }
    }

    let transport = Arc::new(ImmediateOversizeTransport {
        requests: Mutex::new(Vec::new()),
        giant_meta,
        giant_tgz,
    });
    let client =
        RemoteClient::with_transport(RemoteOptions::new().without_cache(), transport.clone());
    let registry = vaeljs_npm::RemoteNpmRegistry::with_client("https://registry.npmjs.org", client);

    let cas_dir = tempfile::tempdir().unwrap();
    let resolver = NpmGraphResolver::new(&registry, CasStore::new(cas_dir.path()));
    let giant = PackageName::parse("giant").unwrap();
    let graph = resolver
        .resolve_requests(&[
            // 1. Optional semver range: hits /giant, fails with SizeExceeded, omitted.
            vaeljs_npm::NpmRootRequest {
                name: giant.clone(),
                constraint: vaeljs_npm::VersionConstraint::parse("^1.0.0").unwrap(),
                optional: true,
            },
            // 2. Optional bad dist-tag: MUST NOT re-request /giant; tries /giant/bad-tag and fails/omits.
            vaeljs_npm::NpmRootRequest {
                name: giant.clone(),
                constraint: vaeljs_npm::VersionConstraint::parse("bad-tag").unwrap(),
                optional: true,
            },
            // 3. Required exact version: MUST NOT re-request /giant; resolves directly via /giant/16.5.1.
            vaeljs_npm::NpmRootRequest {
                name: giant.clone(),
                constraint: vaeljs_npm::VersionConstraint::parse("16.5.1").unwrap(),
                optional: false,
            },
        ])
        .expect("required exact version must succeed after optional oversize/fallback omissions");

    assert!(graph.root_instance_id(&giant, "16.5.1").is_some());
    assert!(graph.root_instance_id(&giant, "^1.0.0").is_none());
    assert!(graph.root_instance_id(&giant, "bad-tag").is_none());

    let reqs = transport.requests.lock().unwrap();
    let full_count = reqs
        .iter()
        .filter(|u| u.as_str() == "https://registry.npmjs.org/giant")
        .count();
    assert_eq!(
        full_count, 1,
        "full /giant endpoint must only be attempted once even when first attempt fails optional range; reqs={reqs:?}"
    );
}

#[test]
fn package_json_cas_prechecks_size_caches_verified_reads_and_enforces_discovery_budget() {
    use vaeljs_npm::{
        CjsDiscoveryBudget, ExportsError, ExportsResolver, MAX_PACKAGE_JSON_BYTES, PackageTree,
        TreeFileEntry,
    };

    // Part 1: Oversized `sub/package.json` entry rejected BEFORE touching CAS bytes.
    let cas_dir = tempfile::tempdir().unwrap();
    let cas = CasStore::new(cas_dir.path());
    let mut tree_files = BTreeMap::new();
    tree_files.insert(
        "sub/package.json".to_owned(),
        TreeFileEntry {
            sha256: "a".repeat(64),
            size: (MAX_PACKAGE_JSON_BYTES + 1) as u64,
        },
    );
    tree_files.insert(
        "sub/index.js".to_owned(),
        TreeFileEntry {
            sha256: "b".repeat(64),
            size: 10,
        },
    );
    let oversized_tree = PackageTree {
        version: 1,
        integrity: "sha512-dummy".to_owned(),
        files: tree_files,
        skipped_native: Vec::new(),
        has_binding_gyp: false,
        tree_sha256: String::new(),
    };
    let reads_before = cas.verified_read_count();
    let err = ExportsResolver::nearest_package_type(&oversized_tree, &cas, "pkg", "sub/index.js")
        .expect_err("oversized package.json entry must fail before CAS read");
    assert!(
        matches!(err, ExportsError::InvalidConfig { .. }),
        "expected InvalidConfig for oversized package.json, got {err:?}"
    );
    assert_eq!(
        cas.verified_read_count(),
        reads_before,
        "oversized package.json must be rejected BEFORE calling CAS read"
    );

    // Part 2: Verified `package.json` caching across repeated alias probes + 4 MiB discovery budget.
    let pad_bytes = 900 * 1024;
    let make_padded_pkg = |label: &str| -> String {
        let pad = label.repeat(pad_bytes / label.len());
        format!(r#"{{"name":"{label}","main":"./mod.js","_pad":"{pad}"}}"#)
    };
    let mut reg = MockRegistry::new();
    let d1_json = make_padded_pkg("d1");
    let d2_json = make_padded_pkg("d2");
    let d3_json = make_padded_pkg("d3");
    let d4_json = make_padded_pkg("d4");
    let d5_json = make_padded_pkg("d5");
    reg.publish_simple(
        "big-meta",
        "1.0.0",
        true,
        r#"{"name":"big-meta","version":"1.0.0","exports":{"./index.js":"./index.js"}}"#,
        &[
            ("index.js", "module.exports = 1;\n"),
            ("d1/package.json", &d1_json),
            ("d1/mod.js", "exports.d = 1;\n"),
            ("d1/nested/entry.js", "exports.n = 1;\n"),
            ("d2/package.json", &d2_json),
            ("d2/mod.js", "exports.d = 2;\n"),
            ("d3/package.json", &d3_json),
            ("d3/mod.js", "exports.d = 3;\n"),
            ("d4/package.json", &d4_json),
            ("d4/mod.js", "exports.d = 4;\n"),
            ("d5/package.json", &d5_json),
            ("d5/mod.js", "exports.d = 5;\n"),
        ],
    );

    let graph_cas_dir = tempfile::tempdir().unwrap();
    let graph_cas = CasStore::new(graph_cas_dir.path());
    let resolver = NpmGraphResolver::new(&reg, graph_cas.clone());
    let graph = resolver
        .resolve_specifiers(&[NpmSpecifier::parse("npm:big-meta@1.0.0/index.js").unwrap()])
        .unwrap();
    let parent_url = graph
        .resolve_root_specifier_with_cjs(
            &NpmSpecifier::parse("npm:big-meta@1.0.0/index.js").unwrap(),
            true,
        )
        .unwrap();

    let budget = CjsDiscoveryBudget::default();
    let reads_before_d1 = graph_cas.verified_read_count();
    let target_d1 = graph
        .resolve_cjs_specifier_with_budget(&parent_url, "./d1", |_| false, &budget)
        .expect("./d1 resolves within budget");
    assert!(matches!(target_d1, vaeljs_npm::NpmCjsTarget::File(_)));
    let reads_after_d1 = graph_cas.verified_read_count();
    let used_after_d1 = budget.used_bytes();
    assert!(
        used_after_d1 >= d1_json.len(),
        "budget must charge d1/package.json"
    );
    assert_eq!(
        reads_after_d1,
        reads_before_d1 + 1,
        "first ./d1 probe reads d1/package.json once from CAS"
    );

    // Repeated alias probes mentioning d1/ must hit the graph's verified PackageMetaCache
    // without re-reading d1/package.json from CAS or re-charging the discovery budget.
    for spec in [
        "./d1",
        "./d1/",
        "./d1/mod",
        "./d1/mod.js",
        "./d1/nested/entry",
        "./d1/nested/entry.js",
        "./d1",
        "./d1/",
        "./d1/mod",
        "./d1/nested/entry",
    ] {
        let resolved = graph
            .resolve_cjs_specifier_with_budget(&parent_url, spec, |_| false, &budget)
            .unwrap_or_else(|e| panic!("repeated probe {spec} failed: {e:?}"));
        assert!(matches!(resolved, vaeljs_npm::NpmCjsTarget::File(_)));
    }
    assert_eq!(
        graph_cas.verified_read_count(),
        reads_after_d1,
        "repeated alias probes must not trigger extra CAS reads"
    );
    assert_eq!(
        budget.used_bytes(),
        used_after_d1,
        "cache hits must not debit discovery budget again"
    );

    // Distinct ~900 KiB manifests d2..d4 fit within 4 MiB (~3.6 MiB total); d5 (~4.5 MiB) exceeds budget.
    for spec in ["./d2", "./d3", "./d4"] {
        let resolved = graph
            .resolve_cjs_specifier_with_budget(&parent_url, spec, |_| false, &budget)
            .unwrap_or_else(|e| panic!("{spec} must fit within 4 MiB budget: {e:?}"));
        assert!(matches!(resolved, vaeljs_npm::NpmCjsTarget::File(_)));
    }
    let reads_before_d5 = graph_cas.verified_read_count();
    let err = graph
        .resolve_cjs_specifier_with_budget(&parent_url, "./d5", |_| false, &budget)
        .expect_err("./d5 exceeds 4 MiB CjsDiscoveryBudget and must fail");
    assert!(
        matches!(
            err,
            ResolverError::Exports(ExportsError::InvalidConfig { ref reason, .. })
                if reason.contains("budget")
        ),
        "expected Exports(InvalidConfig) on metadata budget exhaustion, got {err:?}"
    );
    assert_eq!(
        graph_cas.verified_read_count(),
        reads_before_d5,
        "budget exhaustion must reject BEFORE reading d5/package.json from CAS"
    );
}

#[test]
fn source_scc_cycle_breaking_orders_optional_peer_providers_before_consumers() {
    // 1. Sibling children in `topo_order_children`: `aaa-consumer` sorts alphabetically BEFORE
    // providers `bbb-prov-a` and `ccc-prov-b`, so a naive index-based cycle breaker would emit
    // `aaa-consumer` before its provider `bbb-prov-a` exists. Source-SCC cycle breaking must
    // isolate `{bbb-prov-a, ccc-prov-b}` as a source SCC and emit providers before `aaa-consumer`:
    //   1a) without outer `bbb-prov-a` (must resolve, not fail!)
    //   1b) with outer `bbb-prov-a@1.0.0` (`aaa-consumer` must bind sibling `bbb-prov-a@2.0.0`)
    //   1c) asymmetric required/optional cycle: `bbb-prov-a` requires `ccc-prov-b`, `ccc-prov-b` optional-peers `bbb-prov-a`
    let mut reg = MockRegistry::new();
    reg.publish_simple(
        "outer-parent",
        "1.0.0",
        true,
        r#"{"name":"outer-parent","version":"1.0.0","exports":"./index.js","dependencies":{"bbb-prov-a":"1.0.0","host":"1.0.0"}}"#,
        &[("index.js", "exports.outer = 1;\n")],
    );
    reg.publish_simple(
        "host",
        "1.0.0",
        true,
        r#"{"name":"host","version":"1.0.0","exports":"./index.js","dependencies":{"aaa-consumer":"1.0.0","bbb-prov-a":"2.0.0","ccc-prov-b":"2.0.0"}}"#,
        &[("index.js", "exports.host = 1;\n")],
    );
    reg.publish_simple(
        "aaa-consumer",
        "1.0.0",
        true,
        r#"{"name":"aaa-consumer","version":"1.0.0","exports":"./index.js","peerDependencies":{"bbb-prov-a":"^2.0.0"}}"#,
        &[("index.js", "exports.c = 1;\n")],
    );
    reg.publish_simple(
        "bbb-prov-a",
        "1.0.0",
        false,
        r#"{"name":"bbb-prov-a","version":"1.0.0","exports":"./index.js"}"#,
        &[("index.js", "exports.a = '1.0.0';\n")],
    );
    reg.publish_simple(
        "bbb-prov-a",
        "2.0.0",
        true,
        r#"{"name":"bbb-prov-a","version":"2.0.0","exports":"./index.js","peerDependencies":{"ccc-prov-b":"2.0.0"},"peerDependenciesMeta":{"ccc-prov-b":{"optional":true}}}"#,
        &[("index.js", "exports.a = '2.0.0';\n")],
    );
    reg.publish_simple(
        "ccc-prov-b",
        "2.0.0",
        true,
        r#"{"name":"ccc-prov-b","version":"2.0.0","exports":"./index.js","peerDependencies":{"bbb-prov-a":"2.0.0"},"peerDependenciesMeta":{"bbb-prov-a":{"optional":true}}}"#,
        &[("index.js", "exports.b = '2.0.0';\n")],
    );

    let bbb_pkg = PackageName::parse("bbb-prov-a").unwrap();
    let ccc_pkg = PackageName::parse("ccc-prov-b").unwrap();

    // 1a) Without outer provider: must succeed and bind aaa-consumer -> bbb-prov-a@2.0.0.
    let tmp_a = tempfile::tempdir().unwrap();
    let resolver_a = NpmGraphResolver::new(&reg, CasStore::new(tmp_a.path()));
    let graph_a = resolver_a
        .resolve_specifiers(&[NpmSpecifier::parse("npm:host@1.0.0").unwrap()])
        .expect(
            "consumer + optional-peer provider cycle must resolve cleanly without outer provider",
        );
    let consumer_a = graph_a
        .instances()
        .values()
        .find(|n| n.name.as_str() == "aaa-consumer")
        .unwrap();
    let consumer_a_bbb = consumer_a.peer_dependencies[&bbb_pkg]
        .as_deref()
        .expect("aaa-consumer must bind bbb-prov-a@2.0.0");
    assert_eq!(graph_a.instances()[consumer_a_bbb].version, "2.0.0");
    let bbb_a = &graph_a.instances()[consumer_a_bbb];
    let ccc_a = graph_a
        .instances()
        .values()
        .find(|n| n.name.as_str() == "ccc-prov-b")
        .unwrap();
    assert!(
        bbb_a.peer_dependencies[&ccc_pkg].is_some() || ccc_a.peer_dependencies[&bbb_pkg].is_some(),
        "second provider emitted in the optional-peer source SCC must bind its sibling"
    );

    // 1b) With outer bbb-prov-a@1.0.0: host's consumer MUST bind sibling bbb-prov-a@2.0.0, NOT outer 1.0.0.
    let tmp_b = tempfile::tempdir().unwrap();
    let resolver_b = NpmGraphResolver::new(&reg, CasStore::new(tmp_b.path()));
    let graph_b = resolver_b
        .resolve_specifiers(&[NpmSpecifier::parse("npm:outer-parent@1.0.0").unwrap()])
        .expect(
            "consumer with outer 1.0.0 and sibling 2.0.0 optional-cycle must bind sibling 2.0.0",
        );
    let consumer_b = graph_b
        .instances()
        .values()
        .find(|n| n.name.as_str() == "aaa-consumer")
        .unwrap();
    let consumer_b_bbb = consumer_b.peer_dependencies[&bbb_pkg]
        .as_deref()
        .expect("aaa-consumer must bind sibling bbb-prov-a@2.0.0");
    assert_eq!(
        graph_b.instances()[consumer_b_bbb].version,
        "2.0.0",
        "aaa-consumer must receive sibling bbb-prov-a@2.0.0 rather than leaking outer 1.0.0"
    );

    // 1c) Asymmetric required/optional cycle in source SCC + root-level deferral ordering.
    let mut asym_reg = MockRegistry::new();
    asym_reg.publish_simple(
        "host",
        "1.0.0",
        true,
        r#"{"name":"host","version":"1.0.0","exports":"./index.js","dependencies":{"aaa-consumer":"1.0.0","bbb-prov-a":"1.0.0","ccc-prov-b":"1.0.0"}}"#,
        &[("index.js", "exports.h = 1;\n")],
    );
    asym_reg.publish_simple(
        "aaa-consumer",
        "1.0.0",
        true,
        r#"{"name":"aaa-consumer","version":"1.0.0","exports":"./index.js","peerDependencies":{"bbb-prov-a":"1.0.0"}}"#,
        &[("index.js", "exports.c = 1;\n")],
    );
    asym_reg.publish_simple(
        "bbb-prov-a",
        "1.0.0",
        true,
        r#"{"name":"bbb-prov-a","version":"1.0.0","exports":"./index.js","peerDependencies":{"ccc-prov-b":"1.0.0"}}"#,
        &[("index.js", "exports.a = 1;\n")],
    );
    asym_reg.publish_simple(
        "ccc-prov-b",
        "1.0.0",
        true,
        r#"{"name":"ccc-prov-b","version":"1.0.0","exports":"./index.js","peerDependencies":{"bbb-prov-a":"1.0.0"},"peerDependenciesMeta":{"bbb-prov-a":{"optional":true}}}"#,
        &[("index.js", "exports.b = 1;\n")],
    );

    let tmp_c = tempfile::tempdir().unwrap();
    let resolver_c = NpmGraphResolver::new(&asym_reg, CasStore::new(tmp_c.path()));
    let graph_c = resolver_c
        .resolve_specifiers(&[NpmSpecifier::parse("npm:host@1.0.0").unwrap()])
        .expect("optional-edge-first breaking inside source SCC must satisfy required bbb-prov-a -> ccc-prov-b");
    let consumer_c = graph_c
        .instances()
        .values()
        .find(|n| n.name.as_str() == "aaa-consumer")
        .unwrap();
    let bbb_c_id = consumer_c.peer_dependencies[&bbb_pkg].as_deref().unwrap();
    assert!(
        graph_c.instances()[bbb_c_id].peer_dependencies[&ccc_pkg].is_some(),
        "bbb-prov-a's required peer ccc-prov-b must be bound after breaking ccc -> bbb optional edge"
    );

    // Root-level deferral: root[0]=aaa-consumer (requires bbb-prov-a), root[1]=bbb-prov-a (optional ccc-prov-b),
    // root[2]=ccc-prov-b (optional bbb-prov-a). Must resolve cleanly!
    let tmp_r = tempfile::tempdir().unwrap();
    let resolver_r = NpmGraphResolver::new(&reg, CasStore::new(tmp_r.path()));
    let graph_r = resolver_r
        .resolve_specifiers(&[
            NpmSpecifier::parse("npm:aaa-consumer@1.0.0").unwrap(),
            NpmSpecifier::parse("npm:bbb-prov-a@2.0.0").unwrap(),
            NpmSpecifier::parse("npm:ccc-prov-b@2.0.0").unwrap(),
        ])
        .expect("root-level consumer + optional-peer provider cycle must resolve cleanly");
    let root_c_id = graph_r
        .root_instance_id(&PackageName::parse("aaa-consumer").unwrap(), "1.0.0")
        .unwrap();
    let root_c_bbb = graph_r.instances()[root_c_id].peer_dependencies[&bbb_pkg]
        .as_deref()
        .unwrap();
    assert_eq!(graph_r.instances()[root_c_bbb].version, "2.0.0");
}

#[test]
fn graph_limit_exceeded_is_distinct_from_work_budget_and_handles_deep_deferred_roots() {
    let mut reg = MockRegistry::new();
    // 30-node reverse-ordered peer-deferred root chain + transitive `compute_contexts` propagation.
    let count = 30usize;
    for i in 0..count {
        let name = format!("chain-{i:02}");
        let pkg_json = if i + 1 < count {
            let next = format!("chain-{:02}", i + 1);
            format!(
                r#"{{"name":"{name}","version":"1.0.0","exports":"./index.js","peerDependencies":{{"{next}":"1.0.0"}}}}"#
            )
        } else {
            format!(r#"{{"name":"{name}","version":"1.0.0","exports":"./index.js"}}"#)
        };
        reg.publish_simple(
            &name,
            "1.0.0",
            true,
            &pkg_json,
            &[("index.js", "exports.v = 1;\n")],
        );
    }
    let specs: Vec<NpmSpecifier> = (0..count)
        .map(|i| NpmSpecifier::parse(&format!("npm:chain-{i:02}@1.0.0")).unwrap())
        .collect();

    let tmp_ok = tempfile::tempdir().unwrap();
    let resolver_ok = NpmGraphResolver::new(&reg, CasStore::new(tmp_ok.path()));
    let graph = resolver_ok
        .resolve_specifiers(&specs)
        .expect("30-root reverse-ordered peer chain must resolve iteratively within work budget");
    assert_eq!(graph.instances().len(), count);

    // Tight max_graph_packages = 2 on a 3-package chain triggers GraphLimitExceeded { limit: 2 },
    // distinct from WorkBudgetExceeded.
    reg.publish_simple(
        "lim-a",
        "1.0.0",
        true,
        r#"{"name":"lim-a","version":"1.0.0","exports":"./index.js","dependencies":{"lim-b":"1.0.0"}}"#,
        &[("index.js", "exports.a = 1;\n")],
    );
    reg.publish_simple(
        "lim-b",
        "1.0.0",
        true,
        r#"{"name":"lim-b","version":"1.0.0","exports":"./index.js","dependencies":{"lim-c":"1.0.0"}}"#,
        &[("index.js", "exports.b = 1;\n")],
    );
    reg.publish_simple(
        "lim-c",
        "1.0.0",
        true,
        r#"{"name":"lim-c","version":"1.0.0","exports":"./index.js"}"#,
        &[("index.js", "exports.c = 1;\n")],
    );
    let limits = NpmLimits {
        max_graph_packages: 2,
        ..NpmLimits::default()
    };
    let tmp_lim = tempfile::tempdir().unwrap();
    let resolver_lim =
        NpmGraphResolver::new(&reg, CasStore::new(tmp_lim.path())).with_limits(limits);
    let err = resolver_lim
        .resolve_specifiers(&[NpmSpecifier::parse("npm:lim-a@1.0.0").unwrap()])
        .expect_err("3-or-more distinct instances must trigger GraphLimitExceeded { limit: 2 }");
    assert!(
        matches!(err, ResolverError::GraphLimitExceeded { limit: 2 }),
        "expected GraphLimitExceeded {{ limit: 2 }}, got {err:?}"
    );
    let work_err = ResolverError::WorkBudgetExceeded { limit: 32 };
    assert_ne!(work_err.to_string(), err.to_string());
}

#[test]
fn read_resolved_file_bytes_performs_single_cas_read_without_manifest_reread_and_rejects_tamper() {
    use vaeljs_module_policy::NpmLoadKind;
    use vaeljs_npm::{CjsDiscoveryBudget, NpmCjsTarget};

    let mut reg = MockRegistry::new();
    reg.publish_simple(
        "target-pkg",
        "1.0.0",
        true,
        r#"{"name":"target-pkg","version":"1.0.0","main":"index.js"}"#,
        &[
            ("index.js", "exports.ok = 1;\n"),
            (
                "sub/package.json",
                r#"{"name":"target-sub","type":"commonjs"}"#,
            ),
            ("sub/mod.js", "exports.x = 42;\n"),
        ],
    );

    let publish_sat = |reg: &mut MockRegistry, pkg: &str, count: usize| {
        let root_manifest = format!(r#"{{"name":"{pkg}","version":"1.0.0","main":"p0/index.js"}}"#);
        let mut entries = vec![
            TarEntrySpec::dir("package/"),
            TarEntrySpec::file("package/package.json", root_manifest.into_bytes()),
        ];
        for i in 0..count {
            let sub_pkg = format!(r#"{{"name":"{pkg}-sub-{i}","type":"commonjs"}}"#);
            entries.push(TarEntrySpec::file(
                format!("package/p{i}/package.json"),
                sub_pkg.into_bytes(),
            ));
            entries.push(TarEntrySpec::file(
                format!("package/p{i}/index.js"),
                b"exports.v = 1;\n".to_vec(),
            ));
        }
        let (tgz, sri) = build_tgz(&entries);
        reg.publish(
            pkg,
            "1.0.0",
            &[("latest", "1.0.0")],
            MockPackageVersion {
                version: "1.0.0".to_owned(),
                tgz,
                integrity: Some(sri),
                dependencies: BTreeMap::new(),
                optional_dependencies: BTreeMap::new(),
                peer_dependencies: BTreeMap::new(),
                peer_dependencies_meta: BTreeMap::new(),
                os: None,
                cpu: None,
                libc: None,
            },
        );
    };
    publish_sat(&mut reg, "sat-a", 2100);
    publish_sat(&mut reg, "sat-b", 2100);

    let tmp = tempfile::tempdir().unwrap();
    let graph = NpmGraphResolver::new(&reg, CasStore::new(tmp.path()))
        .resolve_specifiers(&[
            NpmSpecifier::parse("npm:target-pkg@1.0.0").unwrap(),
            NpmSpecifier::parse("npm:sat-a@1.0.0").unwrap(),
            NpmSpecifier::parse("npm:sat-b@1.0.0").unwrap(),
        ])
        .expect("resolve graph");

    // Saturate PackageMetaCache (>4,096 distinct package.json SHA-256 blobs)
    // BEFORE resolving target-pkg so target-pkg/sub/package.json stays uncached.
    for pkg in ["sat-a", "sat-b"] {
        for i in 0..2100 {
            let sat_spec = NpmSpecifier::parse(&format!("npm:{pkg}@1.0.0/p{i}/index.js")).unwrap();
            graph
                .resolve_root_specifier_with_cjs(&sat_spec, true)
                .expect("saturate meta cache");
        }
    }

    let parent_url = graph
        .resolve_root_specifier_with_cjs(
            &NpmSpecifier::parse("npm:target-pkg@1.0.0").unwrap(),
            true,
        )
        .unwrap();
    let budget = CjsDiscoveryBudget::default();
    let NpmCjsTarget::File(file) = graph
        .resolve_cjs_specifier_with_budget(&parent_url, "./sub/mod.js", |_| false, &budget)
        .unwrap()
    else {
        panic!("expected CJS file target");
    };
    assert_eq!(file.load_kind, NpmLoadKind::CommonJs);
    assert!(
        budget.used_bytes() > 0,
        "target-pkg/sub/package.json must miss saturated cache and charge discovery budget"
    );

    let before = graph.cas().verified_read_count();
    let bytes = graph
        .read_resolved_file_bytes(&file, 1024)
        .expect("read resolved file bytes");
    let after = graph.cas().verified_read_count();
    assert_eq!(bytes, b"exports.x = 42;\n");
    assert_eq!(
        after - before,
        1,
        "read_resolved_file_bytes must perform exactly 1 verified CAS read without manifest rereads"
    );

    // Enforce caller max_bytes bound cleanly.
    let err = graph
        .read_resolved_file_bytes(&file, 4)
        .expect_err("byte bound must reject larger files");
    assert!(err.to_string().contains("byte limit") || err.to_string().contains("4"));

    // Forged / mismatched NpmResolvedFile metadata must be rejected.
    let mut forged = file.clone();
    forged.sha256 = "0".repeat(64);
    assert!(graph.read_resolved_file_bytes(&forged, 1024).is_err());

    let mut wrong_size = file.clone();
    wrong_size.size += 1;
    assert!(graph.read_resolved_file_bytes(&wrong_size, 1024).is_err());

    let mut wrong_url = file;
    wrong_url.url = graph
        .resolve_root_specifier_with_cjs(
            &NpmSpecifier::parse("npm:sat-a@1.0.0/p0/index.js").unwrap(),
            true,
        )
        .unwrap();
    assert!(graph.read_resolved_file_bytes(&wrong_url, 1024).is_err());
}

#[test]
fn unknown_provenance_registry_preserves_multi_constraint_resolution() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct UnknownProvenanceReg<'a> {
        inner: &'a MockRegistry,
        multi_fetches: AtomicUsize,
    }

    impl NpmRegistry for UnknownProvenanceReg<'_> {
        fn registry_origin(&self) -> &str {
            self.inner.registry_origin()
        }

        fn fetch_packument(&self, package_name: &PackageName) -> Result<Packument, ResolverError> {
            self.inner.fetch_packument(package_name)
        }

        fn fetch_packument_for_constraint(
            &self,
            package_name: &PackageName,
            constraint: &vaeljs_npm::VersionConstraint,
        ) -> Result<Packument, ResolverError> {
            let mut p = self.inner.fetch_packument(package_name)?;
            if package_name.as_str() == "multi" {
                self.multi_fetches.fetch_add(1, Ordering::Relaxed);
                // Filter to a constraint-scoped subset while relying on the
                // default `Unknown` provenance: if `Unknown` were ever promoted
                // to `Full`, the second distinct constraint `^2.0.0` would fail
                // instead of refetching.
                let c1 = vaeljs_npm::VersionConstraint::parse("^1.0.0").unwrap();
                let c2 = vaeljs_npm::VersionConstraint::parse("^2.0.0").unwrap();
                if constraint == &c1 {
                    p.versions.retain(|k, _| k.starts_with("1."));
                } else if constraint == &c2 {
                    p.versions.retain(|k, _| k.starts_with("2."));
                }
            }
            Ok(p)
        }

        fn fetch_tarball(
            &self,
            tarball_url: &str,
            integrity: &str,
        ) -> Result<Vec<u8>, ResolverError> {
            self.inner.fetch_tarball(tarball_url, integrity)
        }
    }

    let mut inner = MockRegistry::new();
    inner.publish_simple(
        "multi",
        "1.2.0",
        false,
        r#"{"name":"multi","version":"1.2.0","exports":"./index.js"}"#,
        &[("index.js", "export const v = '1.2.0';\n")],
    );
    inner.publish_simple(
        "multi",
        "2.1.0",
        true,
        r#"{"name":"multi","version":"2.1.0","exports":"./index.js"}"#,
        &[("index.js", "export const v = '2.1.0';\n")],
    );
    inner.publish_simple(
        "host-a",
        "1.0.0",
        true,
        r#"{"name":"host-a","version":"1.0.0","exports":"./index.js","dependencies":{"multi":"^1.0.0"}}"#,
        &[("index.js", "export const a = 1;\n")],
    );
    inner.publish_simple(
        "host-b",
        "1.0.0",
        true,
        r#"{"name":"host-b","version":"1.0.0","exports":"./index.js","dependencies":{"multi":"^2.0.0"}}"#,
        &[("index.js", "export const b = 2;\n")],
    );
    inner.publish_simple(
        "host-c",
        "1.0.0",
        true,
        r#"{"name":"host-c","version":"1.0.0","exports":"./index.js","dependencies":{"multi":"^1.0.0"}}"#,
        &[("index.js", "export const c = 3;\n")],
    );

    let reg = UnknownProvenanceReg {
        inner: &inner,
        multi_fetches: AtomicUsize::new(0),
    };
    let tmp = tempfile::tempdir().unwrap();
    let graph = NpmGraphResolver::new(&reg, CasStore::new(tmp.path()))
        .resolve_specifiers(&[
            NpmSpecifier::parse("npm:host-a@1.0.0").unwrap(),
            NpmSpecifier::parse("npm:host-b@1.0.0").unwrap(),
            NpmSpecifier::parse("npm:host-c@1.0.0").unwrap(),
        ])
        .expect("Unknown provenance multi-constraint graph must resolve cleanly");

    let ha = graph
        .root_instance_id(&PackageName::parse("host-a").unwrap(), "1.0.0")
        .unwrap();
    let hb = graph
        .root_instance_id(&PackageName::parse("host-b").unwrap(), "1.0.0")
        .unwrap();
    let hc = graph
        .root_instance_id(&PackageName::parse("host-c").unwrap(), "1.0.0")
        .unwrap();
    let multi_pkg = PackageName::parse("multi").unwrap();
    let dep_a = &graph.instances()[ha].dependencies[&multi_pkg];
    let dep_b = &graph.instances()[hb].dependencies[&multi_pkg];
    let dep_c = &graph.instances()[hc].dependencies[&multi_pkg];
    assert_eq!(graph.instances()[dep_a].version, "1.2.0");
    assert_eq!(graph.instances()[dep_b].version, "2.1.0");
    assert_eq!(graph.instances()[dep_c].version, "1.2.0");
    assert_eq!(
        reg.multi_fetches.load(Ordering::Relaxed),
        2,
        "Unknown provenance must fetch once per distinct constraint (`^1.0.0` cached, `^2.0.0` refetched)"
    );
}

#[test]
fn auto_install_peers_binds_shared_singleton_excludes_roots_and_round_trips_lockfile() {
    use vaeljs_npm::{
        DEFAULT_REGISTRY_ORIGIN, Lockfile, NpmRootRequest, VersionConstraint,
        resolve_requests_with_lockfile,
    };

    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();
    reg.publish_simple(
        "auto-host",
        "1.5.0",
        true,
        r#"{"name":"auto-host","version":"1.5.0","type":"module","main":"index.js"}"#,
        &[("index.js", "export const host = true;\n")],
    );
    for consumer in ["auto-consumer-a", "auto-consumer-b"] {
        reg.publish_simple(
            consumer,
            "1.0.0",
            true,
            &format!(
                r#"{{"name":"{consumer}","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{{"auto-host":"^1.0.0"}}}}"#
            ),
            &[("index.js", "import 'auto-host'; export const ok = true;\n")],
        );
    }
    let specs = [
        NpmSpecifier::parse("npm:auto-consumer-a@1.0.0").unwrap(),
        NpmSpecifier::parse("npm:auto-consumer-b@1.0.0").unwrap(),
    ];

    // Default: the missing peer is auto-installed once as a shared
    // singleton, bound into both consumers, and kept out of `roots`.
    let graph = NpmGraphResolver::new(&reg, cas.clone())
        .resolve_specifiers(&specs)
        .expect("default resolver auto-installs the missing required peer");
    let host = PackageName::parse("auto-host").unwrap();
    assert!(
        graph
            .roots()
            .keys()
            .all(|(name, _)| name.as_str() != "auto-host"),
        "auto-installed peer must not be a root: {:?}",
        graph.roots()
    );
    let host_instances: Vec<_> = graph
        .instances()
        .values()
        .filter(|pkg| pkg.name == host)
        .collect();
    assert_eq!(host_instances.len(), 1, "siblings share one peer singleton");
    assert_eq!(host_instances[0].version, "1.5.0");
    let host_id = host_instances[0].instance_id.clone();
    for consumer in ["auto-consumer-a", "auto-consumer-b"] {
        let pkg = graph
            .instances()
            .values()
            .find(|pkg| pkg.name.as_str() == consumer)
            .unwrap();
        assert_eq!(
            pkg.peer_dependencies.get(&host),
            Some(&Some(host_id.clone())),
            "{consumer} must bind the auto-installed peer"
        );
    }

    // `--no-peer` (`auto_install_peers(false)`) restores the strict error.
    let err = NpmGraphResolver::new(&reg, cas.clone())
        .with_auto_install_peers(false)
        .resolve_specifiers(&specs)
        .expect_err("strict mode must fail on the missing peer");
    assert!(
        matches!(err, ResolverError::MissingPeerDependency { ref peer, .. } if peer == "auto-host"),
        "{err:?}"
    );

    // The recorded lockfile pins the auto-installed peer through the
    // consumers' dependency edges, so an offline frozen reload succeeds
    // from the pinned instances without selecting a new version.
    let mut lockfile = Lockfile::new();
    lockfile.record_graph(&graph);
    assert!(
        lockfile.packages.contains_key("auto-host@1.5.0"),
        "auto-installed peer must be pinned: {:?}",
        lockfile.packages.keys().collect::<Vec<_>>()
    );
    let mut parsed = Lockfile::parse(&lockfile.to_json_pretty().unwrap()).unwrap();
    let requests = ["auto-consumer-a", "auto-consumer-b"]
        .iter()
        .map(|name| NpmRootRequest {
            name: PackageName::parse(name).unwrap(),
            constraint: VersionConstraint::parse("1.0.0").unwrap(),
            optional: false,
        })
        .collect::<Vec<_>>();
    let (reloaded, _) = resolve_requests_with_lockfile(
        &requests,
        &mut parsed,
        &cas,
        Some(&reg),
        DEFAULT_REGISTRY_ORIGIN,
        true,
        true,
        NpmLimits::default(),
        &TargetPlatform::current(),
    )
    .expect("frozen offline reload must succeed from pinned auto-peer instances");
    assert!(
        reloaded
            .instances()
            .values()
            .any(|pkg| pkg.name == host && pkg.version == "1.5.0"),
        "reloaded graph must contain the pinned auto-installed peer"
    );
}

#[test]
fn auto_install_peers_never_installs_optional_and_supports_alias_peers() {
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();
    reg.publish_simple(
        "alias-host",
        "1.2.0",
        true,
        r#"{"name":"alias-host","version":"1.2.0","type":"module","main":"index.js"}"#,
        &[("index.js", "export const host = true;\n")],
    );
    reg.publish_simple(
        "optional-ghost",
        "9.9.9",
        true,
        r#"{"name":"optional-ghost","version":"9.9.9","type":"module","main":"index.js"}"#,
        &[("index.js", "export const ghost = true;\n")],
    );
    reg.publish_simple(
        "alias-consumer",
        "1.0.0",
        true,
        r#"{"name":"alias-consumer","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"host-alias":"npm:alias-host@^1.0.0","optional-ghost":"*"},"peerDependenciesMeta":{"optional-ghost":{"optional":true}}}"#,
        &[("index.js", "export const ok = true;\n")],
    );

    let graph = NpmGraphResolver::new(&reg, cas)
        .resolve_specifiers(&[NpmSpecifier::parse("npm:alias-consumer@1.0.0").unwrap()])
        .expect("alias peer auto-installs and optional peer is omitted");
    let consumer = graph
        .instances()
        .values()
        .find(|pkg| pkg.name.as_str() == "alias-consumer")
        .unwrap();
    let bound = consumer
        .peer_dependencies
        .get(&PackageName::parse("host-alias").unwrap())
        .and_then(|value| value.as_deref());
    assert_eq!(bound, Some("alias-host@1.2.0~0"));
    assert_eq!(
        consumer
            .peer_dependencies
            .get(&PackageName::parse("optional-ghost").unwrap()),
        Some(&None),
        "optional peers are never auto-installed"
    );
    assert!(
        graph
            .instances()
            .values()
            .all(|pkg| pkg.name.as_str() != "optional-ghost"),
        "optional peer instance must not be fetched into the graph"
    );
    assert!(
        graph
            .roots()
            .keys()
            .all(|(name, _)| name.as_str() != "alias-host"),
        "auto-installed alias peer must not be a root"
    );
}

#[test]
fn auto_install_peers_handles_deep_chains_conflicts_and_mutual_cycles() {
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();
    // Deep peer chain: chain-0 -> chain-1 -> chain-2 (no peer).
    reg.publish_simple(
        "chain-2",
        "1.0.0",
        true,
        r#"{"name":"chain-2","version":"1.0.0","type":"module","main":"index.js"}"#,
        &[("index.js", "export const ok = true;\n")],
    );
    reg.publish_simple(
        "chain-1",
        "1.0.0",
        true,
        r#"{"name":"chain-1","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"chain-2":"1.0.0"}}"#,
        &[("index.js", "export const ok = true;\n")],
    );
    reg.publish_simple(
        "chain-0",
        "1.0.0",
        true,
        r#"{"name":"chain-0","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"chain-1":"1.0.0"}}"#,
        &[("index.js", "export const ok = true;\n")],
    );
    // Conflicting peer ranges on the same singleton name.
    for version in ["1.0.0", "2.0.0"] {
        reg.publish_simple(
            "conflict-host",
            version,
            version == "2.0.0",
            &format!(
                r#"{{"name":"conflict-host","version":"{version}","type":"module","main":"index.js"}}"#
            ),
            &[("index.js", "export const ok = true;\n")],
        );
    }
    reg.publish_simple(
        "conflict-a",
        "1.0.0",
        true,
        r#"{"name":"conflict-a","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"conflict-host":"^1.0.0"}}"#,
        &[("index.js", "export const ok = true;\n")],
    );
    reg.publish_simple(
        "conflict-b",
        "1.0.0",
        true,
        r#"{"name":"conflict-b","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"conflict-host":"^2.0.0"}}"#,
        &[("index.js", "export const ok = true;\n")],
    );
    // Mutual peer cycle: cycle-a needs cycle-b, cycle-b needs cycle-a.
    reg.publish_simple(
        "cycle-a",
        "1.0.0",
        true,
        r#"{"name":"cycle-a","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"cycle-b":"1.0.0"}}"#,
        &[("index.js", "export const ok = true;\n")],
    );
    reg.publish_simple(
        "cycle-b",
        "1.0.0",
        true,
        r#"{"name":"cycle-b","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"cycle-a":"1.0.0"}}"#,
        &[("index.js", "export const ok = true;\n")],
    );

    let resolver = || NpmGraphResolver::new(&reg, cas.clone());

    let graph = resolver()
        .resolve_specifiers(&[NpmSpecifier::parse("npm:chain-0@1.0.0").unwrap()])
        .expect("deep auto-peer chain resolves within budget");
    for name in ["chain-1", "chain-2"] {
        assert!(
            graph
                .instances()
                .values()
                .any(|pkg| pkg.name.as_str() == name),
            "{name} must be auto-installed"
        );
        assert!(
            graph.roots().keys().all(|(root, _)| root.as_str() != name),
            "{name} must not be a root"
        );
    }

    let err = resolver()
        .resolve_specifiers(&[
            NpmSpecifier::parse("npm:conflict-a@1.0.0").unwrap(),
            NpmSpecifier::parse("npm:conflict-b@1.0.0").unwrap(),
        ])
        .expect_err("conflicting auto-peer ranges must fail closed, not duplicate");
    assert!(
        matches!(err, ResolverError::PeerDependencyMismatch { ref peer, .. } if peer == "conflict-host"),
        "{err:?}"
    );

    // Mutual cycle: `cycle-a` (visiting root) auto-installs `cycle-b`,
    // whose peer `cycle-a` has no node yet. Resolution must fail
    // cleanly with a missing-peer error, never loop or re-synthesize.
    let err = resolver()
        .resolve_specifiers(&[NpmSpecifier::parse("npm:cycle-a@1.0.0").unwrap()])
        .expect_err("mutual peer cycle must fail cleanly");
    assert!(
        matches!(
            err,
            ResolverError::MissingPeerDependency {
                ref package,
                ref peer,
                ..
            } if package == "cycle-b" && peer == "cycle-a"
        ),
        "{err:?}"
    );
}

#[test]
fn auto_install_alias_peer_does_not_poison_real_sibling_peer() {
    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();
    reg.publish_simple(
        "bar",
        "1.2.0",
        true,
        r#"{"name":"bar","version":"1.2.0","type":"module","main":"index.js"}"#,
        &[("index.js", "export const bar = true;\n")],
    );
    reg.publish_simple(
        "foo",
        "2.3.0",
        true,
        r#"{"name":"foo","version":"2.3.0","type":"module","main":"index.js"}"#,
        &[("index.js", "export const foo = true;\n")],
    );
    // A binds the visible name `foo` to the real package `bar` via an
    // alias peer. B (a sibling root) peers on the real `foo` package.
    reg.publish_simple(
        "poison-a",
        "1.0.0",
        true,
        r#"{"name":"poison-a","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"foo":"npm:bar@^1.0.0"}}"#,
        &[("index.js", "export const ok = true;\n")],
    );
    reg.publish_simple(
        "poison-b",
        "1.0.0",
        true,
        r#"{"name":"poison-b","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"foo":"^2.0.0"}}"#,
        &[("index.js", "export const ok = true;\n")],
    );
    reg.publish_simple(
        "poison-b-opt",
        "1.0.0",
        true,
        r#"{"name":"poison-b-opt","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{"foo":"^2.0.0"},"peerDependenciesMeta":{"foo":{"optional":true}}}"#,
        &[("index.js", "export const ok = true;\n")],
    );

    let foo = PackageName::parse("foo").unwrap();
    // A resolves first and auto-installs `bar` under its alias. B (required
    // peer on the real `foo`) must then auto-install the real `foo@2`
    // instead of failing with `UnresolvedTarget` against A's alias
    // instance, and B-opt's optional peer on `foo` must bind that same
    // real instance instead of being silently dropped to `None`.
    let specs = [
        NpmSpecifier::parse("npm:poison-a@1.0.0").unwrap(),
        NpmSpecifier::parse("npm:poison-b@1.0.0").unwrap(),
        NpmSpecifier::parse("npm:poison-b-opt@1.0.0").unwrap(),
    ];
    let graph = NpmGraphResolver::new(&reg, cas)
        .resolve_specifiers(&specs)
        .expect("alias auto-peer must not poison real-foo siblings");
    let bound = |name: &str| {
        let pkg = graph
            .instances()
            .values()
            .find(|pkg| pkg.name.as_str() == name)
            .unwrap();
        pkg.peer_dependencies
            .get(&foo)
            .and_then(|value| value.as_deref())
            .map(str::to_owned)
    };
    assert_eq!(bound("poison-a").as_deref(), Some("bar@1.2.0~0"));
    assert_eq!(bound("poison-b").as_deref(), Some("foo@2.3.0~0"));
    assert_eq!(bound("poison-b-opt").as_deref(), Some("foo@2.3.0~0"));
    assert!(
        graph
            .roots()
            .keys()
            .all(|(name, _)| { matches!(name.as_str(), "poison-a" | "poison-b" | "poison-b-opt") }),
        "auto-installed peers must not be roots: {:?}",
        graph.roots()
    );
}

#[test]
fn auto_install_peer_chain_exceeding_graph_limit_fails_closed() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingRegistry {
        inner: MockRegistry,
        tarballs: AtomicUsize,
    }
    impl NpmRegistry for CountingRegistry {
        fn registry_origin(&self) -> &str {
            self.inner.registry_origin()
        }
        fn fetch_packument(&self, package_name: &PackageName) -> Result<Packument, ResolverError> {
            self.inner.fetch_packument(package_name)
        }
        fn fetch_tarball(
            &self,
            tarball_url: &str,
            integrity: &str,
        ) -> Result<Vec<u8>, ResolverError> {
            self.tarballs.fetch_add(1, Ordering::SeqCst);
            self.inner.fetch_tarball(tarball_url, integrity)
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let cas = CasStore::new(tmp.path());
    let mut reg = MockRegistry::new();
    for i in 0..8usize {
        let name = format!("limit-chain-{i}");
        let pkg_json = if i + 1 < 8 {
            format!(
                r#"{{"name":"{name}","version":"1.0.0","type":"module","main":"index.js","peerDependencies":{{"limit-chain-{}":"1.0.0"}}}}"#,
                i + 1
            )
        } else {
            format!(r#"{{"name":"{name}","version":"1.0.0","type":"module","main":"index.js"}}"#)
        };
        reg.publish_simple(
            &name,
            "1.0.0",
            true,
            &pkg_json,
            &[("index.js", "export const ok = true;\n")],
        );
    }
    let counting = CountingRegistry {
        inner: reg,
        tarballs: AtomicUsize::new(0),
    };
    let limits = NpmLimits {
        max_graph_packages: 3,
        ..NpmLimits::default()
    };
    let err = NpmGraphResolver::new(&counting, cas)
        .with_limits(limits)
        .resolve_specifiers(&[NpmSpecifier::parse("npm:limit-chain-0@1.0.0").unwrap()])
        .expect_err("a peer chain beyond max_graph_packages must fail closed");
    assert!(
        matches!(err, ResolverError::GraphLimitExceeded { limit: 3 }),
        "{err:?}"
    );
    assert!(
        counting.tarballs.load(Ordering::SeqCst) <= 3,
        "auto-peer synthesis must stop fetching at the limit, fetched {} tarballs",
        counting.tarballs.load(Ordering::SeqCst)
    );
}
