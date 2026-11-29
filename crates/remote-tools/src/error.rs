use permission::PermissionError;
use remote_common::HostId;
use thiserror::Error;

/// Result alias used by `remote-tools`.
pub type Result<T, E = ToolError> = std::result::Result<T, E>;

/// Errors produced by transport-agnostic tools.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ToolError {
    /// The host is not configured.
    #[error("host not found: {0}")]
    HostNotFound(HostId),

    /// The permission layer rejected the operation.
    #[error(transparent)]
    Permission(#[from] PermissionError),

    /// The SSH layer failed.
    #[error(transparent)]
    Ssh(#[from] ssh_core::SshError),

    /// Task submission or lifecycle failed.
    #[error(transparent)]
    Task(#[from] task_manager::TaskError),

    /// Task persistence failed.
    #[error(transparent)]
    Storage(#[from] storage::StorageError),

    /// The arguments are invalid.
    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    /// A local filesystem operation failed.
    #[error("local I/O failed: {0}")]
    Io(#[from] std::io::Error),
}
