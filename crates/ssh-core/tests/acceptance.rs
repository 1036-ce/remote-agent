#![cfg(unix)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::TestSshServer;
use russh::keys::known_hosts::learn_known_hosts_path;
use ssh_core::{
    ConnectionStatus, ExecOutput, ExecRequest, HostKeyPolicy, PtyEvent, PtyOptions, RemoteFileType,
    SshConnection, SshError, SshManager,
};
use tokio_util::sync::CancellationToken;

fn start_server() -> Option<TestSshServer> {
    let server = TestSshServer::start();
    if server.is_none() {
        eprintln!("skipping SSH acceptance test: sshd or ssh-keygen is not available");
    }
    server
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn exec_captures_output_and_supports_concurrent_channels() {
    let Some(server) = start_server() else {
        return;
    };
    let connection = SshConnection::connect(server.host_config(), server.connect_options())
        .await
        .expect("connect with public key");
    assert_eq!(connection.status(), ConnectionStatus::Connected);

    let uname = connection
        .exec(ExecRequest::new("uname -a"))
        .await
        .expect("run uname");
    assert_eq!(uname.exit_status, Some(0));
    assert!(!uname.stdout.is_empty());
    assert!(uname.stderr.is_empty());

    let df = connection
        .exec(ExecRequest::new("df -h"))
        .await
        .expect("run df");
    assert_eq!(df.exit_status, Some(0));
    assert!(!df.stdout.is_empty());

    let mixed = connection
        .exec(ExecRequest::new("sh -c 'echo out; echo err >&2; exit 7'"))
        .await
        .expect("capture stdout and stderr");
    assert_eq!(mixed.exit_status, Some(7));
    assert_eq!(mixed.stdout, b"out\n");
    assert_eq!(mixed.stderr, b"err\n");
    assert!(!mixed.success());

    let (a, b, c) = tokio::join!(
        connection.exec(ExecRequest::new("sh -c 'sleep 0.2; echo a'")),
        connection.exec(ExecRequest::new("sh -c 'sleep 0.2; echo b'")),
        connection.exec(ExecRequest::new("sh -c 'sleep 0.2; echo c'")),
    );
    assert_eq!(a.expect("concurrent a").stdout, b"a\n");
    assert_eq!(b.expect("concurrent b").stdout, b"b\n");
    assert_eq!(c.expect("concurrent c").stdout, b"c\n");

    connection.disconnect().await.expect("disconnect");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exec_timeout_and_cancellation_keep_the_connection_usable() {
    let Some(server) = start_server() else {
        return;
    };
    let connection = SshConnection::connect(server.host_config(), server.connect_options())
        .await
        .expect("connect");

    let timed_out = connection
        .exec(ExecRequest::new("sleep 5").with_timeout(Duration::from_millis(250)))
        .await
        .expect("timed exec");
    assert!(timed_out.timed_out);
    assert!(!timed_out.cancelled);

    let after_timeout = connection
        .exec(ExecRequest::new("echo after-timeout"))
        .await
        .expect("exec after timeout");
    assert_eq!(after_timeout.stdout, b"after-timeout\n");

    let token = CancellationToken::new();
    let cancel_exec = connection.exec(ExecRequest::new("sleep 5").with_cancel(token.clone()));
    let cancel = async {
        tokio::time::sleep(Duration::from_millis(250)).await;
        token.cancel();
    };
    let (cancelled, ()) = tokio::join!(cancel_exec, cancel);
    let cancelled = cancelled.expect("cancelled exec");
    assert!(cancelled.cancelled);
    assert!(!cancelled.timed_out);

    let after_cancel = connection
        .exec(ExecRequest::new("echo after-cancel"))
        .await
        .expect("exec after cancel");
    assert_eq!(after_cancel.stdout, b"after-cancel\n");

    connection.disconnect().await.expect("disconnect");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exec_streaming_and_output_limit() {
    let Some(server) = start_server() else {
        return;
    };
    let connection = SshConnection::connect(server.host_config(), server.connect_options())
        .await
        .expect("connect");

    let (sender, mut receiver) = tokio::sync::mpsc::channel(64);
    let collector = tokio::spawn(async move {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        while let Some(event) = receiver.recv().await {
            match event {
                ExecOutput::Stdout(data) => stdout.extend_from_slice(&data),
                ExecOutput::Stderr(data) => stderr.extend_from_slice(&data),
            }
        }
        (stdout, stderr)
    });

    let result = connection
        .exec_streaming(
            ExecRequest::new("sh -c 'echo stream-out; echo stream-err >&2'"),
            sender,
        )
        .await
        .expect("streaming exec");
    let (streamed_stdout, streamed_stderr) = collector.await.expect("collect streamed output");
    assert_eq!(result.stdout, b"stream-out\n");
    assert_eq!(result.stderr, b"stream-err\n");
    assert_eq!(streamed_stdout, result.stdout);
    assert_eq!(streamed_stderr, result.stderr);
    assert!(!result.truncated);

    let limited = connection
        .exec(ExecRequest::new("printf '0123456789'").with_max_output_bytes(4))
        .await
        .expect("limited exec");
    assert_eq!(limited.exit_status, Some(0));
    assert_eq!(limited.stdout, b"0123");
    assert!(limited.truncated);

    connection.disconnect().await.expect("disconnect");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sftp_upload_download_list_and_metadata() {
    let Some(server) = start_server() else {
        return;
    };
    let connection = SshConnection::connect(server.host_config(), server.connect_options())
        .await
        .expect("connect");
    let sftp = connection.sftp().await.expect("open sftp");

    let local = tempfile::tempdir().expect("local temp dir");
    let remote = tempfile::tempdir().expect("remote temp dir");
    let local_file = local.path().join("upload.txt");
    std::fs::write(&local_file, b"hello over sftp").expect("write local file");

    let remote_file = remote.path().join("uploaded.txt");
    let remote_file = remote_file.to_str().expect("UTF-8 remote path").to_owned();
    let uploaded = sftp
        .upload(&local_file, &remote_file)
        .await
        .expect("upload file");
    assert_eq!(uploaded, 15);
    assert_eq!(
        sftp.read(&remote_file).await.expect("read uploaded"),
        b"hello over sftp"
    );

    let download_path = local.path().join("download.txt");
    let downloaded = sftp
        .download(&remote_file, &download_path)
        .await
        .expect("download file");
    assert_eq!(downloaded, 15);
    assert_eq!(
        std::fs::read(&download_path).expect("read downloaded file"),
        b"hello over sftp"
    );

    let written = remote.path().join("written.txt");
    let written = written.to_str().expect("UTF-8 remote path").to_owned();
    sftp.write(&written, b"written")
        .await
        .expect("write remote file");
    assert_eq!(
        sftp.read(&written).await.expect("read written file"),
        b"written"
    );

    let entries = sftp
        .list_dir(remote.path().to_str().expect("UTF-8 remote dir"))
        .await
        .expect("list remote dir");
    let names: Vec<_> = entries.iter().map(|entry| entry.name.as_str()).collect();
    assert!(names.contains(&"uploaded.txt"));
    assert!(names.contains(&"written.txt"));

    let metadata = sftp.metadata(&remote_file).await.expect("metadata");
    assert_eq!(metadata.size, 15);
    assert_eq!(metadata.file_type, RemoteFileType::File);
    assert!(metadata.permissions.is_some());

    sftp.close().await.expect("close sftp");
    connection.disconnect().await.expect("disconnect");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pty_supports_input_output_and_resize() {
    let Some(server) = start_server() else {
        return;
    };
    let connection = SshConnection::connect(server.host_config(), server.connect_options())
        .await
        .expect("connect");
    let mut pty = connection
        .open_pty(PtyOptions::default())
        .await
        .expect("open pty");

    pty.resize(100, 40).await.expect("resize pty");
    pty.write(b"echo M1_PTY_OK\n").await.expect("write to pty");

    let mut output = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut saw_marker = false;

    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(500), pty.next_event()).await {
            Ok(Some(PtyEvent::Data(data))) => {
                output.extend_from_slice(&data);
                if find_subslice(&output, b"M1_PTY_OK").is_some() {
                    saw_marker = true;
                    break;
                }
            }
            Ok(Some(PtyEvent::ExtendedData { data, .. })) => output.extend_from_slice(&data),
            Ok(Some(PtyEvent::ExitStatus(_) | PtyEvent::Closed)) | Ok(None) => break,
            Err(_) => {}
        }
    }

    assert!(
        saw_marker,
        "PTY output did not contain marker: {}",
        String::from_utf8_lossy(&output)
    );

    pty.write(b"exit\n").await.expect("exit pty");
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(event) = pty.next_event().await {
            if matches!(event, PtyEvent::ExitStatus(_) | PtyEvent::Closed) {
                break;
            }
        }
    })
    .await;

    pty.close().await.expect("close pty");
    connection.disconnect().await.expect("disconnect");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_key_mismatch_is_rejected() {
    let Some(server) = start_server() else {
        return;
    };
    let mut options = server.connect_options();
    options.host_key_policy = HostKeyPolicy::Pinned(server.client_public_key().clone());

    let error = match SshConnection::connect(server.host_config(), options).await {
        Ok(_) => panic!("connection must fail when the pinned host key is wrong"),
        Err(error) => error,
    };
    assert!(
        matches!(error, SshError::HostKey { .. }),
        "unexpected error: {error:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn known_hosts_policy_accepts_a_recorded_server_key() {
    let Some(server) = start_server() else {
        return;
    };
    let known_hosts_dir = tempfile::tempdir().expect("known_hosts temp dir");
    let known_hosts = known_hosts_dir.path().join("known_hosts");
    learn_known_hosts_path(
        "127.0.0.1",
        server.port(),
        server.host_public_key(),
        &known_hosts,
    )
    .expect("record server key");

    let mut options = server.connect_options();
    options.host_key_policy = HostKeyPolicy::KnownHosts(Some(known_hosts));

    let connection = SshConnection::connect(server.host_config(), options)
        .await
        .expect("connect with known_hosts");
    connection.disconnect().await.expect("disconnect");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manager_reuses_and_reconnects_connections() {
    let Some(server) = start_server() else {
        return;
    };
    let manager = SshManager::new();
    let host = server.host_config();
    let options = server.connect_options();

    let first = manager
        .connect(host.clone(), options.clone())
        .await
        .expect("first connect");
    let second = manager
        .connect(host.clone(), options)
        .await
        .expect("reused connect");
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(
        manager.status(&host.id).await,
        Some(ConnectionStatus::Connected)
    );

    let reused = second
        .exec(ExecRequest::new("echo reused"))
        .await
        .expect("exec on reused connection");
    assert_eq!(reused.stdout, b"reused\n");

    let reconnected = manager
        .reconnect(&host.id)
        .await
        .expect("reconnect the host");
    assert!(!Arc::ptr_eq(&first, &reconnected));
    let output = reconnected
        .exec(ExecRequest::new("echo reconnected"))
        .await
        .expect("exec on reconnected connection");
    assert_eq!(output.stdout, b"reconnected\n");

    manager.disconnect(&host.id).await.expect("disconnect");
    assert_eq!(manager.status(&host.id).await, None);
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}
