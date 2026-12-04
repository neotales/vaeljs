#![no_main]

use libfuzzer_sys::fuzz_target;
use vaeljs_std::http::{
    Router, SameSite, SetCookie, format_set_cookie, parse_cookies, validate_header_name,
    validate_header_value,
};

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };

    let mut router = Router::with_max_routes(8);
    let _ = router.add(text, 1);
    let _ = router.match_route("GET", text);

    let _ = parse_cookies(text);
    let _ = validate_header_name(text);
    let _ = validate_header_value(text);

    let sc = SetCookie::new(text, text)
        .path(text)
        .same_site(SameSite::Lax);
    if let Ok(formatted) = format_set_cookie(&sc) {
        assert!(!formatted.contains('\r'));
        assert!(!formatted.contains('\n'));
    }
});
