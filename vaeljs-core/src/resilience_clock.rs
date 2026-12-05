//! Private monotonic clock host op for `vael:resilience` on V8.
//!
//! Each [`crate::Runtime`] isolate stores its own [`MonotonicOrigin`] inside
//! `OpState` so `SystemClock.nowMs()` measures monotonic milliseconds relative to
//! that runtime's creation without exposing wall-clock time or cross-isolate
//! state.

use std::time::Instant;

use deno_core::{OpState, op2};

/// Per-runtime monotonic instant origin stored in `OpState`.
struct MonotonicOrigin(Instant);

/// Returns monotonic milliseconds elapsed since the runtime's [`MonotonicOrigin`].
#[op2(fast)]
fn op_vael_monotonic_now_ms(state: &OpState) -> f64 {
    state.borrow::<MonotonicOrigin>().0.elapsed().as_secs_f64() * 1000.0
}

deno_core::extension!(
    vaeljs_resilience_clock,
    ops = [op_vael_monotonic_now_ms],
    state = |state| state.put(MonotonicOrigin(Instant::now())),
    docs = "Private per-runtime monotonic clock host op for `vael:resilience`."
);
