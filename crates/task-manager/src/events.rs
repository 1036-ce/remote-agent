use remote_common::{HostId, TaskId};
use serde::{Deserialize, Serialize};
use ssh_core::ExecResult;
use tokio::sync::broadcast;
use tracing::warn;

/// Lifecycle state of a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    /// Waiting for a concurrency slot.
    Pending,
    /// Executing.
    Running,
    /// Execution exceeded its deadline.
    TimedOut,
    /// Finished and a result is available.
    Completed,
    /// Failed before a result could be produced.
    Failed,
    /// Cancelled by the caller.
    Cancelled,
}

impl TaskStatus {
    /// Returns whether no further transitions are expected.
    #[must_use]
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::TimedOut | Self::Completed | Self::Failed | Self::Cancelled
        )
    }
}

/// Event delivered to task subscribers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskEvent {
    /// Task that produced the event.
    pub task_id: TaskId,
    /// Event payload.
    pub event: TaskEventKind,
}

/// Payload of a task event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum TaskEventKind {
    /// Execution acquired a concurrency slot and started.
    Started,
    /// Standard output bytes.
    Stdout(Vec<u8>),
    /// Standard error bytes.
    Stderr(Vec<u8>),
    /// Optional progress from a long-running task.
    Progress(u8),
    /// Execution finished and produced a result.
    Completed(ExecResult),
    /// Execution exceeded its deadline and produced a partial result.
    TimedOut(ExecResult),
    /// Execution failed before producing a result.
    Failed(String),
    /// The caller cancelled the task.
    Cancelled,
}

/// Summary of a task for listings and history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskInfo {
    /// Task identifier.
    pub id: TaskId,
    /// Host the task targets.
    pub host_id: HostId,
    /// Command line.
    pub command: String,
    /// Current lifecycle state.
    pub status: TaskStatus,
    /// Failure message, when applicable.
    pub error: Option<String>,
    /// Creation time as Unix milliseconds.
    pub created_at_ms: i64,
    /// Start time as Unix milliseconds.
    pub started_at_ms: Option<i64>,
    /// Finish time as Unix milliseconds.
    pub finished_at_ms: Option<i64>,
}

/// Broadcast subscription for task events.
pub struct TaskSubscription {
    receiver: broadcast::Receiver<TaskEvent>,
}

impl TaskSubscription {
    pub(crate) fn new(receiver: broadcast::Receiver<TaskEvent>) -> Self {
        Self { receiver }
    }

    /// Waits for the next task event.
    ///
    /// Lagged events are skipped with a warning. `None` means the manager has
    /// been dropped and no further events will arrive.
    pub async fn next(&mut self) -> Option<TaskEvent> {
        loop {
            match self.receiver.recv().await {
                Ok(event) => return Some(event),
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    warn!(skipped, "task event subscription lagged");
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}
