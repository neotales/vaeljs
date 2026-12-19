//! Engine-neutral Web bootstrap sources. Embedders decide whether to install public globals.

/// Web stream constructors and the `node:stream/web` module factory.
pub const STREAM_WEB_JS: &str = include_str!("stream_web.js");

/// Named installer for the default Web and WinterCG globals.
pub const WEB_GLOBALS_JS: &str = include_str!("web_globals.js");

/// Realm-local text, URL, and WebCrypto factories. The returned installer
/// accepts private engine operations and an optional extended crypto adapter.
pub const WEB_PLATFORM_JS: &str = concat!(
    "(() => {\n",
    include_str!("web_platform.js"),
    include_str!("web_encoding.js"),
    include_str!("web_url.js"),
    include_str!("url_pattern.js"),
    include_str!("web_crypto.js"),
    "\n    return installWebPlatform;\n})()",
);

/// Maximum UTF-8 output of a single text encode.
pub const MAX_TEXT_ENCODE_BYTES: usize = 16 * 1024 * 1024;

/// Maximum UTF-8 input of a single text decode.
pub const MAX_TEXT_DECODE_BYTES: usize = 64 * 1024 * 1024;
