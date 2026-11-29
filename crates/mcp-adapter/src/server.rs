use std::sync::Arc;
use std::time::Instant;

use remote_core::ToolService;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, Implementation, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::{ErrorData, RoleServer, ServerHandler, service::RequestContext};
use serde_json::Value;
use uuid::Uuid;

use crate::observer::{NoopToolObserver, ToolCallFinished, ToolCallStarted, ToolObserver, now_ms};
use crate::tools::ToolDispatcher;

const INSTRUCTIONS: &str = "\
Remote Agent provides access to configured SSH hosts. Use list_hosts first to \
discover host identifiers, then ssh_exec or the file tools. Long-running \
commands can be started with ssh_exec wait=false and polled with get_task. \
Every operation is subject to the host permissions configured by the user.";

/// MCP server over the shared Remote Agent core.
#[derive(Clone)]
pub struct RemoteMcpServer {
    dispatcher: Arc<ToolDispatcher>,
    observer: Arc<dyn ToolObserver>,
}

impl RemoteMcpServer {
    /// Creates a server for the given tool service using a no-op observer.
    #[must_use]
    pub fn new(tools: Arc<ToolService>) -> Self {
        Self::with_observer(tools, Arc::new(NoopToolObserver))
    }

    /// Creates a server with an explicit tool-call observer.
    #[must_use]
    pub fn with_observer(tools: Arc<ToolService>, observer: Arc<dyn ToolObserver>) -> Self {
        Self {
            dispatcher: Arc::new(ToolDispatcher::new(tools)),
            observer,
        }
    }
}

impl ServerHandler for RemoteMcpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                "remote-agent",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(
            ToolDispatcher::definitions(),
        ))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let name = request.name.to_string();
        let call_id = Uuid::new_v4().to_string();
        let arguments = request.arguments.clone().map_or(Value::Null, Value::Object);
        let started_at_ms = now_ms();
        let started = Instant::now();

        self.observer
            .tool_started(&ToolCallStarted {
                call_id: call_id.clone(),
                tool: name.clone(),
                arguments,
                started_at_ms,
            })
            .await;

        let result = self
            .dispatcher
            .dispatch(&request.name, request.arguments)
            .await;

        let (success, error, task_id) = match &result {
            Ok(result) => (
                !result.is_error.unwrap_or(false),
                tool_error_message(result),
                result
                    .structured_content
                    .as_ref()
                    .and_then(|value| value.get("task_id"))
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
            ),
            Err(error) => (false, Some(error.message.to_string()), None),
        };

        self.observer
            .tool_finished(&ToolCallFinished {
                call_id,
                tool: name,
                success,
                error,
                duration_ms: i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX),
                task_id,
                finished_at_ms: now_ms(),
            })
            .await;

        result.map(Into::into)
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        ToolDispatcher::definitions()
            .into_iter()
            .find(|tool| tool.name.as_ref() == name)
    }
}

fn tool_error_message(result: &CallToolResult) -> Option<String> {
    if !result.is_error.unwrap_or(false) {
        return None;
    }

    result
        .structured_content
        .as_ref()
        .and_then(|value| value.get("error"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .or_else(|| {
            result.content.iter().find_map(|content| match content {
                rmcp::model::ContentBlock::Text(text) => Some(text.text.clone()),
                _ => None,
            })
        })
}
