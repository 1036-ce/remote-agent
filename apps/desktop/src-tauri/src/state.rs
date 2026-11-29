use std::error::Error;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;

use mcp_adapter::{HttpMcpServer, ToolObserver, start_http_mcp_with_observer};
use remote_core::{
    HostCatalog, PermissionMode, PermissionService, RemoteCore, ToolService, TrustedScope,
    default_hosts_path,
};
use serde::Serialize;
use storage::SqliteTaskStore;
use task_manager::TaskManagerConfig;
use tauri::{AppHandle, Manager};
use tokio::sync::Mutex;
use tracing::{error, info, warn};

use crate::agent::TauriToolObserver;
use crate::agent_runs::AgentRunManager;
use crate::approval::ApprovalBroker;
use crate::hosts_state::HostConfigState;
use crate::task_recovery::recover_stale_tasks;
use crate::terminal::TerminalManager;
use crate::token::{self, McpToken};

/// Default HTTP MCP port. A stable endpoint lets external Agent configs
/// survive desktop restarts.
pub const DEFAULT_MCP_PORT: u16 = 18765;

/// Shared state exposed to Tauri commands and kept alive for the app lifetime.
pub struct CoreState {
    /// Core used by GUI commands.
    pub core: RemoteCore,
    /// Confirm-mode approval queue and in-memory history.
    pub approvals: ApprovalBroker,
    /// Editable hosts document and live dynamic catalog.
    pub hosts: HostConfigState,
    /// HTTP MCP endpoint, token, and restart state.
    pub mcp: Mutex<McpRuntime>,
    /// Claude Code prompt runs started from the Tasks page.
    pub agents: AgentRunManager,
    /// Interactive PTY sessions.
    pub terminals: TerminalManager,
}

/// Frontend view of the local MCP server.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpStatus {
    /// Full Streamable HTTP endpoint, when running.
    pub endpoint: Option<String>,
    /// Bearer token, when available.
    pub token: Option<String>,
    /// Active permission mode.
    pub permission_mode: String,
    /// Hosts configuration file used by the core.
    pub hosts_file: String,
    /// Requested or active port.
    pub port: u16,
    /// `environment`, `file`, or `unavailable`.
    pub token_source: String,
    /// Private token file path.
    pub token_file: String,
    /// Whether the UI may rotate the file-backed token.
    pub can_rotate: bool,
    /// Startup or runtime error.
    pub error: Option<String>,
}

/// Owns the HTTP MCP server and its persisted token.
pub struct McpRuntime {
    port: u16,
    app_data: PathBuf,
    permission_mode: PermissionMode,
    hosts_file: PathBuf,
    observer: Arc<dyn ToolObserver>,
    token: Option<McpToken>,
    endpoint: Option<String>,
    server: Option<HttpMcpServer>,
    error: Option<String>,
}

impl McpRuntime {
    /// Loads or creates the token and tries to start the fixed-port server.
    pub async fn start(
        app_data: PathBuf,
        port: u16,
        permission_mode: PermissionMode,
        hosts_file: PathBuf,
        tools: Arc<ToolService>,
        observer: Arc<dyn ToolObserver>,
    ) -> Self {
        let mut runtime = Self {
            port,
            app_data,
            permission_mode,
            hosts_file,
            observer,
            token: None,
            endpoint: None,
            server: None,
            error: None,
        };

        match token::load_or_create_token(&runtime.app_data) {
            Ok(token) => {
                runtime.token = Some(token);
                if let Err(error) = runtime.start_server(tools).await {
                    runtime.error = Some(error);
                }
            }
            Err(error) => {
                runtime.error = Some(error.to_string());
            }
        }

        runtime
    }

    /// Returns the current frontend status snapshot.
    #[must_use]
    pub fn status(&self) -> McpStatus {
        let token = self.token.as_ref();
        McpStatus {
            endpoint: self.endpoint.clone(),
            token: token.map(|token| token.value().to_owned()),
            permission_mode: self.permission_mode.as_str().to_owned(),
            hosts_file: self.hosts_file.display().to_string(),
            port: self.port,
            token_source: token
                .map_or("unavailable", |token| token.source().as_str())
                .to_owned(),
            token_file: token
                .map_or_else(
                    || token::token_path(&self.app_data),
                    |token| token.path().to_path_buf(),
                )
                .display()
                .to_string(),
            can_rotate: token.is_some_and(McpToken::can_rotate),
            error: self.error.clone(),
        }
    }

    /// Rotates the file-backed token and restarts the server on the same port.
    pub async fn rotate(&mut self, tools: Arc<ToolService>) -> Result<McpStatus, String> {
        if self.token.as_ref().is_some_and(|token| !token.can_rotate()) {
            return Err(
                "MCP token is controlled by REMOTE_AGENT_MCP_TOKEN; unset it to rotate the file token"
                    .to_owned(),
            );
        }

        self.stop_server().await;
        let token = token::rotate_token(&self.app_data).map_err(|error| error.to_string())?;
        self.token = Some(token);
        self.error = None;

        if let Err(error) = self.start_server(tools).await {
            self.error = Some(error.clone());
            return Err(error);
        }

        Ok(self.status())
    }

    /// Retries startup with the current environment or file token.
    pub async fn restart(&mut self, tools: Arc<ToolService>) -> Result<McpStatus, String> {
        self.stop_server().await;
        match token::load_or_create_token(&self.app_data) {
            Ok(token) => self.token = Some(token),
            Err(error) => {
                self.token = None;
                self.error = Some(error.to_string());
                return Err(error.to_string());
            }
        }

        self.error = None;
        if let Err(error) = self.start_server(tools).await {
            self.error = Some(error.clone());
            return Err(error);
        }

        Ok(self.status())
    }

    async fn start_server(&mut self, tools: Arc<ToolService>) -> Result<(), String> {
        let token = self
            .token
            .as_ref()
            .ok_or_else(|| "MCP token is unavailable".to_owned())?
            .value()
            .to_owned();
        let server =
            start_http_mcp_with_observer(tools, Arc::clone(&self.observer), self.port, Some(token))
                .await
                .map_err(|error| {
                    format!("failed to start HTTP MCP on port {}: {error}", self.port)
                })?;

        self.endpoint = Some(server.endpoint().to_owned());
        self.server = Some(server);
        self.error = None;
        Ok(())
    }

    async fn stop_server(&mut self) {
        self.endpoint = None;
        if let Some(server) = self.server.take() {
            server.shutdown().await;
        }
    }
}

/// Builds the core, host editor, task forwarding, and HTTP MCP runtime.
pub async fn build_state(app: AppHandle) -> Result<CoreState, Box<dyn Error>> {
    let app_data = app.path().app_data_dir()?;
    std::fs::create_dir_all(&app_data)?;
    token::ensure_private_dir(&app_data)?;

    let hosts_path = std::env::var_os("REMOTE_AGENT_HOSTS_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(default_hosts_path);
    let hosts = HostConfigState::load(hosts_path.clone());
    let host_snapshot = hosts.snapshot().await;
    if let Some(host_error) = &host_snapshot.error {
        error!(
            path = %hosts_path.display(),
            error = %host_error,
            "hosts file could not be loaded; host tools will be unavailable until it is fixed"
        );
    }

    let task_db = std::env::var_os("REMOTE_AGENT_TASK_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|| app_data.join("tasks.db"));
    if let Some(parent) = task_db.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let store = Arc::new(SqliteTaskStore::connect(&task_db).await?);
    match recover_stale_tasks(store.as_ref()).await {
        Ok(0) => {}
        Ok(recovered) => {
            warn!(
                recovered,
                "marked stale tasks as failed after previous exit"
            );
        }
        Err(error) => warn!(%error, "failed to recover stale task history"),
    }

    let mode = permission_mode_from_env();
    let scope = trusted_scope_from_env();
    if mode == PermissionMode::Trusted && scope.allowed_tools.is_empty() {
        warn!("Trusted mode has an empty tool scope; all tool calls will be denied");
    }

    let approvals = ApprovalBroker::new(app.clone());
    let permissions = Arc::new(PermissionService::new(
        mode,
        scope,
        Arc::new(approvals.clone()),
    ));
    let catalog: Arc<dyn HostCatalog> = hosts.catalog.clone();
    let core = RemoteCore::new(catalog, store, permissions, TaskManagerConfig::default());

    let port = mcp_port_from_env();
    let observer: Arc<dyn ToolObserver> = Arc::new(TauriToolObserver::new(app.clone()));
    let agents = AgentRunManager::new(app.clone(), app_data.clone());
    let mcp = McpRuntime::start(
        app_data,
        port,
        mode,
        hosts_path.clone(),
        core.tools(),
        observer,
    )
    .await;
    let status = mcp.status();
    if let Some(error) = &status.error {
        error!(%error, "HTTP MCP server is unavailable");
    } else {
        info!(
            endpoint = %status.endpoint.as_deref().unwrap_or_default(),
            permission_mode = %mode,
            hosts_file = %status.hosts_file,
            token_source = %status.token_source,
            "HTTP MCP server started"
        );
    }

    Ok(CoreState {
        core,
        approvals,
        hosts,
        mcp: Mutex::new(mcp),
        agents,
        terminals: TerminalManager::new(app.clone()),
    })
}

fn permission_mode_from_env() -> PermissionMode {
    match std::env::var("REMOTE_AGENT_PERMISSION_MODE") {
        Ok(value) => match PermissionMode::from_str(&value) {
            Ok(mode) => mode,
            Err(error) => {
                warn!(%error, "invalid REMOTE_AGENT_PERMISSION_MODE; using confirm");
                PermissionMode::Confirm
            }
        },
        Err(_) => PermissionMode::Confirm,
    }
}

fn trusted_scope_from_env() -> TrustedScope {
    let mut scope = TrustedScope::default();
    for host in env_list("REMOTE_AGENT_TRUSTED_HOSTS") {
        scope = scope.with_host(host.as_str());
    }
    for tool in env_list("REMOTE_AGENT_TRUSTED_TOOLS") {
        scope = scope.with_tool(tool.as_str());
    }
    for root in env_list("REMOTE_AGENT_TRUSTED_LOCAL_ROOTS") {
        scope = scope.with_local_root(PathBuf::from(root));
    }
    for root in env_list("REMOTE_AGENT_TRUSTED_REMOTE_ROOTS") {
        scope = scope.with_remote_root(root);
    }
    scope
}

fn env_list(name: &str) -> Vec<String> {
    std::env::var(name)
        .ok()
        .map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn mcp_port_from_env() -> u16 {
    match std::env::var("REMOTE_AGENT_MCP_PORT") {
        Ok(value) => match value.parse::<u16>() {
            Ok(port) => port,
            Err(error) => {
                warn!(%error, %value, "invalid REMOTE_AGENT_MCP_PORT; using default");
                DEFAULT_MCP_PORT
            }
        },
        Err(_) => DEFAULT_MCP_PORT,
    }
}
