//! Transport-agnostic remote tools built on SSH, tasks, and permissions.
//!
//! MCP adapters and the desktop backend call [`ToolService`] rather than
//! touching SSH or task internals directly. This keeps the tool contract
//! identical across stdio, HTTP, and future local UI paths.

#![forbid(unsafe_code)]

pub mod catalog;
mod error;
mod executor;
mod service;
mod tool;
mod types;

pub use catalog::{DynamicHostCatalog, HostCatalog, HostInfo, ManagedHost, StaticHostCatalog};
pub use error::{Result, ToolError};
pub use executor::SshTaskExecutor;
pub use service::{ToolService, is_terminal_status};
pub use tool::ToolName;
pub use types::{DirectoryListing, FileContent, TaskView, TransferResult};
