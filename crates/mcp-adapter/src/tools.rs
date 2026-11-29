use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use remote_common::{HostId, TaskId};
use remote_core::{TaskView, ToolError, ToolName, ToolService};
use rmcp::model::{JsonObject, Tool, ToolAnnotations};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

const MAX_COMMAND_BYTES: usize = 64 * 1024;
const MAX_PATH_BYTES: usize = 4096;
const MAX_ID_BYTES: usize = 256;
const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

/// Executes MCP tool requests against the shared Remote Agent core.
pub struct ToolDispatcher {
    tools: Arc<ToolService>,
}

impl ToolDispatcher {
    /// Creates a dispatcher.
    #[must_use]
    pub fn new(tools: Arc<ToolService>) -> Self {
        Self { tools }
    }

    /// Returns all tool definitions in stable discovery order.
    #[must_use]
    pub fn definitions() -> Vec<Tool> {
        ToolName::ALL.into_iter().map(tool_definition).collect()
    }

    /// Dispatches one tool call. Tool failures are returned as structured
    /// tool-level errors, while malformed requests are protocol errors.
    pub async fn dispatch(
        &self,
        name: &str,
        arguments: Option<JsonObject>,
    ) -> Result<rmcp::model::CallToolResult, rmcp::ErrorData> {
        match name {
            "list_hosts" => {
                let _: EmptyInput = parse_args(name, arguments)?;
                self.value(self.tools.list_hosts().await)
            }
            "get_host_status" => {
                let input: HostInput = parse_args(name, arguments)?;
                self.value(
                    self.tools
                        .get_host_status(&HostId::new(input.host_id))
                        .await,
                )
            }
            "ssh_connect" => {
                let input: HostInput = parse_args(name, arguments)?;
                self.value(self.tools.connect(&HostId::new(input.host_id)).await)
            }
            "ssh_exec" => {
                let input: ExecInput = parse_args(name, arguments)?;
                let timeout = input.timeout_secs.map(Duration::from_secs);
                let task = self
                    .tools
                    .exec(
                        &HostId::new(input.host_id),
                        &input.command,
                        timeout,
                        input.max_output_bytes,
                        input.wait.unwrap_or(true),
                    )
                    .await;
                self.value(task.map(task_json))
            }
            "ssh_read_file" => {
                let input: PathInput = parse_args(name, arguments)?;
                let content = self
                    .tools
                    .read_file(&HostId::new(input.host_id), &input.path)
                    .await;
                self.value(content.map(|content| {
                    json!({
                        "path": content.path,
                        "content": encode_bytes(&content.bytes),
                    })
                }))
            }
            "ssh_list_dir" => {
                let input: PathInput = parse_args(name, arguments)?;
                let listing = self
                    .tools
                    .list_dir(&HostId::new(input.host_id), &input.path)
                    .await;
                self.value(listing.map(|listing| json!(listing)))
            }
            "ssh_upload" => {
                let input: UploadInput = parse_args(name, arguments)?;
                let result = self
                    .tools
                    .upload(
                        &HostId::new(input.host_id),
                        &PathBuf::from(input.local_path),
                        &input.remote_path,
                    )
                    .await;
                self.value(result.map(|result| json!(result)))
            }
            "ssh_download" => {
                let input: DownloadInput = parse_args(name, arguments)?;
                let result = self
                    .tools
                    .download(
                        &HostId::new(input.host_id),
                        &input.remote_path,
                        &PathBuf::from(input.local_path),
                    )
                    .await;
                self.value(result.map(|result| json!(result)))
            }
            "get_task" => {
                let input: TaskInput = parse_args(name, arguments)?;
                let task = self.tools.get_task(&TaskId::new(input.task_id)).await;
                self.value(task.map(task_json))
            }
            "cancel_task" => {
                let input: TaskInput = parse_args(name, arguments)?;
                let task = self.tools.cancel_task(&TaskId::new(input.task_id)).await;
                self.value(task.map(task_json))
            }
            unknown => Err(rmcp::ErrorData::new(
                rmcp::model::ErrorCode::METHOD_NOT_FOUND,
                format!("unknown tool: {unknown}"),
                None,
            )),
        }
    }

    fn value<T: serde::Serialize>(
        &self,
        result: Result<T, ToolError>,
    ) -> Result<rmcp::model::CallToolResult, rmcp::ErrorData> {
        match result {
            Ok(value) => {
                let value = serde_json::to_value(value).map_err(|error| {
                    rmcp::ErrorData::internal_error(
                        format!("failed to serialize tool output: {error}"),
                        None,
                    )
                })?;
                Ok(rmcp::model::CallToolResult::structured(value))
            }
            Err(error) => Ok(rmcp::model::CallToolResult::structured_error(json!({
                "error": error.to_string(),
                "error_type": tool_error_type(&error),
            }))),
        }
    }
}

fn tool_error_type(error: &ToolError) -> &'static str {
    match error {
        ToolError::HostNotFound(_) => "host_not_found",
        ToolError::Permission(_) => "permission_denied",
        ToolError::Ssh(_) => "ssh_error",
        ToolError::Task(_) => "task_error",
        ToolError::Storage(_) => "storage_error",
        ToolError::InvalidArgument(_) => "invalid_argument",
        ToolError::Io(_) => "io_error",
        _ => "tool_error",
    }
}

fn parse_args<T: DeserializeOwned>(
    tool: &str,
    arguments: Option<JsonObject>,
) -> Result<T, rmcp::ErrorData> {
    let value = arguments.map_or_else(|| Value::Object(JsonObject::new()), Value::Object);
    serde_json::from_value(value).map_err(|error| {
        rmcp::ErrorData::invalid_params(format!("invalid arguments for {tool}: {error}"), None)
    })
}

fn task_json(task: TaskView) -> Value {
    json!({
        "task_id": task.id.as_str(),
        "host_id": task.host_id.as_str(),
        "command": task.command,
        "status": task.status,
        "exit_status": task.exit_status,
        "timed_out": task.timed_out,
        "cancelled": task.cancelled,
        "truncated": task.truncated,
        "stdout": encode_bytes(&task.stdout),
        "stderr": encode_bytes(&task.stderr),
        "error": task.error,
        "created_at_ms": task.created_at_ms,
        "started_at_ms": task.started_at_ms,
        "finished_at_ms": task.finished_at_ms,
    })
}

fn encode_bytes(bytes: &[u8]) -> Value {
    match std::str::from_utf8(bytes) {
        Ok(text) => json!({
            "encoding": "utf8",
            "data": text,
            "bytes": bytes.len(),
        }),
        Err(_) => json!({
            "encoding": "base64",
            "data": base64::engine::general_purpose::STANDARD.encode(bytes),
            "bytes": bytes.len(),
        }),
    }
}

fn tool_definition(name: ToolName) -> Tool {
    let (description, properties, required, title) = match name {
        ToolName::ListHosts => (
            "List SSH hosts configured on this machine and their connection status.",
            json!({}),
            Vec::new(),
            "List hosts",
        ),
        ToolName::GetHostStatus => (
            "Return one configured SSH host and its current connection status.",
            json!({
                "host_id": id_property("Configured host identifier."),
            }),
            vec!["host_id"],
            "Get host status",
        ),
        ToolName::SshConnect => (
            "Open or reuse an authenticated SSH connection to a configured host.",
            json!({
                "host_id": id_property("Configured host identifier."),
            }),
            vec!["host_id"],
            "Connect to host",
        ),
        ToolName::SshExec => (
            "Run a shell command on a remote host. Waits for completion by default; use wait=false and get_task/cancel_task for long-running commands.",
            json!({
                "host_id": id_property("Configured host identifier."),
                "command": string_property(
                    "Shell command to execute on the remote host.",
                    1,
                    MAX_COMMAND_BYTES,
                ),
                "timeout_secs": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 86400,
                    "description": "Optional execution deadline in seconds."
                },
                "max_output_bytes": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_OUTPUT_BYTES,
                    "description": "Optional combined stdout/stderr retention limit."
                },
                "wait": {
                    "type": "boolean",
                    "default": true,
                    "description": "Wait for completion and return retained output. When false, return a task_id immediately."
                }
            }),
            vec!["host_id", "command"],
            "Execute command",
        ),
        ToolName::SshReadFile => (
            "Read a remote file up to 16 MiB. UTF-8 content is returned as text; binary content is base64-encoded.",
            json!({
                "host_id": id_property("Configured host identifier."),
                "path": string_property("Absolute or server-relative remote path.", 1, MAX_PATH_BYTES),
            }),
            vec!["host_id", "path"],
            "Read remote file",
        ),
        ToolName::SshListDir => (
            "List a remote directory.",
            json!({
                "host_id": id_property("Configured host identifier."),
                "path": string_property("Remote directory path.", 1, MAX_PATH_BYTES),
            }),
            vec!["host_id", "path"],
            "List remote directory",
        ),
        ToolName::SshUpload => (
            "Upload a local file from this machine to a remote host.",
            json!({
                "host_id": id_property("Configured host identifier."),
                "local_path": string_property("Local source file path on this machine.", 1, MAX_PATH_BYTES),
                "remote_path": string_property("Destination path on the remote host.", 1, MAX_PATH_BYTES),
            }),
            vec!["host_id", "local_path", "remote_path"],
            "Upload file",
        ),
        ToolName::SshDownload => (
            "Download a remote file to this machine.",
            json!({
                "host_id": id_property("Configured host identifier."),
                "remote_path": string_property("Source path on the remote host.", 1, MAX_PATH_BYTES),
                "local_path": string_property("Destination file path on this machine.", 1, MAX_PATH_BYTES),
            }),
            vec!["host_id", "remote_path", "local_path"],
            "Download file",
        ),
        ToolName::GetTask => (
            "Get task status and retained stdout/stderr. Use this to poll a task created with wait=false.",
            json!({
                "task_id": id_property("Task identifier returned by ssh_exec."),
            }),
            vec!["task_id"],
            "Get task",
        ),
        ToolName::CancelTask => (
            "Request cancellation of a running or pending task.",
            json!({
                "task_id": id_property("Task identifier returned by ssh_exec."),
            }),
            vec!["task_id"],
            "Cancel task",
        ),
    };

    Tool::new(
        name.as_str(),
        description,
        object_schema(properties, &required),
    )
    .with_title(title)
    .with_annotations(ToolAnnotations::new().read_only(name.read_only()))
}

fn object_schema(properties: Value, required: &[&str]) -> Arc<JsonObject> {
    let value = json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    });
    Arc::new(value.as_object().expect("tool schema is an object").clone())
}

fn id_property(description: &str) -> Value {
    string_property(description, 1, MAX_ID_BYTES)
}

fn string_property(description: &str, min_length: usize, max_length: usize) -> Value {
    json!({
        "type": "string",
        "minLength": min_length,
        "maxLength": max_length,
        "description": description,
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyInput {}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct HostInput {
    host_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExecInput {
    host_id: String,
    command: String,
    #[serde(default)]
    timeout_secs: Option<u64>,
    #[serde(default)]
    max_output_bytes: Option<usize>,
    #[serde(default)]
    wait: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PathInput {
    host_id: String,
    path: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct UploadInput {
    host_id: String,
    local_path: String,
    remote_path: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DownloadInput {
    host_id: String,
    remote_path: String,
    local_path: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskInput {
    task_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_has_a_unique_strict_schema() {
        let tools = ToolDispatcher::definitions();
        assert_eq!(tools.len(), ToolName::ALL.len());

        let mut names = Vec::new();
        for tool in tools {
            assert_eq!(tool.input_schema.get("type"), Some(&json!("object")));
            assert_eq!(
                tool.input_schema.get("additionalProperties"),
                Some(&json!(false))
            );
            assert!(tool.input_schema.get("required").is_some());
            names.push(tool.name.to_string());
        }

        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ToolName::ALL.len());
    }

    #[test]
    fn read_only_annotations_match_tool_metadata() {
        let tools = ToolDispatcher::definitions();
        for tool in tools {
            let expected = ToolName::ALL
                .into_iter()
                .find(|name| name.as_str() == tool.name)
                .expect("known tool")
                .read_only();
            assert_eq!(
                tool.annotations
                    .as_ref()
                    .and_then(|annotations| annotations.read_only_hint),
                Some(expected)
            );
        }
    }

    #[test]
    fn argument_parsing_rejects_unknown_fields() {
        let error = parse_args::<HostInput>(
            "get_host_status",
            Some(
                json!({"host_id": "host-1", "extra": true})
                    .as_object()
                    .expect("object")
                    .clone(),
            ),
        )
        .expect_err("unknown field");
        assert_eq!(error.code, rmcp::model::ErrorCode::INVALID_PARAMS);
    }

    #[test]
    fn byte_encoding_is_utf8_or_base64() {
        let text = encode_bytes(b"hello");
        assert_eq!(text["encoding"], "utf8");
        assert_eq!(text["data"], "hello");

        let binary = encode_bytes(&[0xff, 0xfe]);
        assert_eq!(binary["encoding"], "base64");
        assert_eq!(binary["data"], "//4=");
    }

    #[test]
    fn tool_error_types_are_stable() {
        let error = ToolError::HostNotFound(HostId::new("host-1"));
        assert_eq!(tool_error_type(&error), "host_not_found");
    }
}
