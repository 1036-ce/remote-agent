use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::{ChildStderr, ChildStdout, Command};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const EVENT: &str = "agent-run-update";
const MAX_PROMPT_BYTES: usize = 32 * 1024;
const MAX_STDERR_BYTES: usize = 64 * 1024;
const MAX_STREAM_LINE_BYTES: usize = 4 * 1024 * 1024;
const MAX_TURNS: &str = "12";

/// Whether the task may use native local tools.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    #[default]
    RemoteOnly,
    NativeWorkspace,
    /// Explicit per-task authorization to run Codex without a local sandbox.
    NativeFullAccess,
}

const NATIVE_TOOLS: &[&str] = &["Read", "Glob", "Grep", "Edit", "Write", "Bash"];

fn working_directory(
    mode: ExecutionMode,
    directory: Option<String>,
    app_data: &Path,
) -> Result<PathBuf, String> {
    if mode == ExecutionMode::RemoteOnly {
        return Ok(app_data.to_owned());
    }
    let directory = directory
        .filter(|path| !path.trim().is_empty())
        .ok_or_else(|| "本机工作区模式需要选择工作目录".to_owned())?;
    let directory =
        std::fs::canonicalize(directory).map_err(|error| format!("无法访问工作目录: {error}"))?;
    if !directory.is_dir() {
        return Err("工作目录必须是目录".to_owned());
    }
    std::fs::read_dir(&directory).map_err(|error| format!("无法读取工作目录: {error}"))?;
    #[cfg(unix)]
    nix::unistd::access(&directory, nix::unistd::AccessFlags::X_OK)
        .map_err(|error| format!("无法进入工作目录: {error}"))?;
    Ok(directory)
}

fn stop_process_group(pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = pid.and_then(|pid| i32::try_from(pid).ok()) {
        let _ = nix::sys::signal::killpg(
            nix::unistd::Pid::from_raw(pid),
            nix::sys::signal::Signal::SIGKILL,
        );
    }
    #[cfg(not(unix))]
    let _ = pid;
}

/// Local CLI used for a prompt run.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentProvider {
    #[default]
    Claude,
    Codex,
}

impl AgentProvider {
    fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
        }
    }
}
const ALLOWED_TOOLS: &[&str] = &[
    "mcp__remote_agent__list_hosts",
    "mcp__remote_agent__get_host_status",
    "mcp__remote_agent__ssh_connect",
    "mcp__remote_agent__ssh_exec",
    "mcp__remote_agent__ssh_read_file",
    "mcp__remote_agent__ssh_list_dir",
    "mcp__remote_agent__ssh_upload",
    "mcp__remote_agent__ssh_download",
    "mcp__remote_agent__get_task",
    "mcp__remote_agent__cancel_task",
];

/// Lifecycle state of one local agent prompt run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRunStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

/// Agent output and metadata for one GUI prompt.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunView {
    /// Native tool authorization granted at submission.
    pub execution_mode: ExecutionMode,
    /// Canonical working directory used by the CLI.
    pub working_directory: String,
    /// CLI selected when submitting this run.
    pub provider: AgentProvider,
    /// Stable run identifier.
    pub id: String,
    /// Prompt submitted by the user.
    pub prompt: String,
    /// Current state.
    pub status: AgentRunStatus,
    /// Agent text output collected so far.
    pub output: String,
    /// Failure/cancellation message.
    pub error: Option<String>,
    /// Creation time as Unix milliseconds.
    pub created_at_ms: i64,
    /// Finish time as Unix milliseconds.
    pub finished_at_ms: Option<i64>,
}

struct RunHandle {
    view: Arc<Mutex<AgentRunView>>,
    cancel: CancellationToken,
    finished: CancellationToken,
}

/// Runs local agent CLIs against the embedded HTTP MCP server.
pub struct AgentRunManager {
    app: AppHandle,
    app_data: PathBuf,
    runs: Arc<Mutex<HashMap<String, RunHandle>>>,
}

impl AgentRunManager {
    /// Creates an empty agent run manager.
    #[must_use]
    pub fn new(app: AppHandle, app_data: PathBuf) -> Self {
        Self {
            app,
            app_data,
            runs: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Submits a prompt to the selected CLI and starts streaming its output.
    pub async fn submit(
        &self,
        prompt: String,
        provider: AgentProvider,
        execution_mode: ExecutionMode,
        directory: Option<String>,
        mcp_endpoint: String,
        mcp_token: String,
    ) -> Result<AgentRunView, String> {
        let prompt = prompt.trim().to_owned();
        if prompt.is_empty() {
            return Err("prompt must not be empty".to_owned());
        }
        if prompt.len() > MAX_PROMPT_BYTES {
            return Err(format!("prompt exceeds {MAX_PROMPT_BYTES} bytes"));
        }

        if execution_mode == ExecutionMode::NativeFullAccess && provider != AgentProvider::Codex {
            return Err("本机完全访问模式仅支持 Codex".to_owned());
        }
        let directory = working_directory(execution_mode, directory, &self.app_data)?;
        let directory_text = directory
            .to_str()
            .ok_or_else(|| "工作目录不是有效 UTF-8 路径".to_owned())?
            .to_owned();
        let binary = match provider {
            AgentProvider::Claude => find_claude()?,
            AgentProvider::Codex => find_codex()?,
        };
        let label = provider.label();
        let mcp_config = if provider == AgentProvider::Claude {
            Some(write_mcp_config(&self.app_data, &mcp_endpoint, &mcp_token)?)
        } else {
            None
        };
        let id = Uuid::new_v4().to_string();
        let view = AgentRunView {
            execution_mode,
            working_directory: directory_text,
            provider,
            id: id.clone(),
            prompt,
            status: AgentRunStatus::Running,
            output: String::new(),
            error: None,
            created_at_ms: now_ms(),
            finished_at_ms: None,
        };
        let state = Arc::new(Mutex::new(view.clone()));
        let cancel = CancellationToken::new();
        let finished = CancellationToken::new();

        self.runs.lock().await.insert(
            id.clone(),
            RunHandle {
                view: Arc::clone(&state),
                cancel: cancel.clone(),
                finished: finished.clone(),
            },
        );

        let mut command = Command::new(&binary);
        if provider == AgentProvider::Claude {
            let config = mcp_config
                .as_ref()
                .and_then(|path| path.to_str())
                .ok_or_else(|| "MCP config path is not valid UTF-8".to_owned())?;
            configure_claude(&mut command, &view.prompt, config, execution_mode);
        } else {
            if let Err(error) = configure_codex_mode(
                &mut command,
                &view.prompt,
                &mcp_endpoint,
                &mcp_token,
                execution_mode,
            ) {
                self.runs.lock().await.remove(&id);
                return Err(error);
            }
        }
        command
            .current_dir(&directory)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                self.runs.lock().await.remove(&id);
                return Err(format!(
                    "failed to start {label} at {}: {error}",
                    binary.display()
                ));
            }
        };

        let process_group = child.id();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let (Some(stdout), Some(stderr)) = (stdout, stderr) else {
            stop_process_group(process_group);
            let _ = child.kill().await;
            self.runs.lock().await.remove(&id);
            return Err(format!("failed to capture {label} output"));
        };

        let app = self.app.clone();
        let state_for_stdout = Arc::clone(&state);
        let app_for_stdout = app.clone();
        let token_for_stdout = mcp_token.clone();
        let stdout_task = tokio::spawn(async move {
            read_stdout(
                stdout,
                state_for_stdout,
                app_for_stdout,
                provider,
                &token_for_stdout,
            )
            .await;
        });
        let stderr_task = tokio::spawn(read_stderr(stderr));

        tokio::spawn(async move {
            let outcome = tokio::select! {
                status = child.wait() => RunExit::Exited(status.ok()),
                _ = cancel.cancelled() => {
                    stop_process_group(process_group);
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    RunExit::Cancelled
                }
            };

            // Descendants may otherwise retain the output pipes after CLI exit.
            stop_process_group(process_group);

            let _ = stdout_task.await;
            let stderr_text = stderr_task.await.unwrap_or_default();
            let mut view = state.lock().await;
            finish_run(&mut view, outcome, &stderr_text, label, &mcp_token);
            let snapshot = view.clone();
            drop(view);
            emit_update(&app, &snapshot);
            finished.cancel();
        });

        Ok(view)
    }

    /// Returns runs newest first.
    pub async fn list(&self) -> Vec<AgentRunView> {
        let mut views = Vec::new();
        {
            let runs = self.runs.lock().await;
            for handle in runs.values() {
                views.push(handle.view.lock().await.clone());
            }
        }
        views.sort_by(|left, right| {
            right
                .created_at_ms
                .cmp(&left.created_at_ms)
                .then_with(|| right.id.cmp(&left.id))
        });
        views
    }

    /// Returns one run.
    pub async fn get(&self, id: &str) -> Option<AgentRunView> {
        let runs = self.runs.lock().await;
        let handle = runs.get(id)?;
        Some(handle.view.lock().await.clone())
    }

    /// Cancels a running agent process.
    pub async fn cancel(&self, id: &str) -> Result<AgentRunView, String> {
        let (state, cancel, finished) = {
            let runs = self.runs.lock().await;
            let handle = runs
                .get(id)
                .ok_or_else(|| format!("agent run not found: {id}"))?;
            (
                Arc::clone(&handle.view),
                handle.cancel.clone(),
                handle.finished.clone(),
            )
        };

        {
            let mut view = state.lock().await;
            if view.status != AgentRunStatus::Running {
                return Ok(view.clone());
            }
            view.status = AgentRunStatus::Cancelled;
            view.error = Some("cancelled by user".to_owned());
            view.finished_at_ms = Some(now_ms());
            let snapshot = view.clone();
            drop(view);
            emit_update(&self.app, &snapshot);
        }

        cancel.cancel();
        if tokio::time::timeout(Duration::from_secs(10), finished.cancelled())
            .await
            .is_err()
        {
            return Err("timed out waiting for agent CLI to stop".to_owned());
        }
        Ok(state.lock().await.clone())
    }
}

enum RunExit {
    Exited(Option<std::process::ExitStatus>),
    Cancelled,
}

fn finish_run(
    view: &mut AgentRunView,
    outcome: RunExit,
    stderr_text: &str,
    label: &str,
    token: &str,
) {
    if view.status != AgentRunStatus::Cancelled {
        match outcome {
            RunExit::Cancelled => {
                view.status = AgentRunStatus::Cancelled;
                view.error = Some("cancelled by user".to_owned());
            }
            RunExit::Exited(Some(status)) if !status.success() => {
                view.status = AgentRunStatus::Failed;
                view.error = Some(if stderr_text.trim().is_empty() {
                    format!("{label} exited with status {status}")
                } else {
                    stderr_text.trim().replace(token, "[REDACTED]")
                });
            }
            RunExit::Exited(Some(_)) => {
                if view.status == AgentRunStatus::Running {
                    view.status = AgentRunStatus::Failed;
                    view.error = Some(format!("{label} exited without a final result"));
                }
            }
            RunExit::Exited(None) => {
                view.status = AgentRunStatus::Failed;
                view.error = Some(format!("failed to wait for {label}"));
            }
        }
    }
    if view.finished_at_ms.is_none() {
        view.finished_at_ms = Some(now_ms());
    }
}

enum ParsedEvent {
    Text(String),
    Final {
        output: Option<String>,
        error: Option<String>,
        success: bool,
    },
}

async fn read_stdout(
    stdout: ChildStdout,
    state: Arc<Mutex<AgentRunView>>,
    app: AppHandle,
    provider: AgentProvider,
    token: &str,
) {
    let mut reader = BufReader::new(stdout);
    loop {
        let line = match next_line_bounded(&mut reader, MAX_STREAM_LINE_BYTES).await {
            Ok(Some(line)) => line,
            Ok(None) | Err(_) => break,
        };
        if line.is_empty() {
            continue;
        }
        let line = line.replace(token, "[REDACTED]");
        let event = match provider {
            AgentProvider::Claude => parse_event(&line),
            AgentProvider::Codex => parse_codex_event(&line),
        };
        let Some(event) = event else {
            continue;
        };
        let mut view = state.lock().await;
        if view.status == AgentRunStatus::Cancelled {
            continue;
        }
        let changed = apply_event(&mut view, event);
        if !changed {
            continue;
        }
        let snapshot = view.clone();
        drop(view);
        emit_update(&app, &snapshot);
    }
}

/// Reads one newline-delimited JSON line without buffering unbounded tool
/// results into memory. Oversized lines are discarded and ignored by the
/// parser.
async fn next_line_bounded<R>(reader: &mut R, limit: usize) -> std::io::Result<Option<String>>
where
    R: AsyncBufRead + Unpin,
{
    let mut output = Vec::new();
    let mut oversized = false;
    loop {
        let (chunk, consumed, reached_newline) = {
            let available = reader.fill_buf().await?;
            if available.is_empty() {
                if output.is_empty() && !oversized {
                    return Ok(None);
                }
                break;
            }
            let newline = available.iter().position(|byte| *byte == b'\n');
            let (chunk, consumed) = match newline {
                Some(index) => (&available[..index], index + 1),
                None => (available, available.len()),
            };
            (chunk.to_vec(), consumed, newline.is_some())
        };

        if !oversized {
            if output.len() + chunk.len() > limit {
                oversized = true;
                output.clear();
            } else {
                output.extend_from_slice(&chunk);
            }
        }
        reader.consume(consumed);
        if reached_newline {
            break;
        }
    }

    if oversized {
        return Ok(Some(String::new()));
    }
    Ok(Some(String::from_utf8_lossy(&output).into_owned()))
}

async fn read_stderr(mut stderr: ChildStderr) -> String {
    let mut data = Vec::new();
    let mut buffer = [0; 8192];
    while let Ok(count) = stderr.read(&mut buffer).await {
        if count == 0 {
            break;
        }
        let retained = count.min(MAX_STDERR_BYTES.saturating_sub(data.len()));
        data.extend_from_slice(&buffer[..retained]);
    }
    String::from_utf8_lossy(&data).into_owned()
}

fn parse_event(line: &str) -> Option<ParsedEvent> {
    let value: Value = serde_json::from_str(line).ok()?;
    match value.get("type").and_then(Value::as_str)? {
        "assistant" => {
            let mut text = String::new();
            for block in value["message"]["content"].as_array()? {
                if block.get("type").and_then(Value::as_str) == Some("text")
                    && let Some(part) = block.get("text").and_then(Value::as_str)
                {
                    text.push_str(part);
                }
            }
            (!text.is_empty()).then_some(ParsedEvent::Text(text))
        }
        "result" => {
            let output = value
                .get("result")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .map(ToOwned::to_owned);
            let success = !value
                .get("is_error")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                && value.get("subtype").and_then(Value::as_str) == Some("success");
            let error = (!success).then(|| {
                output
                    .clone()
                    .unwrap_or_else(|| "Claude Code returned an error result".to_owned())
            });
            Some(ParsedEvent::Final {
                output,
                error,
                success,
            })
        }
        _ => None,
    }
}

fn apply_event(view: &mut AgentRunView, event: ParsedEvent) -> bool {
    match event {
        ParsedEvent::Text(text) => {
            if !view.output.is_empty() && !view.output.ends_with('\n') {
                view.output.push('\n');
            }
            view.output.push_str(&text);
            true
        }
        ParsedEvent::Final {
            output,
            error,
            success,
        } => {
            if let Some(output) = output {
                view.output = output;
            }
            view.status = if success {
                AgentRunStatus::Completed
            } else {
                AgentRunStatus::Failed
            };
            view.error = error;
            view.finished_at_ms = Some(now_ms());
            true
        }
    }
}

fn emit_update(app: &AppHandle, view: &AgentRunView) {
    if let Err(error) = app.emit(EVENT, view.clone()) {
        tracing::warn!(%error, "failed to emit agent run update");
    }
}

fn write_mcp_config(app_data: &Path, endpoint: &str, token: &str) -> Result<PathBuf, String> {
    let path = app_data.join("agent-mcp.json");
    let contents = serde_json::to_vec_pretty(&json!({
        "mcpServers": {
            "remote_agent": {
                "type": "http",
                "url": endpoint,
                "headers": {
                    "Authorization": format!("Bearer {token}")
                }
            }
        }
    }))
    .map_err(|error| format!("failed to serialize Claude MCP config: {error}"))?;

    let temporary = app_data.join("agent-mcp.json.tmp");
    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        std::io::Write::write_all(&mut file, &contents)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, &path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok::<(), std::io::Error>(())
    })();

    if let Err(error) = result {
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("failed to write Claude MCP config: {error}"));
    }
    Ok(path)
}

fn parse_codex_event(line: &str) -> Option<ParsedEvent> {
    let value: Value = serde_json::from_str(line).ok()?;
    match value["type"].as_str()? {
        "item.completed" if value["item"]["type"] == "agent_message" => Some(ParsedEvent::Text(
            value["item"]["text"].as_str()?.to_owned(),
        )),
        "turn.completed" => Some(ParsedEvent::Final {
            output: None,
            error: None,
            success: true,
        }),
        "turn.failed" | "error" => Some(ParsedEvent::Final {
            output: None,
            error: Some(
                value["error"]["message"]
                    .as_str()
                    .or_else(|| value["message"].as_str())
                    .unwrap_or("Codex returned an error")
                    .to_owned(),
            ),
            success: false,
        }),
        _ => None,
    }
}

// Copy only model/provider settings: user MCP servers, hooks and plugins must
// not become additional ways to perform operations outside Remote Core.
fn codex_model_overrides(contents: &str) -> Result<Vec<String>, String> {
    let config: toml::Table =
        toml::from_str(contents).map_err(|_| "failed to parse Codex config.toml".to_owned())?;
    let mut overrides = Vec::new();
    for key in [
        "model",
        "model_provider",
        "model_providers",
        "model_reasoning_effort",
        "model_reasoning_summary",
        "model_verbosity",
        "model_context_window",
        "model_auto_compact_token_limit",
    ] {
        if let Some(value) = config.get(key) {
            overrides.push(format!("{key}={value}"));
        }
    }
    Ok(overrides)
}

fn configure_claude(command: &mut Command, prompt: &str, config: &str, mode: ExecutionMode) {
    command
        .arg("-p")
        .arg(prompt)
        .args([
            "--output-format",
            "stream-json",
            "--verbose",
            "--no-session-persistence",
            "--mcp-config",
            config,
            "--strict-mcp-config",
            "--tools",
            if mode == ExecutionMode::NativeWorkspace {
                "Read,Glob,Grep,Edit,Write,Bash"
            } else {
                ""
            },
            "--allowedTools",
        ])
        .args(ALLOWED_TOOLS)
        .args(if mode == ExecutionMode::NativeWorkspace {
            NATIVE_TOOLS
        } else {
            &[]
        })
        .args([
            "--permission-mode",
            "dontAsk",
            "--permission-prompts",
            "none",
            "--max-turns",
            MAX_TURNS,
            "--setting-sources",
            "user",
        ])
        // Confirm approvals can legitimately take several minutes.
        .env("MCP_TOOL_TIMEOUT", "600000");
}

#[cfg(test)]
fn configure_codex(
    command: &mut Command,
    prompt: &str,
    endpoint: &str,
    token: &str,
) -> Result<(), String> {
    configure_codex_mode(command, prompt, endpoint, token, ExecutionMode::RemoteOnly)
}

fn configure_codex_mode(
    command: &mut Command,
    prompt: &str,
    endpoint: &str,
    token: &str,
    mode: ExecutionMode,
) -> Result<(), String> {
    command.args([
        "exec",
        "--json",
        "--ephemeral",
        "--skip-git-repo-check",
        "--ignore-user-config",
        "--ignore-rules",
        "--sandbox",
        match mode {
            ExecutionMode::RemoteOnly => "read-only",
            ExecutionMode::NativeWorkspace => "workspace-write",
            ExecutionMode::NativeFullAccess => "danger-full-access",
        },
        "--color",
        "never",
    ]);
    let home = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".codex")));
    if let Some(home) = home {
        match std::fs::read_to_string(home.join("config.toml")) {
            Ok(contents) => {
                for value in codex_model_overrides(&contents)? {
                    command.args(["-c", &value]);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("failed to read Codex config.toml".to_owned()),
        }
    }
    for feature in [
        "shell_tool",
        "view_image",
        "apps",
        "plugins",
        "hooks",
        "multi_agent",
        "multi_agent_v2",
        "browser_use",
        "computer_use",
    ] {
        if mode != ExecutionMode::RemoteOnly && matches!(feature, "shell_tool" | "view_image") {
            command.args(["--enable", feature]);
            continue;
        }
        command.args(["--disable", feature]);
    }
    for setting in [
        "approval_policy=\"never\"".to_owned(),
        "web_search=\"disabled\"".to_owned(),
        "project_doc_max_bytes=0".to_owned(),
        format!(
            "mcp_servers.remote_agent.url={}",
            toml::Value::String(endpoint.to_owned())
        ),
        "mcp_servers.remote_agent.bearer_token_env_var=\"REMOTE_AGENT_MCP_TOKEN\"".to_owned(),
        "mcp_servers.remote_agent.tool_timeout_sec=600".to_owned(),
        // Remote Core owns approval; Codex must forward mutating calls to it.
        "mcp_servers.remote_agent.default_tools_approval_mode=\"approve\"".to_owned(),
        "mcp_servers.remote_agent.required=true".to_owned(),
        format!(
            "mcp_servers.remote_agent.enabled_tools={}",
            toml::Value::Array(
                ALLOWED_TOOLS
                    .iter()
                    .map(|name| toml::Value::String(
                        name.trim_start_matches("mcp__remote_agent__").to_owned()
                    ))
                    .collect()
            )
        ),
    ] {
        command.args(["-c", &setting]);
    }
    command
        .env("REMOTE_AGENT_MCP_TOKEN", token)
        .arg("--")
        .arg(prompt);
    Ok(())
}

fn find_codex() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("REMOTE_AGENT_CODEX_BIN") {
        let path = PathBuf::from(path);
        return path
            .is_file()
            .then_some(path)
            .ok_or_else(|| "REMOTE_AGENT_CODEX_BIN does not point to a file".to_owned());
    }
    let mut candidates: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths)
                .map(|dir| dir.join(if cfg!(windows) { "codex.exe" } else { "codex" }))
                .collect()
        })
        .unwrap_or_default();
    if let Some(home) = std::env::var_os("HOME") {
        candidates.push(PathBuf::from(home).join(".local/bin/codex"));
    }
    candidates.extend([
        PathBuf::from("/usr/local/bin/codex"),
        PathBuf::from("/usr/bin/codex"),
    ]);
    candidates
        .into_iter()
        .find(|path| path.is_file())
        .ok_or_else(|| {
            "Codex CLI not found. Install `codex` or set REMOTE_AGENT_CODEX_BIN.".to_owned()
        })
}

fn find_claude() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("REMOTE_AGENT_CLAUDE_BIN") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Ok(path);
        }
        return Err(format!(
            "REMOTE_AGENT_CLAUDE_BIN does not point to a file: {}",
            path.display()
        ));
    }

    let mut candidates = Vec::new();
    if let Some(paths) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&paths) {
            candidates.push(directory.join("claude"));
            #[cfg(windows)]
            candidates.push(directory.join("claude.exe"));
        }
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from));
    if let Some(home) = home {
        candidates.push(home.join(".local/bin/claude"));
        candidates.push(home.join(".claude/local/claude"));
    }
    candidates.push(PathBuf::from("/usr/local/bin/claude"));
    candidates.push(PathBuf::from("/usr/bin/claude"));

    candidates
        .into_iter()
        .find(|path| path.is_file())
        .ok_or_else(|| {
            "Claude Code CLI not found. Install `claude` or set REMOTE_AGENT_CLAUDE_BIN.".to_owned()
        })
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn running_view() -> AgentRunView {
        AgentRunView {
            execution_mode: ExecutionMode::RemoteOnly,
            working_directory: "/tmp".to_owned(),
            provider: AgentProvider::Claude,
            id: "run".to_owned(),
            prompt: "prompt".to_owned(),
            status: AgentRunStatus::Running,
            output: String::new(),
            error: None,
            created_at_ms: 1,
            finished_at_ms: None,
        }
    }

    #[test]
    fn validates_native_workspace_and_compatible_defaults() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("workspace with spaces");
        std::fs::create_dir(&root).unwrap();
        assert_eq!(
            working_directory(ExecutionMode::RemoteOnly, None, temp.path()).unwrap(),
            temp.path()
        );
        assert!(working_directory(ExecutionMode::NativeWorkspace, None, temp.path()).is_err());
        assert!(
            working_directory(ExecutionMode::NativeWorkspace, Some("".into()), temp.path())
                .is_err()
        );
        assert!(
            working_directory(
                ExecutionMode::NativeWorkspace,
                Some(root.join("missing").to_string_lossy().into()),
                temp.path()
            )
            .is_err()
        );
        assert_eq!(
            working_directory(
                ExecutionMode::NativeWorkspace,
                Some(root.to_string_lossy().into()),
                temp.path()
            )
            .unwrap(),
            root.canonicalize().unwrap()
        );
        let file = root.join("file");
        std::fs::write(&file, "data").unwrap();
        assert!(
            working_directory(
                ExecutionMode::NativeWorkspace,
                Some(file.to_string_lossy().into()),
                temp.path()
            )
            .is_err()
        );
        assert!(serde_json::from_str::<ExecutionMode>("\"unknown\"").is_err());
        assert_eq!(ExecutionMode::default(), ExecutionMode::RemoteOnly);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o600)).unwrap();
            let denied = working_directory(
                ExecutionMode::NativeWorkspace,
                Some(root.to_string_lossy().into()),
                temp.path(),
            );
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
            if !nix::unistd::Uid::effective().is_root() {
                assert!(denied.is_err());
            }
        }
    }

    #[test]
    fn native_tools_are_only_enabled_for_authorized_mode() {
        for mode in [ExecutionMode::RemoteOnly, ExecutionMode::NativeWorkspace] {
            let mut command = Command::new("claude");
            configure_claude(&mut command, "prompt", "/tmp/mcp.json", mode);
            let args: Vec<_> = command
                .as_std()
                .get_args()
                .map(|s| s.to_string_lossy().into_owned())
                .collect();
            let native = mode == ExecutionMode::NativeWorkspace;
            assert_eq!(args.contains(&"Bash".to_owned()), native);
            assert_eq!(
                args.contains(&"Read,Glob,Grep,Edit,Write,Bash".to_owned()),
                native
            );
            assert!(args.contains(&"dontAsk".to_owned()));
            assert!(args.contains(&"mcp__remote_agent__ssh_exec".to_owned()));
            let mut command = Command::new("codex");
            configure_codex_mode(
                &mut command,
                "prompt",
                "http://localhost/mcp",
                "secret",
                mode,
            )
            .unwrap();
            let args: Vec<_> = command
                .as_std()
                .get_args()
                .map(|s| s.to_string_lossy().into_owned())
                .collect();
            assert!(
                args.contains(
                    &if native {
                        "workspace-write"
                    } else {
                        "read-only"
                    }
                    .to_owned()
                )
            );
            assert!(
                args.windows(2)
                    .any(|p| p == [if native { "--enable" } else { "--disable" }, "shell_tool"])
            );
            assert!(!args.iter().any(|s| s.contains("bypass")));
        }
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn stopping_group_closes_descendant_output_pipes() {
        let mut command = Command::new("sh");
        command
            .args(["-c", "sleep 60 & echo ready; wait"])
            .process_group(0)
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().unwrap();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        assert_eq!(
            next_line_bounded(&mut reader, 100)
                .await
                .unwrap()
                .as_deref(),
            Some("ready")
        );
        stop_process_group(child.id());
        assert!(!child.wait().await.unwrap().success());
        assert!(
            tokio::time::timeout(Duration::from_secs(2), next_line_bounded(&mut reader, 100))
                .await
                .unwrap()
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn full_access_is_explicit_and_keeps_remote_mcp_policy() {
        let mode: ExecutionMode = serde_json::from_str("\"native_full_access\"").unwrap();
        assert_ne!(ExecutionMode::default(), mode);
        assert!(working_directory(mode, None, Path::new("/tmp")).is_err());
        let mut command = Command::new("codex");
        configure_codex_mode(
            &mut command,
            "prompt",
            "http://localhost/mcp",
            "secret",
            mode,
        )
        .unwrap();
        let args: Vec<_> = command
            .as_std()
            .get_args()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert!(
            args.windows(2)
                .any(|p| p == ["--sandbox", "danger-full-access"])
        );
        assert!(args.windows(2).any(|p| p == ["--enable", "shell_tool"]));
        assert!(args.contains(&"approval_policy=\"never\"".to_owned()));
        assert!(args.contains(
            &"mcp_servers.remote_agent.default_tools_approval_mode=\"approve\"".to_owned()
        ));
        assert!(!args.contains(&"workspace-write".to_owned()));
        assert!(!args.contains(&"read-only".to_owned()));
        assert!(!args.join(" ").contains("secret"));
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn concurrent_tasks_keep_separate_working_directories() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let run = |path: PathBuf| async move {
            Command::new("sh")
                .args(["-c", "printf marker > result; pwd"])
                .current_dir(path)
                .output()
                .await
                .unwrap()
        };
        let (left, right) = tokio::join!(run(a.path().to_owned()), run(b.path().to_owned()));
        assert_eq!(
            String::from_utf8(left.stdout).unwrap().trim(),
            a.path().to_str().unwrap()
        );
        assert_eq!(
            String::from_utf8(right.stdout).unwrap().trim(),
            b.path().to_str().unwrap()
        );
        assert!(a.path().join("result").is_file());
        assert!(b.path().join("result").is_file());
    }

    #[test]
    #[cfg(unix)]
    fn process_failure_overrides_success_and_preserves_cancellation() {
        use std::os::unix::process::ExitStatusExt;
        let mut view = running_view();
        view.status = AgentRunStatus::Completed;
        finish_run(
            &mut view,
            RunExit::Exited(Some(std::process::ExitStatus::from_raw(256))),
            "bad secret",
            "Codex",
            "secret",
        );
        assert_eq!(view.status, AgentRunStatus::Failed);
        assert_eq!(view.error.as_deref(), Some("bad [REDACTED]"));
        let mut view = running_view();
        finish_run(
            &mut view,
            RunExit::Exited(Some(std::process::ExitStatus::from_raw(0))),
            "",
            "Codex",
            "secret",
        );
        assert_eq!(view.status, AgentRunStatus::Failed);
        assert!(view.error.unwrap().contains("without a final result"));
        let mut view = running_view();
        finish_run(&mut view, RunExit::Cancelled, "", "Codex", "secret");
        finish_run(&mut view, RunExit::Exited(None), "", "Codex", "secret");
        assert_eq!(view.status, AgentRunStatus::Cancelled);
    }

    #[test]
    fn codex_events_keep_messages_and_finish() {
        let mut view = running_view();
        for line in [
            r#"{"type":"item.completed","item":{"type":"agent_message","text":"first"}}"#,
            r#"{"type":"item.completed","item":{"type":"agent_message","text":"second"}}"#,
            r#"{"type":"turn.completed","usage":{}}"#,
        ] {
            apply_event(&mut view, parse_codex_event(line).unwrap());
        }
        assert_eq!(view.output, "first\nsecond");
        assert_eq!(view.status, AgentRunStatus::Completed);
        assert!(view.finished_at_ms.is_some());
        for line in [
            r#"{"type":"turn.failed","error":{"message":"unauthorized"}}"#,
            r#"{"type":"error","message":"unauthorized"}"#,
        ] {
            apply_event(&mut view, parse_codex_event(line).unwrap());
            assert_eq!(view.status, AgentRunStatus::Failed);
            assert_eq!(view.error.as_deref(), Some("unauthorized"));
        }
        for line in [
            "broken",
            "{}",
            r#"{"type":"thread.started"}"#,
            r#"{"type":"item.completed","item":{"type":"mcp_tool_call"}}"#,
        ] {
            assert!(parse_codex_event(line).is_none());
        }
    }

    #[test]
    fn codex_inherits_only_model_configuration() {
        let overrides = codex_model_overrides(
            r#"
model = "custom-model"
model_provider = "custom"
[model_providers.custom]
name = "Custom"
base_url = "https://example.com/v1"
env_key = "CUSTOM_API_KEY"
[mcp_servers.other]
command = "unwanted"
[features]
hooks = true
"#,
        )
        .unwrap();
        assert_eq!(overrides.len(), 3);
        assert!(
            overrides
                .iter()
                .any(|value| value.contains("https://example.com/v1"))
        );
        assert!(
            !overrides
                .iter()
                .any(|value| value.contains("unwanted") || value.contains("hooks"))
        );
        for value in overrides {
            assert!(toml::from_str::<toml::Table>(&value).is_ok(), "{value}");
        }
    }

    #[test]
    fn codex_command_keeps_token_out_of_arguments() {
        let mut command = Command::new("codex");
        configure_codex(
            &mut command,
            "--prompt",
            "http://127.0.0.1:18765/mcp",
            "secret-token",
        )
        .unwrap();
        let command = command.as_std();
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(!args.join(" ").contains("secret-token"));
        assert!(args.contains(&"--ignore-user-config".to_owned()));
        assert!(args.contains(&"shell_tool".to_owned()));
        assert!(args.contains(
            &"mcp_servers.remote_agent.default_tools_approval_mode=\"approve\"".to_owned()
        ));
        assert_eq!(&args[args.len() - 2..], &["--", "--prompt"]);
        assert!(
            command
                .get_envs()
                .any(|(key, value)| key == "REMOTE_AGENT_MCP_TOKEN"
                    && value == Some(std::ffi::OsStr::new("secret-token")))
        );
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn mock_codex_process_streams_messages_and_receives_auth() {
        let directory = tempfile::tempdir().unwrap();
        let script = directory.path().join("mock-codex");
        std::fs::write(&script, r#"#!/bin/sh
test "$REMOTE_AGENT_MCP_TOKEN" = "test-token" || exit 9
printf '%s\n' '{"type":"item.completed","item":{"type":"agent_message","text":"mock output"}}' '{"type":"turn.completed"}'
"#).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut command = Command::new(&script);
        configure_codex(
            &mut command,
            "test prompt",
            "http://127.0.0.1:18765/mcp",
            "test-token",
        )
        .unwrap();
        let output = command.output().await.unwrap();
        assert!(output.status.success());
        let mut view = running_view();
        for line in String::from_utf8(output.stdout).unwrap().lines() {
            apply_event(&mut view, parse_codex_event(line).unwrap());
        }
        assert_eq!(view.output, "mock output");
        assert_eq!(view.status, AgentRunStatus::Completed);
    }

    #[tokio::test]
    #[ignore = "requires installed Codex CLI 0.172.0 or compatible"]
    async fn real_codex_rejects_unavailable_required_mcp() {
        let directory = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
        drop(listener);
        let mut command = Command::new(find_codex().unwrap());
        configure_codex(&mut command, "List remote hosts", &endpoint, "test-token").unwrap();
        command.current_dir(directory.path()).kill_on_drop(true);
        let output = tokio::time::timeout(Duration::from_secs(30), command.output())
            .await
            .unwrap()
            .unwrap();
        assert!(!output.status.success());
        let diagnostic = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(diagnostic.contains("remote_agent"), "{diagnostic}");
        assert!(!diagnostic.contains("unexpected argument"), "{diagnostic}");
        assert!(!diagnostic.contains("test-token"));
    }

    #[test]
    fn parses_assistant_text_blocks() {
        let event = parse_event(
            r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"ignore"},{"type":"text","text":"hello"},{"type":"text","text":" world"}]}}"#,
        );
        match event {
            Some(ParsedEvent::Text(text)) => assert_eq!(text, "hello world"),
            _ => panic!("expected assistant text"),
        }
    }

    #[test]
    fn ignores_non_text_assistant_messages() {
        assert!(parse_event(
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"ssh_exec","input":{}}]}}"#
        ).is_none());
    }

    #[test]
    fn parses_successful_result() {
        match parse_event(
            r#"{"type":"result","subtype":"success","is_error":false,"result":"root"}"#,
        ) {
            Some(ParsedEvent::Final {
                output,
                error,
                success,
            }) => {
                assert_eq!(output.as_deref(), Some("root"));
                assert!(error.is_none());
                assert!(success);
            }
            _ => panic!("expected final result"),
        }
    }

    #[test]
    fn parses_error_result() {
        match parse_event(
            r#"{"type":"result","subtype":"error_max_turns","is_error":true,"result":"too many turns"}"#,
        ) {
            Some(ParsedEvent::Final { error, success, .. }) => {
                assert_eq!(error.as_deref(), Some("too many turns"));
                assert!(!success);
            }
            _ => panic!("expected final result"),
        }
    }

    #[test]
    fn applies_output_and_final_status() {
        let mut view = running_view();
        assert!(apply_event(
            &mut view,
            ParsedEvent::Text("first".to_owned())
        ));
        assert!(apply_event(
            &mut view,
            ParsedEvent::Text("second".to_owned())
        ));
        assert_eq!(view.output, "first\nsecond");

        assert!(apply_event(
            &mut view,
            ParsedEvent::Final {
                output: Some("final".to_owned()),
                error: None,
                success: true,
            },
        ));
        assert_eq!(view.status, AgentRunStatus::Completed);
        assert_eq!(view.output, "final");
        assert!(view.finished_at_ms.is_some());
    }

    #[test]
    fn writes_private_mcp_config() {
        let directory = tempfile::tempdir().unwrap();
        let path =
            write_mcp_config(directory.path(), "http://127.0.0.1:18765/mcp", "test-token").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            config["mcpServers"]["remote_agent"]["url"],
            "http://127.0.0.1:18765/mcp"
        );
        assert_eq!(
            config["mcpServers"]["remote_agent"]["headers"]["Authorization"],
            "Bearer test-token"
        );
    }

    #[tokio::test]
    async fn bounded_line_reader_discards_oversized_json() {
        let data = b"{\"type\":\"assistant\",\"message\":\"too long\"}\n{\"type\":\"result\"}\n";
        let mut reader = BufReader::new(&data[..]);
        let first = next_line_bounded(&mut reader, 32).await.unwrap();
        assert_eq!(first.as_deref(), Some(""));
        let second = next_line_bounded(&mut reader, 32).await.unwrap();
        assert_eq!(second.as_deref(), Some("{\"type\":\"result\"}"));
        assert!(next_line_bounded(&mut reader, 32).await.unwrap().is_none());
    }
}
