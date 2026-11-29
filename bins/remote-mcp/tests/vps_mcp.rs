#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const HOST_ID: &str = "vps-m5-a";
const HOST_ID_B: &str = "vps-m5-b";

struct McpClient {
    child: Child,
    stdin: Option<ChildStdin>,
    responses: Receiver<Value>,
    next_id: i64,
}

impl McpClient {
    fn spawn(hosts: &str, local_root: &str, task_db: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_remote-mcp"))
            .args([
                "--hosts",
                hosts,
                "--permission-mode",
                "trusted",
                "--trusted-host",
                HOST_ID,
                "--trusted-host",
                HOST_ID_B,
                "--trusted-tool",
                "list_hosts",
                "--trusted-tool",
                "ssh_exec",
                "--trusted-tool",
                "get_task",
                "--trusted-tool",
                "cancel_task",
                "--trusted-tool",
                "ssh_upload",
                "--trusted-tool",
                "ssh_read_file",
                "--trusted-tool",
                "ssh_list_dir",
                "--trusted-tool",
                "ssh_download",
                "--trusted-local-root",
                local_root,
                "--trusted-remote-root",
                "/tmp",
                "--task-db",
                task_db,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn remote-mcp");

        let stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        let (sender, responses) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else {
                    break;
                };
                if let Ok(value) = serde_json::from_str::<Value>(&line) {
                    let _ = sender.send(value);
                }
            }
        });

        let mut client = Self {
            child,
            stdin: Some(stdin),
            responses,
            next_id: 0,
        };

        let initialized = client.request(
            "initialize",
            json!({
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": {"name": "m5-vps", "version": "1.0"}
            }),
        );
        assert!(
            initialized.get("result").is_some(),
            "initialize failed: {initialized}"
        );
        client.notify("notifications/initialized", json!({}));
        client
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }));
        self.read_until(id)
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        }));
    }

    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let (result, text) = self.call_result(tool, arguments);
        assert_ne!(
            result.get("isError"),
            Some(&json!(true)),
            "{tool} failed: {result}"
        );
        serde_json::from_str(&text).unwrap_or_else(|error| {
            panic!("{tool} returned invalid JSON ({error}): {text}");
        })
    }

    fn call_error(&mut self, tool: &str, arguments: Value) -> String {
        let (result, text) = self.call_result(tool, arguments);
        assert_eq!(
            result.get("isError"),
            Some(&json!(true)),
            "{tool} unexpectedly succeeded: {result}"
        );
        text
    }

    fn call_result(&mut self, tool: &str, arguments: Value) -> (Value, String) {
        let response = self.request("tools/call", json!({"name": tool, "arguments": arguments}));
        let result = response.get("result").unwrap_or_else(|| {
            panic!("{tool} missing result: {response}");
        });
        let text = result
            .get("content")
            .and_then(Value::as_array)
            .and_then(|content| content.first())
            .and_then(|content| content.get("text"))
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("{tool} returned no text: {result}"));
        (result.clone(), text.to_owned())
    }

    fn send(&mut self, message: Value) {
        let stdin = self.stdin.as_mut().expect("stdin still open");
        writeln!(stdin, "{message}").expect("write MCP message");
        stdin.flush().expect("flush MCP message");
    }

    fn read_until(&self, id: i64) -> Value {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let message = self
                .responses
                .recv_timeout(remaining)
                .unwrap_or_else(|_| panic!("timed out waiting for MCP response {id}"));
            if message.get("id") == Some(&json!(id)) {
                return message;
            }
        }
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn required_env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} must be set"))
}

fn write_hosts_config(path: &std::path::Path) {
    let mut auth = json!({
        "type": "private_key",
        "path": required_env("REMOTE_AGENT_SSH_KEY"),
    });
    if std::env::var_os("REMOTE_AGENT_SSH_KEY_PASSPHRASE").is_some() {
        auth["passphrase_env"] = json!("REMOTE_AGENT_SSH_KEY_PASSPHRASE");
    }

    let mut host_key = json!({"type": "known_hosts"});
    if let Ok(path) = std::env::var("REMOTE_AGENT_SSH_KNOWN_HOSTS") {
        host_key["path"] = json!(path);
    }

    let hostname = required_env("REMOTE_AGENT_SSH_HOST");
    let port = std::env::var("REMOTE_AGENT_SSH_PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(22);
    let username = required_env("REMOTE_AGENT_SSH_USER");
    let make_host = |id: &str, name: &str| {
        json!({
            "id": id,
            "name": name,
            "hostname": hostname,
            "port": port,
            "username": username,
            "auth": auth,
            "host_key": host_key,
            "connect_timeout_secs": 20,
            "keepalive_secs": 30,
            "keepalive_max": 3
        })
    };
    let hosts = json!({
        "hosts": [
            make_host(HOST_ID, "M5 VPS A"),
            make_host(HOST_ID_B, "M5 VPS B")
        ]
    });
    std::fs::write(
        path,
        serde_json::to_vec_pretty(&hosts).expect("serialize hosts"),
    )
    .expect("write hosts");
}

fn text_field(task: &Value, key: &str) -> String {
    task[key]["data"].as_str().unwrap_or_default().to_owned()
}

fn wait_for_task(client: &mut McpClient, task_id: &str, expected: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let task = client.call("get_task", json!({"task_id": task_id}));
        if task["status"].as_str() == Some(expected) {
            return task;
        }
        assert!(
            Instant::now() < deadline,
            "task {task_id} did not reach {expected}: {task}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
#[ignore = "requires REMOTE_AGENT_SSH_HOST/USER/KEY and a reachable SSH server"]
fn real_vps_mcp_acceptance() {
    let dir = tempfile::tempdir().expect("temp dir");
    let hosts_path = dir.path().join("hosts.json");
    let local_root = dir.path().join("local");
    let task_db = dir.path().join("tasks.db");
    std::fs::create_dir_all(&local_root).expect("local root");
    write_hosts_config(&hosts_path);

    let local_source = local_root.join("source.txt");
    std::fs::write(&local_source, b"m5-sftp-ok\n").expect("write local source");
    let remote_file = format!("/tmp/remote-agent-m5-{}.txt", std::process::id());
    let downloaded = local_root.join("downloaded.txt");

    let mut client = McpClient::spawn(
        hosts_path.to_str().expect("hosts path"),
        local_root.to_str().expect("local root"),
        task_db.to_str().expect("task db"),
    );

    let tools = client.request("tools/list", json!({}));
    assert_eq!(
        tools["result"]["tools"]
            .as_array()
            .expect("tools array")
            .len(),
        10
    );

    let hosts = client.call("list_hosts", json!({}));
    assert_eq!(hosts.as_array().expect("hosts array").len(), 2);

    let exec = client.call(
        "ssh_exec",
        json!({
            "host_id": HOST_ID,
            "command": "sh -c 'echo m5-stdout; echo m5-stderr >&2; exit 3'",
            "timeout_secs": 30
        }),
    );
    assert_eq!(exec["status"], json!("completed"));
    assert_eq!(exec["exit_status"], json!(3));
    assert!(text_field(&exec, "stdout").contains("m5-stdout"));
    assert!(text_field(&exec, "stderr").contains("m5-stderr"));

    let long = client.call(
        "ssh_exec",
        json!({
            "host_id": HOST_ID,
            "command": "sleep 30",
            "timeout_secs": 60,
            "wait": false
        }),
    );
    let long_id = long["task_id"].as_str().expect("long task id").to_owned();
    client.call("cancel_task", json!({"task_id": long_id}));
    let cancelled = wait_for_task(&mut client, &long_id, "cancelled");
    assert_eq!(cancelled["status"], json!("cancelled"));

    let first = client.call(
        "ssh_exec",
        json!({
            "host_id": HOST_ID,
            "command": "sh -c 'echo first; sleep 1; echo first-done'",
            "wait": false
        }),
    );
    let second = client.call(
        "ssh_exec",
        json!({
            "host_id": HOST_ID_B,
            "command": "sh -c 'echo second; sleep 1; echo second-done'",
            "wait": false
        }),
    );
    let first = wait_for_task(
        &mut client,
        first["task_id"].as_str().expect("first id"),
        "completed",
    );
    let second = wait_for_task(
        &mut client,
        second["task_id"].as_str().expect("second id"),
        "completed",
    );
    assert!(text_field(&first, "stdout").contains("first-done"));
    assert!(text_field(&second, "stdout").contains("second-done"));
    assert!(!text_field(&first, "stdout").contains("second-done"));

    let limited = client.call(
        "ssh_exec",
        json!({
            "host_id": HOST_ID,
            "command": "printf '0123456789'",
            "max_output_bytes": 4
        }),
    );
    assert_eq!(limited["truncated"], json!(true));
    assert_eq!(text_field(&limited, "stdout"), "0123");

    let missing_remote = client.call_error(
        "ssh_read_file",
        json!({"host_id": HOST_ID, "path": format!("{remote_file}.missing")}),
    );
    assert!(!missing_remote.is_empty());
    let denied_remote = client.call_error(
        "ssh_read_file",
        json!({"host_id": HOST_ID, "path": "/etc/passwd"}),
    );
    assert!(!denied_remote.is_empty());
    let missing_local = client.call_error(
        "ssh_upload",
        json!({
            "host_id": HOST_ID,
            "local_path": local_root.join("missing.txt"),
            "remote_path": remote_file
        }),
    );
    assert!(!missing_local.is_empty());

    let upload = client.call(
        "ssh_upload",
        json!({
            "host_id": HOST_ID,
            "local_path": local_source.to_str().expect("local source"),
            "remote_path": remote_file
        }),
    );
    assert_eq!(upload["bytes"], json!(11));

    let read = client.call(
        "ssh_read_file",
        json!({"host_id": HOST_ID, "path": remote_file}),
    );
    assert_eq!(read["content"]["encoding"], json!("utf8"));
    assert_eq!(read["content"]["data"], json!("m5-sftp-ok\n"));

    let listing = client.call("ssh_list_dir", json!({"host_id": HOST_ID, "path": "/tmp"}));
    let remote_name = remote_file.rsplit('/').next().expect("remote file name");
    assert!(
        listing["entries"]
            .as_array()
            .expect("entries")
            .iter()
            .any(|entry| entry["name"] == json!(remote_name))
    );

    let download = client.call(
        "ssh_download",
        json!({
            "host_id": HOST_ID,
            "remote_path": remote_file,
            "local_path": downloaded.to_str().expect("download target")
        }),
    );
    assert_eq!(download["bytes"], json!(11));
    assert_eq!(
        std::fs::read(&downloaded).expect("downloaded file"),
        b"m5-sftp-ok\n"
    );

    let cleanup = client.call(
        "ssh_exec",
        json!({
            "host_id": HOST_ID,
            "command": format!("rm -f {remote_file}"),
            "timeout_secs": 30
        }),
    );
    assert_eq!(cleanup["status"], json!("completed"));
    assert_eq!(cleanup["exit_status"], json!(0));
}
