use thiserror::Error;

/// Result alias used by `mcp-adapter`.
pub type Result<T, E = McpAdapterError> = std::result::Result<T, E>;

/// Errors produced while starting or running an MCP transport.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum McpAdapterError {
    /// The HTTP listener could not be bound.
    #[error("failed to bind HTTP MCP server: {0}")]
    Bind(#[from] std::io::Error),

    /// The stdio service could not initialize.
    #[error("failed to initialize MCP server: {0}")]
    Serve(String),

    /// The transport task failed.
    #[error("MCP transport task failed: {0}")]
    Join(#[from] tokio::task::JoinError),

    /// The HTTP configuration is invalid.
    #[error("invalid MCP configuration: {0}")]
    InvalidConfig(String),
}
