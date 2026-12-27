//! Tallyset domain core. Pure: no I/O, no HTTP, no SQL.
//!
//! - [`document`]: parse JSON/YAML/TOML into one canonical form and hash it.
//! - [`schema`]: JSON Schema 2020-12 validation with located, value-free diagnostics.
//! - [`diff`]: path-level semantic diff between two documents.
//! - [`adoption`]: the per-consumer adoption state machine.
//! - [`compat`]: explanatory compatibility between two schema versions.
//! - [`protocol`]: wire types shared by the server and the SDKs.

pub mod adoption;
pub mod compat;
pub mod diff;
pub mod document;
pub mod protocol;
pub mod rollout;
pub mod schema;
