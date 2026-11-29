//! Shared identifiers and error types for the Remote Agent workspace.
//!
//! This crate is intentionally dependency-light: every other crate in the
//! workspace may depend on it without creating dependency cycles.

#![forbid(unsafe_code)]

pub mod error;
pub mod ids;

pub use error::{RemoteError, Result};
pub use ids::{HostId, SessionId, TaskId};
