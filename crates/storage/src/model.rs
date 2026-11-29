use remote_common::{HostId, TaskId};
use serde::{Deserialize, Serialize};

/// Lifecycle state persisted for a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredTaskStatus {
    /// Waiting for a concurrency slot.
    Pending,
    /// Executing.
    Running,
    /// Execution exceeded its deadline.
    TimedOut,
    /// Finished and an execution result exists.
    Completed,
    /// Failed before a result was produced.
    Failed,
    /// Cancelled by the user or caller.
    Cancelled,
}

impl StoredTaskStatus {
    /// Returns the database representation.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::TimedOut => "timed_out",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    /// Parses a database representation.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "running" => Some(Self::Running),
            "timed_out" => Some(Self::TimedOut),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

/// A task snapshot as persisted by the task manager.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredTask {
    /// Stable task identifier.
    pub id: TaskId,
    /// Host the command runs on.
    pub host_id: HostId,
    /// Command line, preserved for history.
    pub command: String,
    /// Current lifecycle state.
    pub status: StoredTaskStatus,
    /// Exit status when one was reported.
    pub exit_status: Option<u32>,
    /// Whether execution hit its deadline.
    pub timed_out: bool,
    /// Whether the caller cancelled execution.
    pub cancelled: bool,
    /// Whether output was discarded by the configured limit.
    pub truncated: bool,
    /// Retained stdout bytes.
    pub stdout: Vec<u8>,
    /// Retained stderr bytes.
    pub stderr: Vec<u8>,
    /// Failure message when no execution result exists.
    pub error: Option<String>,
    /// Creation time as Unix milliseconds.
    pub created_at_ms: i64,
    /// Start time as Unix milliseconds.
    pub started_at_ms: Option<i64>,
    /// Finish time as Unix milliseconds.
    pub finished_at_ms: Option<i64>,
}
