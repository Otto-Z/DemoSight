//! Deterministic command-line diagnostics for DemoSight.
//!
//! The testkit deliberately lives outside the UI and only consumes public data-layer
//! accessors. Golden baselines preserve V1's observed output (including known duplicate
//! events) until the data-layer batch intentionally regenerates them.

pub mod a1;
pub mod a3;
pub mod a4;
pub mod b3;
pub mod golden;
pub mod perf;
pub mod samples;
