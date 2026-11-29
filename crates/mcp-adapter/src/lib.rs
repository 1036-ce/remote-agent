//! MCP transports for Remote Agent.
//!
//! Both stdio and loopback Streamable HTTP expose the same tool definitions
//! and dispatch to the shared [`remote_core::ToolService`].

#![forbid(unsafe_code)]

mod error;
mod http;
mod observer;
mod server;
mod tools;

pub use error::{McpAdapterError, Result};
pub use http::{HttpMcpServer, generate_token, start_http_mcp, start_http_mcp_with_observer};
pub use observer::{NoopToolObserver, ToolCallFinished, ToolCallStarted, ToolObserver};
pub use server::RemoteMcpServer;
pub use tools::ToolDispatcher;

use std::sync::Arc;

use remote_core::ToolService;
use rmcp::ServiceExt;
use rmcp::transport::stdio;

/// Runs the MCP server over stdin/stdout.
///
/// Stdout is reserved for MCP framing; all application logging must go to
/// stderr.
pub async fn serve_stdio(tools: Arc<ToolService>) -> Result<()> {
    let server = RemoteMcpServer::new(tools);
    let service = server
        .serve(stdio())
        .await
        .map_err(|error| McpAdapterError::Serve(error.to_string()))?;
    service.waiting().await?;
    Ok(())
}
