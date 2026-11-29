use thiserror::Error;

use crate::{HostId, TaskId};

/// Result alias used by Remote Agent libraries.
pub type Result<T, E = RemoteError> = std::result::Result<T, E>;

/// Unified error type shared by all Remote Agent crates.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum RemoteError {
    /// The requested host is not known to the core.
    #[error("host not found: {0}")]
    HostNotFound(HostId),

    /// The requested task is not known to the core.
    #[error("task not found: {0}")]
    TaskNotFound(TaskId),

    /// A connection could not be established or was lost.
    #[error("connection failed: {0}")]
    Connection(String),

    /// A remote command failed.
    #[error("command execution failed: {0}")]
    Execution(String),

    /// The operation was rejected by the permission layer.
    #[error("permission denied: {0}")]
    PermissionDenied(String),

    /// Persistence failed.
    #[error("storage error: {0}")]
    Storage(String),

    /// Input validation failed.
    #[error("invalid input: {0}")]
    InvalidInput(String),

    /// An unexpected internal error occurred.
    #[error("internal error: {0}")]
    Internal(String),

    /// An I/O operation failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_errors_include_the_identifier() {
        let error = RemoteError::HostNotFound(HostId::new("vps-01"));
        assert_eq!(error.to_string(), "host not found: vps-01");
    }

    #[test]
    fn io_errors_are_converted() {
        let error = RemoteError::from(std::io::Error::other("boom"));
        assert!(matches!(error, RemoteError::Io(_)));
    }
}
