use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde::Serialize;
use serde_json::Value;

/// A tool call that just started.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallStarted {
    /// Unique call identifier.
    pub call_id: String,
    /// MCP tool name.
    pub tool: String,
    /// Raw tool arguments.
    pub arguments: Value,
    /// Start time as Unix milliseconds.
    pub started_at_ms: i64,
}

/// A tool call that finished, including protocol-level failures.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallFinished {
    /// Matches [`ToolCallStarted::call_id`].
    pub call_id: String,
    /// MCP tool name.
    pub tool: String,
    /// Whether the tool returned a non-error result.
    pub success: bool,
    /// Error message for protocol or tool-level failures.
    pub error: Option<String>,
    /// Duration in milliseconds.
    pub duration_ms: i64,
    /// Task identifier when the tool result includes one.
    pub task_id: Option<String>,
    /// Finish time as Unix milliseconds.
    pub finished_at_ms: i64,
}

/// Observer for MCP tool call lifecycle events.
#[async_trait]
pub trait ToolObserver: Send + Sync {
    /// Called before dispatch.
    async fn tool_started(&self, _event: &ToolCallStarted) {}

    /// Called after dispatch, including on protocol errors.
    async fn tool_finished(&self, _event: &ToolCallFinished) {}
}

/// No-op observer used by stdio and tests.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopToolObserver;

#[async_trait]
impl ToolObserver for NoopToolObserver {}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}
