//! Tauri entry point and commands for the Remote Agent desktop app.

mod agent;
mod agent_runs;
mod approval;
mod hosts_state;
mod state;
mod task_recovery;
mod terminal;
mod token;

use agent_runs::{AgentProvider, AgentRunView, ExecutionMode};
use approval::{ApprovalRecord, PendingApproval};
use hosts_state::HostsSnapshot;
use remote_common::HostId;
use remote_core::{HostEntry, HostInfo};
use serde::Serialize;
use ssh_core::PtyOptions;
use state::{CoreState, McpStatus, build_state};
use tauri::{Manager, State};
use tracing_subscriber::EnvFilter;

/// Basic application and core information exposed to the frontend.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    name: &'static str,
    version: &'static str,
    core_version: &'static str,
}

#[tauri::command]
fn app_info() -> AppInfo {
    AppInfo {
        name: "Remote Agent",
        version: env!("CARGO_PKG_VERSION"),
        core_version: remote_core::version(),
    }
}

#[tauri::command]
async fn mcp_status(state: State<'_, CoreState>) -> Result<McpStatus, String> {
    Ok(state.mcp.lock().await.status())
}

#[tauri::command]
async fn rotate_mcp_token(state: State<'_, CoreState>) -> Result<McpStatus, String> {
    let tools = state.core.tools();
    state.mcp.lock().await.rotate(tools).await
}

#[tauri::command]
async fn restart_mcp(state: State<'_, CoreState>) -> Result<McpStatus, String> {
    let tools = state.core.tools();
    state.mcp.lock().await.restart(tools).await
}

#[tauri::command]
async fn hosts_snapshot(state: State<'_, CoreState>) -> Result<HostsSnapshot, String> {
    Ok(state.hosts.snapshot().await)
}

#[tauri::command]
async fn list_host_infos(state: State<'_, CoreState>) -> Result<Vec<HostInfo>, String> {
    Ok(state.hosts.host_infos(&state.core.ssh()).await)
}

#[tauri::command]
async fn save_host(entry: HostEntry, state: State<'_, CoreState>) -> Result<HostsSnapshot, String> {
    state.hosts.save_host(entry, &state.core.ssh()).await
}

#[tauri::command]
async fn delete_host(id: String, state: State<'_, CoreState>) -> Result<HostsSnapshot, String> {
    state.hosts.delete_host(&id, &state.core.ssh()).await
}

#[tauri::command]
async fn reload_hosts(state: State<'_, CoreState>) -> Result<HostsSnapshot, String> {
    state.hosts.reload().await
}

#[tauri::command]
async fn connect_host(id: String, state: State<'_, CoreState>) -> Result<HostInfo, String> {
    connect_host_inner(id, state.inner()).await
}

#[tauri::command]
async fn test_host(id: String, state: State<'_, CoreState>) -> Result<HostInfo, String> {
    connect_host_inner(id, state.inner()).await
}

#[tauri::command]
async fn disconnect_host(id: String, state: State<'_, CoreState>) -> Result<HostInfo, String> {
    let id = HostId::new(id);
    state
        .core
        .ssh()
        .disconnect(&id)
        .await
        .map_err(|error| error.to_string())?;
    let host = state
        .core
        .catalog()
        .get(&id)
        .ok_or_else(|| format!("host not found: {id}"))?;
    Ok(HostInfo::from_config(
        &host.config,
        ssh_core::ConnectionStatus::Disconnected,
    ))
}

#[tauri::command]
async fn submit_agent_prompt(
    prompt: String,
    provider: Option<AgentProvider>,
    execution_mode: Option<ExecutionMode>,
    working_directory: Option<String>,
    state: State<'_, CoreState>,
) -> Result<AgentRunView, String> {
    let status = state.mcp.lock().await.status();
    let endpoint = status
        .endpoint
        .ok_or_else(|| "HTTP MCP server is not running".to_owned())?;
    let token = status
        .token
        .ok_or_else(|| "MCP token is unavailable".to_owned())?;
    state
        .agents
        .submit(
            prompt,
            provider.unwrap_or_default(),
            execution_mode.unwrap_or_default(),
            working_directory,
            endpoint,
            token,
        )
        .await
}

#[tauri::command]
async fn list_agent_runs(state: State<'_, CoreState>) -> Result<Vec<AgentRunView>, String> {
    Ok(state.agents.list().await)
}

#[tauri::command]
async fn get_agent_run(
    run_id: String,
    state: State<'_, CoreState>,
) -> Result<Option<AgentRunView>, String> {
    Ok(state.agents.get(&run_id).await)
}

#[tauri::command]
async fn cancel_agent_run(
    run_id: String,
    state: State<'_, CoreState>,
) -> Result<AgentRunView, String> {
    state.agents.cancel(&run_id).await
}

#[tauri::command]
async fn open_terminal(
    host_id: String,
    cols: u32,
    rows: u32,
    state: State<'_, CoreState>,
) -> Result<String, String> {
    if !(1..=1000).contains(&cols) || !(1..=1000).contains(&rows) {
        return Err("terminal dimensions must be between 1 and 1000".to_owned());
    }

    let id = HostId::new(host_id);
    let host = state
        .core
        .catalog()
        .get(&id)
        .ok_or_else(|| format!("host not found: {id}"))?;
    let connection = state
        .core
        .ssh()
        .connect(host.config, host.options)
        .await
        .map_err(|error| error.to_string())?;
    let pty = connection
        .open_pty(PtyOptions::new("xterm-256color", cols, rows))
        .await
        .map_err(|error| error.to_string())?;
    Ok(state.terminals.register(pty).await)
}

#[tauri::command]
async fn pty_write(
    session_id: String,
    data: String,
    state: State<'_, CoreState>,
) -> Result<(), String> {
    if data.len() > 64 * 1024 {
        return Err("terminal input exceeds 64 KiB".to_owned());
    }
    state.terminals.write(&session_id, data.into_bytes()).await
}

#[tauri::command]
async fn pty_resize(
    session_id: String,
    cols: u32,
    rows: u32,
    state: State<'_, CoreState>,
) -> Result<(), String> {
    if !(1..=1000).contains(&cols) || !(1..=1000).contains(&rows) {
        return Err("terminal dimensions must be between 1 and 1000".to_owned());
    }
    state.terminals.resize(&session_id, cols, rows).await
}

#[tauri::command]
async fn close_terminal(session_id: String, state: State<'_, CoreState>) -> Result<bool, String> {
    Ok(state.terminals.close(&session_id).await)
}

#[tauri::command]
async fn list_pending_approvals(
    state: State<'_, CoreState>,
) -> Result<Vec<PendingApproval>, String> {
    Ok(state.approvals.list().await)
}

#[tauri::command]
async fn approval_history(state: State<'_, CoreState>) -> Result<Vec<ApprovalRecord>, String> {
    Ok(state.approvals.history().await)
}

#[tauri::command]
async fn resolve_approval(
    id: String,
    approved: bool,
    state: State<'_, CoreState>,
) -> Result<bool, String> {
    Ok(state.approvals.resolve(&id, approved).await)
}

async fn connect_host_inner(id: String, state: &CoreState) -> Result<HostInfo, String> {
    let id = HostId::new(id);
    let host = state
        .core
        .catalog()
        .get(&id)
        .ok_or_else(|| format!("host not found: {id}"))?;
    let config = host.config.clone();
    state
        .core
        .ssh()
        .connect(host.config, host.options)
        .await
        .map_err(|error| error.to_string())?;
    let status = state
        .core
        .ssh()
        .status(&id)
        .await
        .unwrap_or(ssh_core::ConnectionStatus::Connected);
    Ok(HostInfo::from_config(&config, status))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    init_tracing();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let state = tauri::async_runtime::block_on(build_state(app.handle().clone()))?;
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            mcp_status,
            rotate_mcp_token,
            restart_mcp,
            hosts_snapshot,
            list_host_infos,
            save_host,
            delete_host,
            reload_hosts,
            connect_host,
            test_host,
            disconnect_host,
            submit_agent_prompt,
            list_agent_runs,
            get_agent_run,
            cancel_agent_run,
            open_terminal,
            pty_write,
            pty_resize,
            close_terminal,
            list_pending_approvals,
            approval_history,
            resolve_approval
        ])
        .run(tauri::generate_context!())
        .expect("error while running Remote Agent");
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .try_init();
}
