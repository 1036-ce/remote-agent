use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

#[test]
fn stdio_discovers_tools_and_lists_hosts() {
    let dir = tempfile::tempdir().expect("temp dir");
    let hosts_path = dir.path().join("hosts.json");
    let task_db = dir.path().join("tasks.db");
    std::fs::write(&hosts_path, r#"{"hosts":[]}"#).expect("write hosts");

    let mut child = Command::new(env!("CARGO_BIN_EXE_remote-mcp"))
        .args([
            "--hosts",
            hosts_path.to_str().expect("hosts path"),
            "--permission-mode",
            "trusted",
            "--trusted-tool",
            "list_hosts",
            "--task-db",
            task_db.to_str().expect("task db path"),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn remote-mcp");

    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let (sender, receiver) = mpsc::channel();

    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else {
                break;
            };
            if let Ok(value) = serde_json::from_str::<Value>(&line) {
                let _ = sender.send(value);
            }
        }
    });

    write_message(
        &mut stdin,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": {"name": "remote-mcp-test", "version": "1.0"}
            }
        }),
    );
    let initialize = read_response(&receiver, 1);
    assert_eq!(
        initialize["result"]["serverInfo"]["name"],
        json!("remote-agent")
    );

    write_message(
        &mut stdin,
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    );
    write_message(
        &mut stdin,
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
    );
    let tools = read_response(&receiver, 2);
    let tools = tools["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect::<Vec<_>>();
    assert_eq!(tools.len(), 10);
    assert!(tools.contains(&"ssh_exec"));
    assert!(tools.contains(&"ssh_read_file"));

    write_message(
        &mut stdin,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {"name": "list_hosts", "arguments": {}}
        }),
    );
    let listed = read_response(&receiver, 3);
    let content = listed["result"]["content"]
        .as_array()
        .expect("content array");
    let text = content
        .first()
        .and_then(|content| content["text"].as_str())
        .expect("text content");
    assert_eq!(
        serde_json::from_str::<Value>(text).expect("hosts json"),
        json!([])
    );
    assert_eq!(listed["result"]["isError"], json!(false));

    drop(stdin);
    let status = child.wait().expect("wait for remote-mcp");
    assert!(status.success());
    reader.join().expect("reader thread");
}

fn write_message(stdin: &mut impl Write, message: Value) {
    writeln!(stdin, "{message}").expect("write MCP message");
    stdin.flush().expect("flush MCP message");
}

fn read_response(receiver: &mpsc::Receiver<Value>, id: i64) -> Value {
    loop {
        let message = receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("timed out waiting for MCP response");
        if message.get("id") == Some(&json!(id)) {
            return message;
        }
    }
}
