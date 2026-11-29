use remote_common::TaskId;
use thiserror::Error;

/// Result alias used by `task-manager`.
pub type Result<T, E = TaskError> = std::result::Result<T, E>;

/// Errors produced by task submission and lifecycle operations.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum TaskError {
    /// The task identifier is unknown.
    #[error("task not found: {0}")]
    NotFound(TaskId),

    /// The task was cancelled before producing a result.
    #[error("task cancelled: {0}")]
    Cancelled(TaskId),

    /// Persistence failed.
    #[error("task storage error: {0}")]
    Storage(#[from] storage::StorageError),

    /// The executor failed.
    #[error("task execution failed: {0}")]
    Execution(String),

    /// The task request is invalid.
    #[error("invalid task configuration: {0}")]
    InvalidConfig(String),
}

impl From<ssh_core::SshError> for TaskError {
    fn from(error: ssh_core::SshError) -> Self {
        Self::Execution(error.to_string())
    }
}
