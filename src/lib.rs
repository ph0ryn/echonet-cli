//! Library root for `enl`. The binary in `main.rs` is a thin clap/tracing/
//! exit-code shell over these modules (see docs/architecture.md).
//! Keeping the modules in a lib target also keeps their public APIs from
//! being dead-code-warned as unused binary-crate items.

pub mod codec;
pub mod commands;
pub mod error;
pub mod output;
pub mod spec;
pub mod transport;
