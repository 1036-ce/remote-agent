use std::path::PathBuf;

use remote_common::{HostId, TaskId};
use serde::{Deserialize, Serialize};
use ssh_core::{ExecResult, RemoteDirEntry};
use storage::StoredTask;
use task_manager::{TaskInfo, TaskStatus};

/// Transport-neutral task snapshot returned by task tools.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskView {
    /// Stable task identifier.
    pub id: TaskId,
    /// Host the command ran on.
    pub host_id: HostId,
    /// Command line.
    pub command: String,
    /// Current lifecycle state.
    pub status: TaskStatus,
    /// Exit status, when one was reported.
    pub exit_status: Option<u32>,
    /// Whether execution hit its deadline.
    pub timed_out: bool,
    /// Whether execution was cancelled.
    pub cancelled: bool,
    /// Whether output was discarded by the configured limit.
    pub truncated: bool,
    /// Retained stdout bytes. MCP adapters encode these for JSON.
    pub stdout: Vec<u8>,
    /// Retained stderr bytes. MCP adapters encode these for JSON.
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

impl TaskView {
    /// Builds a view from a persisted snapshot.
    #[must_use]
    pub fn from_stored(task: StoredTask) -> Self {
        Self {
            id: task.id,
            host_id: task.host_id,
            command: task.command,
            status: task.status.into(),
            exit_status: task.exit_status,
            timed_out: task.timed_out,
            cancelled: task.cancelled,
            truncated: task.truncated,
            stdout: task.stdout,
            stderr: task.stderr,
            error: task.error,
            created_at_ms: task.created_at_ms,
            started_at_ms: task.started_at_ms,
            finished_at_ms: task.finished_at_ms,
        }
    }

    /// Builds a view from an in-process summary and optional result.
    #[must_use]
    pub fn from_info(info: &TaskInfo, result: Option<&ExecResult>) -> Self {
        Self {
            id: info.id.clone(),
            host_id: info.host_id.clone(),
            command: info.command.clone(),
            status: info.status,
            exit_status: result.and_then(|result| result.exit_status),
            timed_out: result.is_some_and(|result| result.timed_out),
            cancelled: info.status == TaskStatus::Cancelled
                || result.is_some_and(|result| result.cancelled),
            truncated: result.is_some_and(|result| result.truncated),
            stdout: result.map_or_else(Vec::new, |result| result.stdout.clone()),
            stderr: result.map_or_else(Vec::new, |result| result.stderr.clone()),
            error: info.error.clone(),
            created_at_ms: info.created_at_ms,
            started_at_ms: info.started_at_ms,
            finished_at_ms: info.finished_at_ms,
        }
    }
}

/// Result of listing a remote directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectoryListing {
    /// Remote directory path.
    pub path: String,
    /// Entries returned by the SFTP server.
    pub entries: Vec<RemoteDirEntry>,
}

/// Result of a file transfer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferResult {
    /// Local path used by the transfer.
    pub local_path: PathBuf,
    /// Remote path used by the transfer.
    pub remote_path: String,
    /// Number of bytes copied.
    pub bytes: u64,
}

/// Remote file contents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileContent {
    /// Remote path that was read.
    pub path: String,
    /// Raw file bytes.
    pub bytes: Vec<u8>,
}
