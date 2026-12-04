//! Deterministic property and fuzz tests for HTTP routing, `Cookie`, and `Set-Cookie`.

use vaeljs_std::http::{
    RouteMatch, Router, SameSite, SetCookie, format_set_cookie, parse_cookies,
    parse_cookies_with_limit, validate_header_name, validate_header_value,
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

const ROUTE_SEEDS: &[&str] = &[
    "GET /users/{id}",
    "POST /files/{path...}",
    "/static/a%20b/{name}",
    "DELETE /orgs/{org}/repos/{repo}",
    "PUT /../escape",
    "GET /{a}/{a}",
    "HEAD /health",
];

const PATH_SEEDS: &[&str] = &[
    "/users/42",
    "/users/a%2Fb",
    "/files/a/b/c",
    "/files/../../etc/passwd",
    "/static/a%20b/test%00",
    "/users/%ZZ",
    "/users/\r\nInjected: 1",
    "relative-no-slash",
];

const COOKIE_SEEDS: &[&str] = &[
    "a=1; b=hello",
    "session=\"tok=123\"; theme=dark; empty=",
    "bad\r\n=val; ok=1",
    "a=1; a=2; c=3",
    "__Host-id=xyz; Path=/; Secure",
];

const TOKENS: &[&str] = &[
    "/",
    "{id}",
    "{rest...}",
    "..",
    "%2e%2e",
    "%2F",
    "%00",
    "%ZZ",
    "\r",
    "\n",
    "\0",
    ";",
    "=",
    "\"",
    " ",
    "GET ",
    "POST ",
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
                let end = (start + 1 + rng.gen_range(8)).min(bytes.len());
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
fn fuzz_http_router_and_cookies_no_panic_no_crlf() {
    let mut rng = SplitMix64::new(0x4854_5450_5f52_5436);

    let mut base_router = Router::new();
    base_router.add("GET /users/{id}", 1).expect("add");
    base_router.add("POST /files/{path...}", 2).expect("add");
    base_router.add("/any/{seg}/end", 3).expect("add");

    let methods = [
        "GET", "HEAD", "POST", "PUT", "DELETE", "OPTIONS", "BAD\r\nM",
    ];

    for i in 0..2_500 {
        let r_base = ROUTE_SEEDS[rng.gen_range(ROUTE_SEEDS.len())];
        let pat = mutate(&mut rng, r_base, 256);
        let mut r = Router::with_max_routes(16);
        let _ = r.add(&pat, i);

        let p_base = PATH_SEEDS[rng.gen_range(PATH_SEEDS.len())];
        let req_path = mutate(&mut rng, p_base, 512);
        let method = methods[rng.gen_range(methods.len())];

        if let RouteMatch::Matched { params, .. } = base_router.match_route(method, &req_path) {
            assert!(req_path.starts_with('/'));
            assert!(!req_path.bytes().any(|b| b < 0x20 || b == 0x7f));
            for (k, v) in params {
                assert!(!k.is_empty());
                assert!(!v.contains('\0'));
            }
        }
        let _ = r.match_route(method, &req_path);
    }

    let same_sites = [SameSite::Strict, SameSite::Lax, SameSite::None];
    for i in 0..2_500 {
        let c_base = COOKIE_SEEDS[rng.gen_range(COOKIE_SEEDS.len())];
        let hdr = mutate(&mut rng, c_base, 1024);
        let _ = parse_cookies(&hdr);
        let _ = parse_cookies_with_limit(&hdr, 8);

        let name = mutate(&mut rng, "session", 64);
        let value = mutate(&mut rng, "tok123", 128);
        let path = mutate(&mut rng, "/", 64);
        let domain = mutate(&mut rng, "example.test", 64);
        let mut sc = SetCookie::new(&name, &value)
            .path(&path)
            .domain(&domain)
            .http_only(i % 2 == 0)
            .secure(i % 3 == 0)
            .same_site(same_sites[i % same_sites.len()]);
        if i % 5 == 0 {
            sc = sc.max_age(3600);
        }

        if let Ok(formatted) = format_set_cookie(&sc) {
            assert!(!formatted.contains('\r'));
            assert!(!formatted.contains('\n'));
            assert!(!formatted.contains('\0'));
            assert!(validate_header_value(&formatted).is_ok());
        }

        let _ = validate_header_name(&name);
        let _ = validate_header_value(&value);
    }
}
