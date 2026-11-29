#![cfg(unix)]

use std::env;
use std::time::Duration;

use ssh_core::{
    AuthMethod, ExecRequest, HostConfig, HostKeyPolicy, PtyEvent, PtyOptions, SshConnectOptions,
    SshConnection,
};

fn required_env(name: &str) -> String {
    env::var(name).unwrap_or_else(|_| panic!("{name} must be set"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires REMOTE_AGENT_SSH_HOST/USER/KEY and a reachable SSH server"]
async fn real_vps_smoke_test() {
    let host = required_env("REMOTE_AGENT_SSH_HOST");
    let port = env::var("REMOTE_AGENT_SSH_PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(22);
    let username = required_env("REMOTE_AGENT_SSH_USER");
    let key_path = required_env("REMOTE_AGENT_SSH_KEY");

    let auth = match env::var("REMOTE_AGENT_SSH_KEY_PASSPHRASE") {
        Ok(passphrase) => AuthMethod::private_key_with_passphrase(key_path, passphrase),
        Err(_) => AuthMethod::private_key(key_path),
    };

    let mut options = SshConnectOptions::new(auth)
        .with_connect_timeout(Duration::from_secs(20))
        .with_keepalive(Some(Duration::from_secs(30)), 3);
    if let Ok(path) = env::var("REMOTE_AGENT_SSH_KNOWN_HOSTS") {
        options.host_key_policy = HostKeyPolicy::known_hosts(path);
    }

    let connection =
        SshConnection::connect(HostConfig::new("vps", "VPS", host, port, username), options)
            .await
            .expect("connect to the VPS");

    let uname = connection
        .exec(ExecRequest::new("uname -a"))
        .await
        .expect("run uname");
    println!("{}", uname.human_readable_string());
    assert_eq!(uname.exit_status, Some(0));
    assert!(!uname.stdout.is_empty());

    let df = connection
        .exec(ExecRequest::new("df -h"))
        .await
        .expect("run df");
    println!("{}", df.human_readable_string());
    assert_eq!(df.exit_status, Some(0));
    assert!(!df.stdout.is_empty());

    let mixed = connection
        .exec(ExecRequest::new("sh -c 'echo out; echo err >&2; exit 7'"))
        .await
        .expect("capture stdout and stderr");
    println!("{}", mixed.human_readable_string());
    assert_eq!(mixed.exit_status, Some(7));
    assert_eq!(mixed.stdout, b"out\n");
    assert_eq!(mixed.stderr, b"err\n");

    let sftp = connection.sftp().await.expect("open sftp");
    let local_dir = tempfile::tempdir().expect("local temp dir");
    let local_upload = local_dir.path().join("upload.txt");
    std::fs::write(&local_upload, b"uploaded to vps").expect("write local upload");
    let local_download = local_dir.path().join("download.txt");

    let remote_dir = format!("/tmp/remote-agent-m1-{}", std::process::id());
    let remote_upload = format!("{remote_dir}/upload.txt");
    let remote_download = format!("{remote_dir}/download.txt");
    sftp.create_dir(&remote_dir)
        .await
        .expect("create remote directory");

    let uploaded = sftp
        .upload(&local_upload, &remote_upload)
        .await
        .expect("upload to VPS");
    assert_eq!(uploaded, 15);
    assert_eq!(
        sftp.read(&remote_upload).await.expect("read remote upload"),
        b"uploaded to vps"
    );

    sftp.write(&remote_download, b"download me")
        .await
        .expect("write remote download");
    let downloaded = sftp
        .download(&remote_download, &local_download)
        .await
        .expect("download from VPS");
    assert_eq!(downloaded, 11);
    assert_eq!(
        std::fs::read(&local_download).expect("read local download"),
        b"download me"
    );

    let entries = sftp
        .list_dir(&remote_dir)
        .await
        .expect("list remote directory");
    assert!(entries.iter().any(|entry| entry.name == "upload.txt"));
    assert!(entries.iter().any(|entry| entry.name == "download.txt"));

    let metadata = sftp
        .metadata(&remote_upload)
        .await
        .expect("read remote metadata");
    assert_eq!(metadata.size, 15);

    sftp.remove_file(&remote_upload)
        .await
        .expect("remove remote upload");
    sftp.remove_file(&remote_download)
        .await
        .expect("remove remote download");
    sftp.remove_dir(&remote_dir)
        .await
        .expect("remove remote directory");
    sftp.close().await.expect("close sftp");

    let mut pty = connection
        .open_pty(PtyOptions::default())
        .await
        .expect("open pty");
    pty.write(b"echo VPS_PTY_OK\n").await.expect("write pty");

    let mut output = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut saw_marker = false;
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_secs(1), pty.next_event()).await {
            Ok(Some(PtyEvent::Data(data))) => {
                output.extend_from_slice(&data);
                if output
                    .windows(b"VPS_PTY_OK".len())
                    .any(|window| window == b"VPS_PTY_OK")
                {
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

    let _ = pty.write(b"exit\n").await;
    pty.close().await.expect("close pty");
    connection.disconnect().await.expect("disconnect");
}
