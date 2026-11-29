use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use clap::{Parser, ValueEnum};
use permission::PermissionMode;
use remote_core::{
    AutoDeny, PermissionService, RemoteCore, TrustedScope, default_hosts_path, load_host_catalog,
};
use storage::SqliteTaskStore;
use task_manager::TaskManagerConfig;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "remote-mcp",
    version,
    about = "Remote Agent MCP server",
    long_about = "Exposes configured SSH hosts as MCP tools over stdio or loopback HTTP. \
                  Remote operations are always mediated by the Remote Agent permission layer."
)]
struct Args {
    /// Hosts JSON file. Defaults to $REMOTE_AGENT_HOSTS_FILE or the user config directory.
    #[arg(long, env = "REMOTE_AGENT_HOSTS_FILE")]
    hosts: Option<PathBuf>,

    /// Permission mode for tool calls.
    #[arg(long, value_enum, default_value_t = PermissionModeArg::Confirm)]
    permission_mode: PermissionModeArg,

    /// Host identifiers allowed in Trusted mode. Repeat or comma-separate.
    #[arg(long = "trusted-host", value_delimiter = ',')]
    trusted_hosts: Vec<String>,

    /// Tool names allowed in Trusted mode. Repeat or comma-separate.
    #[arg(long = "trusted-tool", value_delimiter = ',')]
    trusted_tools: Vec<String>,

    /// Local filesystem roots allowed in Trusted mode. Repeat or comma-separate.
    #[arg(long = "trusted-local-root", value_delimiter = ',')]
    trusted_local_roots: Vec<PathBuf>,

    /// Remote absolute path roots allowed in Trusted mode. Repeat or comma-separate.
    #[arg(long = "trusted-remote-root", value_delimiter = ',')]
    trusted_remote_roots: Vec<String>,

    /// SQLite task database path. Defaults to the user data directory.
    #[arg(long, env = "REMOTE_AGENT_TASK_DB")]
    task_db: Option<PathBuf>,

    /// MCP transport.
    #[arg(long, value_enum, default_value_t = TransportArg::Stdio)]
    transport: TransportArg,

    /// Loopback HTTP port; 0 chooses an ephemeral port.
    #[arg(long, default_value_t = 0)]
    port: u16,

    /// HTTP bearer token. Defaults to a random 256-bit token.
    #[arg(long, env = "REMOTE_AGENT_MCP_TOKEN")]
    token: Option<String>,

    /// Maximum concurrently running remote commands.
    #[arg(long, default_value_t = 4)]
    max_concurrent_tasks: usize,

    /// Default command timeout in seconds.
    #[arg(long)]
    default_timeout_secs: Option<u64>,

    /// Default combined stdout + stderr retention limit.
    #[arg(long, default_value_t = 8 * 1024 * 1024)]
    max_output_bytes: usize,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum PermissionModeArg {
    ReadOnly,
    Confirm,
    Trusted,
}

impl PermissionModeArg {
    fn into_mode(self) -> PermissionMode {
        match self {
            Self::ReadOnly => PermissionMode::ReadOnly,
            Self::Confirm => PermissionMode::Confirm,
            Self::Trusted => PermissionMode::Trusted,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum TransportArg {
    Stdio,
    Http,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    init_tracing();
    run(args).await
}

async fn run(args: Args) -> anyhow::Result<()> {
    validate_args(&args)?;

    let hosts_path = args.hosts.clone().unwrap_or_else(default_hosts_path);
    let catalog = load_host_catalog(&hosts_path).with_context(|| {
        format!(
            "failed to load hosts from {} (create it or pass --hosts)",
            hosts_path.display()
        )
    })?;

    let task_db = args.task_db.clone().unwrap_or_else(default_task_db_path);
    ensure_parent(&task_db)?;
    let store = Arc::new(
        SqliteTaskStore::connect(&task_db)
            .await
            .with_context(|| format!("failed to open task database {}", task_db.display()))?,
    );

    let mode = args.permission_mode.into_mode();
    let trusted_scope = build_trusted_scope(&args);
    let permissions = Arc::new(PermissionService::new(
        mode,
        trusted_scope,
        Arc::new(AutoDeny),
    ));
    let task_config = TaskManagerConfig::new(
        args.max_concurrent_tasks,
        args.default_timeout_secs.map(Duration::from_secs),
        args.max_output_bytes,
    );
    let core = RemoteCore::new(Arc::new(catalog), store, permissions, task_config);

    tracing::info!(
        hosts = %hosts_path.display(),
        task_db = %task_db.display(),
        permission_mode = %mode,
        "remote-mcp starting"
    );

    match args.transport {
        TransportArg::Stdio => {
            mcp_adapter::serve_stdio(core.tools()).await?;
        }
        TransportArg::Http => {
            let server =
                mcp_adapter::start_http_mcp(core.tools(), args.port, args.token.clone()).await?;
            eprintln!("HTTP MCP endpoint: {}", server.endpoint());
            eprintln!("HTTP MCP bearer token: {}", server.token());
            tokio::signal::ctrl_c().await?;
            server.shutdown().await;
        }
    }

    Ok(())
}

fn validate_args(args: &Args) -> anyhow::Result<()> {
    if !(1..=64).contains(&args.max_concurrent_tasks) {
        bail!("--max-concurrent-tasks must be between 1 and 64");
    }
    if args.default_timeout_secs == Some(0) {
        bail!("--default-timeout-secs must be greater than zero");
    }
    if args.max_output_bytes == 0 {
        bail!("--max-output-bytes must be greater than zero");
    }
    if args.permission_mode.into_mode() == PermissionMode::Trusted && args.trusted_tools.is_empty()
    {
        bail!(
            "Trusted mode requires at least one --trusted-tool; \
             use --permission-mode confirm for interactive approval"
        );
    }

    Ok(())
}

fn build_trusted_scope(args: &Args) -> TrustedScope {
    let mut scope = TrustedScope::default();
    for host in &args.trusted_hosts {
        scope = scope.with_host(host.as_str());
    }
    for tool in &args.trusted_tools {
        scope = scope.with_tool(tool.as_str());
    }
    for root in &args.trusted_local_roots {
        scope = scope.with_local_root(root);
    }
    for root in &args.trusted_remote_roots {
        scope = scope.with_remote_root(root.as_str());
    }
    scope
}

fn default_task_db_path() -> PathBuf {
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
                .unwrap_or_else(|| PathBuf::from("."));
            home.join(".local").join("share")
        });
    data_home.join("remote-agent").join("tasks.db")
}

fn ensure_parent(path: &Path) -> anyhow::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    Ok(())
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
}
