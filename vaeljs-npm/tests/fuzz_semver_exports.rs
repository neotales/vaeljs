//! Deterministic property and fuzz tests for SemVer parsing/matching and `package.json` `exports`.

use vaeljs_npm::{
    ExportsResolver, Lockfile, NpmRange, NpmSpecifier, NpmVersion, PackageJson, VersionConstraint,
};

struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        if upper == 0 {
            return 0;
        }
        (self.next_u64() as usize) % upper
    }
}

const SEMVER_SEEDS: &[&str] = &[
    "",
    "*",
    "x",
    "1.2.3",
    "v1.2.3",
    "^1.2.3",
    "^0.0.3",
    "^0.2.3-alpha.1+build.9",
    "~1.2.3",
    "~0",
    ">=1.0.0 <2.0.0 || >=3.1.0-rc.1",
    "1.2.3 - 2.3.4",
    "1.2.x || 2.*",
    "<=1.2.3-beta.0",
    "latest",
    "npm:@scope/pkg@^1.2.3/sub/file.mjs",
    "npm:pkg@1.0.0 - 2.0.0",
];

const SEMVER_FRAGMENTS: &[&str] = &[
    "0",
    "1",
    "999",
    "18446744073709551615",
    "18446744073709551616",
    ".",
    "-",
    "+",
    "^",
    "~",
    ">",
    "<",
    "=",
    ">=",
    "<=",
    "||",
    " - ",
    " ",
    "x",
    "*",
    "alpha",
    "01",
    "v",
    "\0",
    "/",
    "@",
];

const EXPORTS_SEEDS: &[&str] = &[
    r#"{"name":"demo","exports":"./index.mjs"}"#,
    r#"{"name":"demo","exports":{".":{"import":"./esm/index.mjs","default":"./index.js"},"./utils/*":"./src/utils/*.mjs"}}"#,
    r#"{"name":"demo","exports":{".":["./missing.mjs",{"import":"./ok.mjs"}],"./secret":null}}"#,
    r#"{"name":"demo","exports":{"./*":{"import":["./a/*.mjs","./b/*.mjs"]}}}"#,
    r#"{"name":"demo","exports":{".":"../outside.mjs"}}"#,
    r#"{"name":"demo","exports":{"./a":{"import":"./a.mjs"},"./a/*":"./sub/*.mjs"}}"#,
    r#"{"name":"@scope/pkg","exports":{"import":{"node":"./node.mjs","default":"./def.mjs"}}}"#,
];

fn mutate_from_fragments(
    rng: &mut SplitMix64,
    base: &str,
    frags: &[&str],
    max_len: usize,
) -> String {
    let mut bytes = base.as_bytes().to_vec();
    let ops = 1 + rng.gen_range(5);
    for _ in 0..ops {
        match rng.gen_range(4) {
            0 if !bytes.is_empty() => {
                let idx = rng.gen_range(bytes.len());
                bytes[idx] = (rng.next_u64() & 0xff) as u8;
            }
            1 => {
                let idx = rng.gen_range(bytes.len() + 1);
                let frag = frags[rng.gen_range(frags.len())].as_bytes();
                bytes.splice(idx..idx, frag.iter().copied());
            }
            2 if !bytes.is_empty() => {
                let start = rng.gen_range(bytes.len());
                let end = (start + 1 + rng.gen_range(8)).min(bytes.len());
                bytes.drain(start..end);
            }
            _ => {
                let n = rng.gen_range(16);
                for _ in 0..n {
                    bytes.push((rng.next_u64() & 0xff) as u8);
                }
            }
        }
        if bytes.len() > max_len {
            bytes.truncate(max_len);
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[test]
fn fuzz_semver_and_package_exports() {
    let mut rng = SplitMix64::new(0x5345_4d56_4552_3033);
    let candidate_versions: Vec<NpmVersion> = [
        "0.0.1",
        "0.1.0",
        "1.0.0-alpha.1",
        "1.0.0",
        "1.2.3",
        "1.2.4-rc.1",
        "2.0.0",
        "3.5.0",
    ]
    .iter()
    .map(|v| NpmVersion::parse(v).expect("valid candidate"))
    .collect();

    for i in 0..3_000 {
        let base = SEMVER_SEEDS[rng.gen_range(SEMVER_SEEDS.len())];
        let mutated = mutate_from_fragments(&mut rng, base, SEMVER_FRAGMENTS, 320);

        let _ = NpmVersion::parse(&mutated);
        let _ = VersionConstraint::parse(&mutated);
        let _ = NpmSpecifier::parse(&mutated);

        if let Ok(range) = NpmRange::parse(&mutated) {
            let best_a = range.select_highest(candidate_versions.iter());
            let best_b = range.select_highest(candidate_versions.iter());
            assert_eq!(best_a, best_b, "range selection must be deterministic");
            if i % 2 == 0
                && let Ok(re_range) = NpmRange::parse(range.as_str())
            {
                assert_eq!(range, re_range);
            }
        }
    }

    let export_frags = &[
        "\"import\"",
        "\"default\"",
        "\"require\"",
        "\"./*\"",
        "\"../\"",
        "\"./dist/*.mjs\"",
        "null",
        "[",
        "]",
        "{",
        "}",
        ",",
        ":",
        "\"",
        "*",
        "\0",
        "node_modules",
    ];
    let subpaths = [
        None,
        Some("utils/foo"),
        Some("utils/a/b"),
        Some("secret"),
        Some("../escape"),
        Some("*"),
        Some("a\0b"),
    ];

    for _ in 0..2_500 {
        let base = EXPORTS_SEEDS[rng.gen_range(EXPORTS_SEEDS.len())];
        let mutated = mutate_from_fragments(&mut rng, base, export_frags, 2048);
        if let Ok(pkg) = PackageJson::parse_str(&mutated)
            && let Some(exports) = &pkg.exports
        {
            let pkg_name = pkg.name.as_deref().unwrap_or("demo");
            for &sub in &subpaths {
                let first = ExportsResolver::resolve_exports_target(exports, pkg_name, sub);
                let second = ExportsResolver::resolve_exports_target(exports, pkg_name, sub);
                assert_eq!(first, second, "exports resolution must be deterministic");
                if let Ok(target) = first {
                    assert!(!target.starts_with('/'));
                    assert!(!target.contains('\0'));
                    assert!(target.split('/').all(|seg| seg != ".."));
                }
            }
        }
    }

    // Fuzz `Lockfile::parse` on mutated `vael.lock` v1 documents.
    let lock_seeds = [
        r#"{"version":1,"specifiers":{"npm:demo@^1.0.0":"demo@1.0.0"},"packages":{"demo@1.0.0":{"version":"1.0.0","integrity":"sha512-abc","dependencies":{}}}}"#,
        r#"{"version":2,"specifiers":{},"packages":{}}"#,
        r#"{"version":1,"specifiers":{"":""},"packages":{"demo@1.0.0":{"version":"not-semver","integrity":"sha512-x"}}}"#,
    ];
    for i in 0..1_500 {
        let base = lock_seeds[i % lock_seeds.len()];
        let mutated = mutate_from_fragments(&mut rng, base, export_frags, 2048);
        let _ = Lockfile::parse(&mutated);
    }

    // Fuzz `#imports` resolution (`ExportsResolver::resolve_project_import`).
    let imports_seeds = [
        r##"{"name":"demo","imports":{"#internal":"./src/internal.mjs","#sub/*":"./src/*.mjs","#dep":"dep-pkg"},"dependencies":{"dep-pkg":"^1.0.0"}}"##,
        r##"{"name":"demo","imports":{"#bad":"../outside.mjs","#ext":"undeclared-pkg","#cjs":"./legacy.cjs"}}"##,
    ];
    let import_specs = [
        "#internal",
        "#sub/util",
        "#sub/../escape",
        "#dep",
        "#ext",
        "#cjs",
        "#missing",
    ];
    let fuzz_root = std::path::Path::new("/fuzz-project");
    for i in 0..1_500 {
        let base = imports_seeds[i % imports_seeds.len()];
        let mutated = mutate_from_fragments(&mut rng, base, export_frags, 2048);
        if let Ok(pkg) = PackageJson::parse_str(&mutated)
            && pkg.imports.is_some()
        {
            let pkg_name = pkg.name.as_deref().unwrap_or("demo");
            for &spec in &import_specs {
                let first =
                    ExportsResolver::resolve_project_import(&pkg, fuzz_root, pkg_name, spec);
                let second =
                    ExportsResolver::resolve_project_import(&pkg, fuzz_root, pkg_name, spec);
                assert_eq!(first, second, "#imports resolution must be deterministic");
            }
        }
    }
}
