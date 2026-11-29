use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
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

/// Lifecycle state of one Claude Code prompt run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRunStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

/// Claude output and metadata for one GUI prompt.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunView {
    /// Stable run identifier.
    pub id: String,
    /// Prompt submitted by the user.
    pub prompt: String,
    /// Current state.
    pub status: AgentRunStatus,
    /// Claude text output collected so far.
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

/// Runs the local Claude Code CLI against the embedded HTTP MCP server.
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

    /// Submits a prompt to Claude Code and starts streaming its output.
    pub async fn submit(
        &self,
        prompt: String,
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

        let claude = find_claude()?;
        let mcp_config = write_mcp_config(&self.app_data, &mcp_endpoint, &mcp_token)?;
        let mcp_config = mcp_config
            .to_str()
            .ok_or_else(|| "MCP config path is not valid UTF-8".to_owned())?
            .to_owned();
        let id = Uuid::new_v4().to_string();
        let view = AgentRunView {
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

        let mut command = Command::new(&claude);
        command
            .current_dir(&self.app_data)
            .arg("-p")
            .arg(&view.prompt)
            .args([
                "--output-format",
                "stream-json",
                "--verbose",
                "--no-session-persistence",
                "--mcp-config",
                &mcp_config,
                "--strict-mcp-config",
                "--tools",
                "",
                "--allowedTools",
            ])
            .args(ALLOWED_TOOLS)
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
            .env("MCP_TOOL_TIMEOUT", "600000")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                self.runs.lock().await.remove(&id);
                return Err(format!(
                    "failed to start Claude Code at {}: {error}",
                    claude.display()
                ));
            }
        };

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let (Some(stdout), Some(stderr)) = (stdout, stderr) else {
            let _ = child.kill().await;
            self.runs.lock().await.remove(&id);
            return Err("failed to capture Claude Code output".to_owned());
        };

        let app = self.app.clone();
        let state_for_stdout = Arc::clone(&state);
        let app_for_stdout = app.clone();
        let stdout_task = tokio::spawn(async move {
            read_stdout(stdout, state_for_stdout, app_for_stdout).await;
        });
        let stderr_task = tokio::spawn(read_stderr(stderr));

        tokio::spawn(async move {
            let outcome = tokio::select! {
                status = child.wait() => RunExit::Exited(status.ok()),
                _ = cancel.cancelled() => {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    RunExit::Cancelled
                }
            };

            let _ = stdout_task.await;
            let stderr_text = stderr_task.await.unwrap_or_default();
            let mut view = state.lock().await;
            if view.status == AgentRunStatus::Running {
                match outcome {
                    RunExit::Cancelled => {
                        view.status = AgentRunStatus::Cancelled;
                        view.error = Some("cancelled by user".to_owned());
                    }
                    RunExit::Exited(Some(status)) if !status.success() => {
                        view.status = AgentRunStatus::Failed;
                        view.error = Some(if stderr_text.trim().is_empty() {
                            format!("Claude Code exited with status {status}")
                        } else {
                            stderr_text.trim().to_owned()
                        });
                    }
                    RunExit::Exited(_) => {
                        view.status = AgentRunStatus::Completed;
                    }
                }
            }
            if view.finished_at_ms.is_none() {
                view.finished_at_ms = Some(now_ms());
            }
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

    /// Cancels a running Claude process.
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
            return Err("timed out waiting for Claude Code to stop".to_owned());
        }
        Ok(state.lock().await.clone())
    }
}

enum RunExit {
    Exited(Option<std::process::ExitStatus>),
    Cancelled,
}

enum ParsedEvent {
    Text(String),
    Final {
        output: Option<String>,
        error: Option<String>,
        success: bool,
    },
}

async fn read_stdout(stdout: ChildStdout, state: Arc<Mutex<AgentRunView>>, app: AppHandle) {
    let mut reader = BufReader::new(stdout);
    loop {
        let line = match next_line_bounded(&mut reader, MAX_STREAM_LINE_BYTES).await {
            Ok(Some(line)) => line,
            Ok(None) | Err(_) => break,
        };
        if line.is_empty() {
            continue;
        }
        let Some(event) = parse_event(&line) else {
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

async fn read_stderr(stderr: ChildStderr) -> String {
    let mut data = Vec::new();
    let _ = stderr
        .take(MAX_STDERR_BYTES as u64)
        .read_to_end(&mut data)
        .await;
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
