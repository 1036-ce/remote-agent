use std::time::Duration;

use remote_common::HostId;

/// A request to run a command as a managed task.
#[derive(Debug, Clone)]
pub struct TaskRequest {
    /// Host the command runs on.
    pub host_id: HostId,
    /// Command passed to the remote shell.
    pub command: String,
    /// Optional per-task deadline.
    pub timeout: Option<Duration>,
    /// Optional per-task output limit; overrides the manager default.
    pub max_output_bytes: Option<usize>,
}

impl TaskRequest {
    /// Creates a task request.
    #[must_use]
    pub fn new(host_id: impl Into<HostId>, command: impl Into<String>) -> Self {
        Self {
            host_id: host_id.into(),
            command: command.into(),
            timeout: None,
            max_output_bytes: None,
        }
    }

    /// Sets a per-task deadline.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Sets a per-task output limit.
    #[must_use]
    pub fn with_max_output_bytes(mut self, max_output_bytes: usize) -> Self {
        self.max_output_bytes = Some(max_output_bytes);
        self
    }
}

/// Task manager defaults.
#[derive(Debug, Clone)]
pub struct TaskManagerConfig {
    /// Maximum concurrently running tasks. Values below 1 are normalized to 1.
    pub max_concurrent_tasks: usize,
    /// Deadline applied when a request does not specify one.
    pub default_timeout: Option<Duration>,
    /// Default combined stdout + stderr limit.
    pub max_output_bytes: usize,
}

impl TaskManagerConfig {
    /// Creates a configuration with explicit parameters.
    #[must_use]
    pub fn new(
        max_concurrent_tasks: usize,
        default_timeout: Option<Duration>,
        max_output_bytes: usize,
    ) -> Self {
        Self {
            max_concurrent_tasks,
            default_timeout,
            max_output_bytes,
        }
    }

    /// Sets the concurrency limit.
    #[must_use]
    pub fn with_max_concurrent_tasks(mut self, max_concurrent_tasks: usize) -> Self {
        self.max_concurrent_tasks = max_concurrent_tasks;
        self
    }

    /// Sets the default task deadline.
    #[must_use]
    pub fn with_default_timeout(mut self, default_timeout: Option<Duration>) -> Self {
        self.default_timeout = default_timeout;
        self
    }

    /// Sets the default output limit.
    #[must_use]
    pub fn with_max_output_bytes(mut self, max_output_bytes: usize) -> Self {
        self.max_output_bytes = max_output_bytes;
        self
    }
}

impl Default for TaskManagerConfig {
    fn default() -> Self {
        Self {
            max_concurrent_tasks: 4,
            default_timeout: None,
            max_output_bytes: 8 * 1024 * 1024,
        }
    }
}
