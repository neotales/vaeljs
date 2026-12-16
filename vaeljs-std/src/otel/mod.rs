//! Native OTLP/HTTP export core, wire codecs, guarded transport and bounded
//! worker for `vael:otel`.
//!
//! This module is only compiled for native targets with the opt-in `otel`
//! feature. It enforces `#![forbid(unsafe_code)]` and exposes only the
//! host-facing exporter table and safe model/config/wire types; resolved
//! endpoints, headers and credentials never cross this boundary.

pub mod config;
pub mod error;
pub mod model;
pub mod wire;

mod bridge;
mod metrics;
mod retry;
mod transport;
mod worker;

pub use bridge::{
    Admission, Completion, ControlKind, DropReason, ExporterState, ExporterTable, Poll, Prepared,
    SignalStats, Stats, Ticket,
};
pub use error::{ErrorCode, OtelError};
