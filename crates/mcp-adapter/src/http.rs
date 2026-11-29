use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use remote_core::ToolService;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info};
use uuid::Uuid;

use crate::error::{McpAdapterError, Result};
use crate::observer::{NoopToolObserver, ToolObserver};
use crate::server::RemoteMcpServer;

const MIN_TOKEN_LEN: usize = 16;

/// A running loopback-only Streamable HTTP MCP server.
pub struct HttpMcpServer {
    endpoint: String,
    token: String,
    cancellation: CancellationToken,
    handle: Option<JoinHandle<()>>,
}

impl HttpMcpServer {
    /// Returns the full MCP endpoint URL, including `/mcp`.
    #[must_use]
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// Returns the bearer token required by the endpoint.
    #[must_use]
    pub fn token(&self) -> &str {
        &self.token
    }

    /// Returns the value to place in the `Authorization` header.
    #[must_use]
    pub fn authorization_header(&self) -> String {
        format!("Bearer {}", self.token)
    }

    /// Cancels the server and waits for its task to finish.
    pub async fn shutdown(mut self) {
        self.cancellation.cancel();
        if let Some(handle) = self.handle.take() {
            let _ = handle.await;
        }
    }
}

impl Drop for HttpMcpServer {
    fn drop(&mut self) {
        self.cancellation.cancel();
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}

impl std::fmt::Debug for HttpMcpServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpMcpServer")
            .field("endpoint", &self.endpoint)
            .field("token", &"<redacted>")
            .finish_non_exhaustive()
    }
}

/// Generates a 256-bit bearer token.
#[must_use]
pub fn generate_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// Starts a Streamable HTTP MCP server bound to `127.0.0.1`.
///
/// A zero `port` asks the OS to choose an ephemeral port. When `token` is
/// `None`, a cryptographically random token is generated.
pub async fn start_http_mcp(
    tools: Arc<ToolService>,
    port: u16,
    token: Option<String>,
) -> Result<HttpMcpServer> {
    start_http_mcp_with_observer(tools, Arc::new(NoopToolObserver), port, token).await
}

/// Starts a Streamable HTTP MCP server with an explicit tool-call observer.
pub async fn start_http_mcp_with_observer(
    tools: Arc<ToolService>,
    observer: Arc<dyn ToolObserver>,
    port: u16,
    token: Option<String>,
) -> Result<HttpMcpServer> {
    let token = token.unwrap_or_else(generate_token);
    if token.len() < MIN_TOKEN_LEN {
        return Err(McpAdapterError::InvalidConfig(format!(
            "HTTP MCP token must be at least {MIN_TOKEN_LEN} characters"
        )));
    }

    let cancellation = CancellationToken::new();
    let config =
        StreamableHttpServerConfig::default().with_cancellation_token(cancellation.clone());

    let service_tools = Arc::clone(&tools);
    let service_observer = Arc::clone(&observer);
    let service: StreamableHttpService<RemoteMcpServer, LocalSessionManager> =
        StreamableHttpService::new(
            move || {
                Ok(RemoteMcpServer::with_observer(
                    Arc::clone(&service_tools),
                    Arc::clone(&service_observer),
                ))
            },
            Default::default(),
            config,
        );

    let router =
        axum::Router::new()
            .nest_service("/mcp", service)
            .layer(middleware::from_fn_with_state(
                token.clone(),
                require_bearer,
            ));

    let listener =
        tokio::net::TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).await?;
    let address = listener.local_addr()?;
    let endpoint = format!("http://{address}/mcp");
    let shutdown = cancellation.clone();
    let handle = tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, router)
            .with_graceful_shutdown(async move { shutdown.cancelled_owned().await })
            .await
        {
            tracing::error!(%error, "HTTP MCP server stopped unexpectedly");
        }
    });

    info!(%endpoint, "HTTP MCP server listening");

    Ok(HttpMcpServer {
        endpoint,
        token,
        cancellation,
        handle: Some(handle),
    })
}

async fn require_bearer(State(expected): State<String>, request: Request, next: Next) -> Response {
    let supplied = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));

    if supplied.is_some_and(|supplied| supplied == expected) {
        return next.run(request).await;
    }

    debug!("rejected unauthenticated HTTP MCP request");
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Bearer")],
        "unauthorized",
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use remote_core::{
        AutoDeny, PermissionMode, PermissionService, StaticHostCatalog, ToolService, TrustedScope,
    };
    use remote_tools::SshTaskExecutor;
    use ssh_core::SshManager;
    use storage::{InMemoryTaskStore, TaskStore};
    use task_manager::{TaskManager, TaskManagerConfig};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    use super::*;

    #[test]
    fn generated_tokens_have_256_bits() {
        let token = generate_token();
        assert_eq!(token.len(), 64);
        assert!(token.chars().all(|character| character.is_ascii_hexdigit()));
        assert_ne!(token, generate_token());
    }

    #[tokio::test]
    async fn http_requires_bearer_and_initializes() {
        let catalog = StaticHostCatalog::empty().into_arc();
        let ssh = Arc::new(SshManager::new());
        let executor = Arc::new(SshTaskExecutor::new(Arc::clone(&ssh), Arc::clone(&catalog)));
        let store: Arc<dyn TaskStore> = Arc::new(InMemoryTaskStore::new());
        let tasks = Arc::new(TaskManager::new(
            executor,
            store,
            TaskManagerConfig::default(),
        ));
        let permissions = Arc::new(PermissionService::new(
            PermissionMode::ReadOnly,
            TrustedScope::default(),
            Arc::new(AutoDeny),
        ));
        let tools = Arc::new(ToolService::new(catalog, ssh, tasks, permissions));

        let token = "0123456789abcdef".to_owned();
        let server = start_http_mcp(tools, 0, Some(token.clone()))
            .await
            .expect("start HTTP MCP");
        let endpoint = server.endpoint().to_owned();
        let address = endpoint
            .strip_prefix("http://")
            .expect("http endpoint")
            .split('/')
            .next()
            .expect("authority")
            .to_owned();

        let unauthorized = raw_http(
            &address,
            &format!("GET /mcp HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"),
        )
        .await;
        assert!(unauthorized.starts_with("HTTP/1.1 401"), "{unauthorized}");

        let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1.0"}}}"#;
        let authorized = raw_http(
            &address,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        )
        .await;
        assert!(authorized.starts_with("HTTP/1.1 200"), "{authorized}");
        assert!(
            authorized.contains("remote-agent"),
            "initialize response did not contain server info: {authorized}"
        );

        let second_body = body.replace("\"id\":1", "\"id\":2");
        let reconnected = raw_http(
            &address,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{second_body}",
                second_body.len()
            ),
        )
        .await;
        assert!(reconnected.starts_with("HTTP/1.1 200"), "{reconnected}");
        assert!(
            reconnected.contains("remote-agent"),
            "second client initialize failed: {reconnected}"
        );

        server.shutdown().await;
    }

    async fn raw_http(address: &str, request: &str) -> String {
        let mut stream = TcpStream::connect(address).await.expect("connect");
        stream
            .write_all(request.as_bytes())
            .await
            .expect("write request");
        let mut response = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut response))
            .await
            .expect("response timeout")
            .expect("read response");
        String::from_utf8_lossy(&response).into_owned()
    }
}
