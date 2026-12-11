//! Engine-neutral Web bootstrap sources. Embedders decide whether to install public globals.

/// Web stream constructors and the `node:stream/web` module factory.
pub const STREAM_WEB_JS: &str = include_str!("stream_web.js");

/// Named installer for the default Web and WinterCG globals.
pub const WEB_GLOBALS_JS: &str = include_str!("web_globals.js");
