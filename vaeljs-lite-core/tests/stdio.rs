//! QuickJS byte stream contract, shared with the V8 integration tests.
#![cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]

use vaeljs_lite_core::{Runtime, RuntimeOptions};
include!("../../tests/support/stdio.rs");
