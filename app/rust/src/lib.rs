//! Dart bindings for `accounting-core`.
//!
//! This crate contains no business logic, on purpose. It is the third frontend
//! beside `accounting-cli`, not a layer underneath
//! them: logic placed here would have to be written again for every platform,
//! which is the thing the core exists to prevent.

pub mod api;
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
mod browser;
mod error;
// Written by flutter_rust_bridge_codegen, which sorts imports the 2021 way and
// would put them back at the next `generate`. Formatting it here would only
// make every regeneration a diff.
#[rustfmt::skip]
mod frb_generated;
