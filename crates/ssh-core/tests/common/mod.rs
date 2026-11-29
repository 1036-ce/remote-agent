#![cfg(unix)]
#![allow(dead_code)]

use std::env;
use std::fs;
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use russh::keys::{PublicKey, load_public_key};
use ssh_core::{AuthMethod, HostConfig, HostKeyPolicy, SshConnectOptions};
use tempfile::TempDir;

/// An isolated OpenSSH server for integration tests.
///
/// The server runs as the current user on a random loopback port, uses its own
/// host key and authorized_keys file, and never touches the user's SSH config.
pub struct TestSshServer {
    _dir: TempDir,
    child: Child,
    port: u16,
    username: String,
    client_key: PathBuf,
    client_public_key: PublicKey,
    host_key: PublicKey,
}

impl TestSshServer {
    /// Starts the test server, or returns `None` when sshd/ssh-keygen are absent.
    pub fn start() -> Option<Self> {
        let sshd = find_command(&["/usr/sbin/sshd", "/usr/bin/sshd"], "sshd")?;
        let keygen = find_command(&["/usr/bin/ssh-keygen", "/bin/ssh-keygen"], "ssh-keygen")?;

        let dir = tempfile::tempdir().expect("create test SSH directory");
        let host_key_path = dir.path().join("host_ed25519");
        let client_key = dir.path().join("client_ed25519");
        generate_key(&keygen, &host_key_path);
        generate_key(&keygen, &client_key);

        let authorized_keys = dir.path().join("authorized_keys");
        fs::copy(dir.path().join("client_ed25519.pub"), &authorized_keys)
            .expect("install authorized key");
        set_mode(&authorized_keys, 0o600);
        set_mode(&host_key_path, 0o600);

        let client_public_key =
            load_public_key(dir.path().join("client_ed25519.pub")).expect("load client key");
        let host_key =
            load_public_key(dir.path().join("host_ed25519.pub")).expect("load server host key");

        let port = free_port();
        let username = current_username();
        let config_path = dir.path().join("sshd_config");
        let log_path = dir.path().join("sshd.log");
        let config = format!(
            "\
Port {port}
ListenAddress 127.0.0.1
HostKey {host_key}
PidFile {pid}
AuthorizedKeysFile {authorized_keys}
PasswordAuthentication no
KbdInteractiveAuthentication no
PubkeyAuthentication yes
UsePAM no
StrictModes no
PermitTTY yes
UseDNS no
PrintMotd no
Subsystem sftp internal-sftp
LogLevel VERBOSE
AllowUsers {username}
",
            host_key = host_key_path.display(),
            pid = dir.path().join("sshd.pid").display(),
            authorized_keys = authorized_keys.display(),
        );
        fs::write(&config_path, config).expect("write sshd config");

        let validation = Command::new(&sshd)
            .arg("-t")
            .arg("-f")
            .arg(&config_path)
            .status()
            .expect("validate sshd config");
        assert!(validation.success(), "sshd rejected the test configuration");

        let child = Command::new(&sshd)
            .arg("-D")
            .arg("-f")
            .arg(&config_path)
            .arg("-E")
            .arg(&log_path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start test sshd");

        let mut server = Self {
            _dir: dir,
            child,
            port,
            username,
            client_key,
            client_public_key,
            host_key,
        };
        server.wait_until_ready(&log_path);
        Some(server)
    }

    pub fn host_config(&self) -> HostConfig {
        HostConfig::new(
            "test-host",
            "Test host",
            "127.0.0.1",
            self.port,
            self.username.clone(),
        )
    }

    pub fn connect_options(&self) -> SshConnectOptions {
        SshConnectOptions::new(AuthMethod::private_key(self.client_key.clone()))
            .with_host_key_policy(HostKeyPolicy::Pinned(self.host_key.clone()))
            .with_connect_timeout(Duration::from_secs(10))
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn client_public_key(&self) -> &PublicKey {
        &self.client_public_key
    }

    pub fn host_public_key(&self) -> &PublicKey {
        &self.host_key
    }

    /// Returns the test server's log, useful for diagnosing failures.
    pub fn log(&self) -> String {
        fs::read_to_string(self._dir.path().join("sshd.log")).unwrap_or_default()
    }

    fn wait_until_ready(&mut self, log_path: &Path) {
        let deadline = Instant::now() + Duration::from_secs(10);

        while Instant::now() < deadline {
            if TcpStream::connect(("127.0.0.1", self.port)).is_ok() {
                return;
            }

            if let Some(status) = self.child.try_wait().expect("wait for sshd") {
                let log = fs::read_to_string(log_path).unwrap_or_default();
                panic!("test sshd exited with {status}:\n{log}");
            }

            std::thread::sleep(Duration::from_millis(50));
        }

        let log = fs::read_to_string(log_path).unwrap_or_default();
        panic!(
            "test sshd did not start listening on port {}:\n{log}",
            self.port
        );
    }
}

impl Drop for TestSshServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn generate_key(keygen: &Path, path: &Path) {
    let status = Command::new(keygen)
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(path)
        .status()
        .expect("run ssh-keygen");
    assert!(status.success(), "ssh-keygen failed for {}", path.display());
}

fn set_mode(path: &Path, mode: u32) {
    let mut permissions = fs::metadata(path)
        .expect("read file metadata")
        .permissions();
    permissions.set_mode(mode);
    fs::set_permissions(path, permissions).expect("set file permissions");
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind a free port");
    listener.local_addr().expect("read local address").port()
}

fn current_username() -> String {
    env::var("USER")
        .or_else(|_| env::var("LOGNAME"))
        .unwrap_or_else(|_| {
            let output = Command::new("id").arg("-un").output().expect("run id -un");
            String::from_utf8(output.stdout)
                .expect("username is UTF-8")
                .trim()
                .to_owned()
        })
}

fn find_command(candidates: &[&str], name: &str) -> Option<PathBuf> {
    for candidate in candidates {
        let path = Path::new(candidate);
        if path.is_file() {
            return Some(path.to_path_buf());
        }
    }

    let output = Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {name}"))
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    let path = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (!path.is_empty()).then(|| PathBuf::from(path))
}
