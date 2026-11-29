//! Composition root for the Remote Agent core.
//!
//! This crate owns the long-lived [`RemoteCore`] used by the Tauri backend and
//! the stdio MCP server. Host configuration is loaded here, but no MCP or
//! desktop-specific transport lives in this crate.

#![forbid(unsafe_code)]

mod core;
mod hosts;

pub use core::{RemoteCore, version};
pub use hosts::{
    AuthSpec, HostConfigError, HostEntry, HostFileDocument, HostKeySpec, default_hosts_path,
    load_host_catalog, load_host_catalog_if_exists,
};

pub use permission::{
    Approver, AutoApprove, AutoDeny, PermissionDecision, PermissionError, PermissionMode,
    PermissionRequest, PermissionService, TrustedScope,
};
pub use remote_tools::{
    DirectoryListing, DynamicHostCatalog, FileContent, HostCatalog, HostInfo, ManagedHost,
    StaticHostCatalog, TaskView, ToolError, ToolName, ToolService, TransferResult,
};
