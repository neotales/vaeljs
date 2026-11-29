//! Deterministic property and fuzz tests for JSR specifiers, GitHub specifiers, HTTPS URLs, and SSRF IP blocking.

use url::Url;
use vaeljs_remote::jsr::{
    PackageMetadata, PackageVersion, Specifier, VersionConstraint, VersionMetadata, file_url,
    parse_module_url, validate_manifest_path,
};
use vaeljs_remote::{Cache, diagnostic_url, display_url, github_url, validate_url};
#[cfg(feature = "network")]
use vaeljs_remote::{RemoteClient, RemoteOptions};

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

const JSR_SEEDS: &[&str] = &[
    "jsr:@std/assert",
    "jsr:@std/path@^1.0.0/posix",
    "jsr:@scope-a/pkg-b@~0.2.1/mod.ts",
    "jsr:@ab/cd@>=1.0.0 <2.0.0/sub",
    "gh:owner/repo@v1.0.0/mod.ts",
    "github:org/repo/src/index.ts",
    "https://jsr.io/@std/assert/1.0.0/mod.ts",
    "https://user:pass@example.test/mod.ts?token=secret#frag",
    "http://127.0.0.1/mod.ts",
    "https://[::ffff:127.0.0.1]/mod.ts",
    "https://169.254.169.254/latest/meta-data/",
];

const TOKENS: &[&str] = &[
    "jsr:",
    "gh:",
    "github:",
    "https://",
    "http://",
    "file://",
    "@",
    "/",
    "..",
    "./",
    "\\",
    "%2e%2e",
    "%00",
    "%ZZ",
    "%",
    "?",
    "#",
    ":",
    "[::1]",
    "[::ffff:127.0.0.1]",
    "127.0.0.1",
    "169.254.169.254",
    "user:pass@",
    "^1.0.0",
    "\0",
];

fn mutate(rng: &mut SplitMix64, base: &str, max_len: usize) -> String {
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
                let tok = TOKENS[rng.gen_range(TOKENS.len())].as_bytes();
                bytes.splice(idx..idx, tok.iter().copied());
            }
            2 if !bytes.is_empty() => {
                let start = rng.gen_range(bytes.len());
                let end = (start + 1 + rng.gen_range(10)).min(bytes.len());
                bytes.drain(start..end);
            }
            _ => {
                for _ in 0..rng.gen_range(16) {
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
fn fuzz_jsr_github_and_url_ssrf_invariants() {
    let mut rng = SplitMix64::new(0x4a53_525f_5552_4c35);
    let cache_dir = tempfile::tempdir().expect("tempdir");
    let cache = Cache::new(cache_dir.path());
    let sample_ver = PackageVersion {
        package: vaeljs_remote::jsr::PackageId {
            scope: "std".to_owned(),
            name: "assert".to_owned(),
        },
        version: semver::Version::new(1, 0, 0),
    };

    for _ in 0..2_500 {
        let base = JSR_SEEDS[rng.gen_range(JSR_SEEDS.len())];
        let input = mutate(&mut rng, base, 512);

        if let Ok(spec) = Specifier::parse(&input) {
            assert!(spec.package.scope.len() >= 2);
            assert!(spec.package.name.len() >= 2);
            let _ = spec.export_key();
        }

        let _ = VersionConstraint::parse(&input);
        let _ = validate_manifest_path(&input);
        let _ = file_url(&sample_ver, &input);

        if let Some(Ok(gh)) = github_url(&input) {
            assert_eq!(gh.scheme(), "https");
            assert!(gh.username().is_empty());
            assert!(gh.password().is_none());
        }

        if let Ok(url) = Url::parse(&input) {
            if validate_url(&url).is_ok() {
                assert_eq!(url.scheme(), "https");
                assert!(url.username().is_empty());
                assert!(url.password().is_none());
                assert!(url.host_str().is_some());
            }
            let diag = diagnostic_url(&url);
            assert!(diag.username().is_empty());
            assert!(diag.password().is_none());
            assert!(diag.query().is_none());
            assert!(diag.fragment().is_none());
            let _ = display_url(&url);
            let _ = parse_module_url(&url);
            let _ = cache.load_offline(&url);
        }
    }

    // JSR metadata JSON parsing fuzzing.
    let meta_seeds = [
        r#"{"versions":{"1.0.0":{},"1.0.1":{"yanked":true}}}"#,
        r#"{"exports":{".":"./mod.ts","./sub":"./sub.ts"},"manifest":{"/mod.ts":{"size":10,"checksum":"sha256-abc"}}}"#,
        r#"{"exports":{".":"../evil.ts"}}"#,
    ];
    let meta_frags = &[
        "\"versions\"",
        "\"exports\"",
        "\"manifest\"",
        "\"yanked\"",
        "\"../\"",
        "null",
        "true",
        "{",
        "}",
        "[",
        "]",
        ":",
        ",",
        "\"",
    ];
    for i in 0..1_000 {
        let base = meta_seeds[i % meta_seeds.len()];
        let mut bytes = base.as_bytes().to_vec();
        let frag = meta_frags[rng.gen_range(meta_frags.len())].as_bytes();
        let idx = rng.gen_range(bytes.len() + 1);
        bytes.splice(idx..idx, frag.iter().copied());
        let json = String::from_utf8_lossy(&bytes);
        let _ = PackageMetadata::parse(&json);
        let _ = VersionMetadata::parse(&json, sample_ver.clone());
    }

    // Strict SSRF IP-literal checks (no DNS or TCP socket opened: SsrfGuardResolver rejects
    // disallowed IP literals with PermissionDenied before connecting).
    #[cfg(feature = "network")]
    {
        let client = RemoteClient::new(RemoteOptions::new());
        for i in 0..256 {
            let a = (rng.next_u64() & 0xff) as u8;
            let b = (rng.next_u64() & 0xff) as u8;
            let c = (rng.next_u64() & 0xff) as u8;
            let d = (rng.next_u64() & 0xff) as u8;
            let ssrf_url = match i % 10 {
                0 => format!("https://127.{b}.{c}.{d}/m.js"),
                1 => format!("https://10.{b}.{c}.{d}/m.js"),
                2 => format!("https://172.{}.{c}.{d}/m.js", 16 + (a % 16)),
                3 => format!("https://192.168.{c}.{d}/m.js"),
                4 => format!("https://169.254.{c}.{d}/m.js"),
                5 => format!("https://100.{}.{c}.{d}/m.js", 64 + (a % 64)),
                6 => format!("https://[::ffff:127.{b}.{c}.{d}]/m.js"),
                7 => format!("https://[::ffff:169.254.{c}.{d}]/m.js"),
                8 => format!("https://[64:ff9b::10.{b}.{c}.{d}]/m.js"),
                _ => "https://[::1]/m.js".to_owned(),
            };
            let url = Url::parse(&ssrf_url).expect("valid literal URL");
            assert!(
                client.fetch(&url).is_err(),
                "SSRF IP literal {ssrf_url} must be refused"
            );
        }
    }
    #[cfg(not(feature = "network"))]
    let _ = rng.next_u64();
}
