//! Deterministic property and fuzz tests for `.npmrc` parsing and untrusted project isolation.

use std::sync::atomic::{AtomicUsize, Ordering};

use url::Url;
use vaeljs_npm::{MAX_NPMRC_BYTES, NpmrcConfig, NpmrcError};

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

const SENTINEL_SECRET: &str = "SUPER_SECRET_FUZZ_TOKEN_987654";

const SEEDS: &[&str] = &[
    "registry=https://registry.npmjs.org/\n",
    "@scope:registry=https://npm.pkg.github.com/\n",
    "@MyScope:registry=\"https://registry.example.test/npm/\"\n",
    "//registry.npmjs.org/:_authToken=${NPM_TOKEN}\n",
    "//npm.example.test/private/:_auth=\"dXNlcjpwYXNz\"\n",
    "always-auth=true\n_authToken=secret\n",
    "# comment line\n; another comment\nsave-exact\n",
    "registry=http://insecure.example.test/\n",
    "@bad scope:registry=https://registry.npmjs.org/\n",
];

const TOKENS: &[&str] = &[
    "registry=",
    "@scope:registry=",
    "//registry.npmjs.org/:_authToken=",
    "//registry.npmjs.org/:_auth=",
    "_authToken=",
    "_auth=",
    "always-auth=",
    "${NPM_TOKEN}",
    "${UNSET_VAR}",
    "${bad-var}",
    "${}",
    "https://",
    "http://",
    "\"",
    "'",
    "#",
    ";",
    "=",
    "\r\n",
    "\n",
    "\0",
    "\x1b",
];

fn mutate_npmrc(rng: &mut SplitMix64, base: &str) -> String {
    let mut bytes = base.as_bytes().to_vec();
    let ops = 1 + rng.gen_range(6);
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
                let end = (start + 1 + rng.gen_range(12)).min(bytes.len());
                bytes.drain(start..end);
            }
            _ => {
                for _ in 0..rng.gen_range(24) {
                    bytes.push((rng.next_u64() & 0xff) as u8);
                }
            }
        }
        if bytes.len() > 2048 {
            bytes.truncate(2048);
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[test]
fn fuzz_npmrc_parser_and_env_isolation() {
    let mut rng = SplitMix64::new(0x4e50_4d52_435f_3034);
    let http_url = Url::parse("http://registry.npmjs.org/pkg").expect("http url");
    let https_url = Url::parse("https://registry.npmjs.org/pkg").expect("https url");

    // Oversized line/input must be bounded.
    let oversized = "a".repeat(MAX_NPMRC_BYTES + 1);
    assert!(matches!(
        NpmrcConfig::parse(&oversized, &|_| None),
        Err(NpmrcError::TooLarge { .. })
    ));

    let env_calls = AtomicUsize::new(0);
    let env_lookup = |name: &str| -> Option<String> {
        env_calls.fetch_add(1, Ordering::Relaxed);
        if name == "NPM_TOKEN" {
            Some(SENTINEL_SECRET.to_owned())
        } else {
            None
        }
    };

    for i in 0..2_500 {
        let base = SEEDS[rng.gen_range(SEEDS.len())];
        let content = mutate_npmrc(&mut rng, base);

        // Untrusted project config MUST never read ambient environment or retain auth.
        if let Ok(proj_cfg) = NpmrcConfig::parse_project(&content) {
            assert_eq!(proj_cfg.default_registry().scheme(), "https");
            assert_eq!(
                proj_cfg.registry_for_package("@scope/pkg").scheme(),
                "https"
            );
            assert!(proj_cfg.auth_for_url(&https_url).unwrap().is_none());
            assert!(proj_cfg.auth_for_url(&http_url).unwrap().is_none());
        }

        // Explicitly verify project config rejects `${ENV}` even inside values.
        if i % 10 == 0 {
            let env_probe = format!("registry=https://registry.npmjs.org/${{NPM_TOKEN_{i}}}\n");
            assert!(matches!(
                NpmrcConfig::parse_project(&env_probe),
                Err(NpmrcError::ProjectAuthNotAllowed { .. })
            ));
        }

        // User-level `.npmrc` with env lookup: never panics, never leaks secrets, never authenticates HTTP.
        match NpmrcConfig::parse(&content, &env_lookup) {
            Ok(cfg) => {
                assert_eq!(cfg.default_registry().scheme(), "https");
                assert!(
                    cfg.auth_for_url(&http_url).is_err()
                        || cfg.auth_for_url(&http_url).unwrap().is_none()
                );
                let dbg = format!("{cfg:?}");
                assert!(!dbg.contains(SENTINEL_SECRET), "Debug output leaked secret");
                if let Ok(Some(auth)) = cfg.auth_for_url(&https_url) {
                    let auth_dbg = format!("{auth:?}");
                    assert!(!auth_dbg.contains(SENTINEL_SECRET));
                }
            }
            Err(err) => {
                let msg = format!("{err} {err:?}");
                assert!(!msg.contains(SENTINEL_SECRET), "Error output leaked secret");
            }
        }
    }

    assert!(env_calls.load(Ordering::Relaxed) > 0);
}
