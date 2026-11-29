use async_trait::async_trait;
use mcp_adapter::{ToolCallFinished, ToolCallStarted, ToolObserver};
use tauri::{AppHandle, Emitter};

/// Forwards MCP tool lifecycle events to the Agent workspace.
#[derive(Clone)]
pub struct TauriToolObserver {
    app: AppHandle,
}

impl TauriToolObserver {
    /// Creates an observer bound to the desktop app handle.
    #[must_use]
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

#[async_trait]
impl ToolObserver for TauriToolObserver {
    async fn tool_started(&self, event: &ToolCallStarted) {
        if let Err(error) = self.app.emit("agent-tool-started", event.clone()) {
            tracing::warn!(%error, "failed to emit agent tool start event");
        }
    }

    async fn tool_finished(&self, event: &ToolCallFinished) {
        if let Err(error) = self.app.emit("agent-tool-finished", event.clone()) {
            tracing::warn!(%error, "failed to emit agent tool finish event");
        }
    }
}
