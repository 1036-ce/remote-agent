use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use remote_common::HostId;
use russh::keys::PublicKey;
use serde::{Deserialize, Serialize};

/// Static configuration for a managed SSH host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostConfig {
    /// Stable identifier used by the connection manager.
    pub id: HostId,
    /// Human-readable display name.
    pub name: String,
    /// Hostname or IP address.
    pub hostname: String,
    /// TCP port.
    pub port: u16,
    /// Remote username.
    pub username: String,
}

impl HostConfig {
    /// Creates a host configuration.
    #[must_use]
    pub fn new(
        id: impl Into<HostId>,
        name: impl Into<String>,
        hostname: impl Into<String>,
        port: u16,
        username: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            hostname: hostname.into(),
            port,
            username: username.into(),
        }
    }
}

/// Runtime state of an SSH connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionStatus {
    /// No connection is active.
    Disconnected,
    /// A connection is being established.
    Connecting,
    /// The connection is authenticated and usable.
    Connected,
    /// The connection is being re-established.
    Reconnecting,
    /// The last connection attempt or operation failed.
    Failed,
}

impl ConnectionStatus {
    pub(crate) fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Connecting,
            2 => Self::Connected,
            3 => Self::Reconnecting,
            4 => Self::Failed,
            _ => Self::Disconnected,
        }
    }
}

impl fmt::Display for ConnectionStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Disconnected => "disconnected",
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Reconnecting => "reconnecting",
            Self::Failed => "failed",
        };
        f.write_str(label)
    }
}

/// Authentication method used to log in to a host.
#[derive(Clone)]
pub enum AuthMethod {
    /// Public-key authentication using a private key file.
    PrivateKey {
        /// Path to the private key in OpenSSH or PEM format.
        path: PathBuf,
        /// Optional passphrase for an encrypted key.
        passphrase: Option<String>,
    },
    /// Password authentication. Supported by servers that allow it.
    Password(String),
}

impl AuthMethod {
    /// Creates private-key authentication for an unencrypted key.
    #[must_use]
    pub fn private_key(path: impl Into<PathBuf>) -> Self {
        Self::PrivateKey {
            path: path.into(),
            passphrase: None,
        }
    }

    /// Creates private-key authentication for an encrypted key.
    #[must_use]
    pub fn private_key_with_passphrase(
        path: impl Into<PathBuf>,
        passphrase: impl Into<String>,
    ) -> Self {
        Self::PrivateKey {
            path: path.into(),
            passphrase: Some(passphrase.into()),
        }
    }

    /// Creates password authentication.
    #[must_use]
    pub fn password(password: impl Into<String>) -> Self {
        Self::Password(password.into())
    }
}

impl fmt::Debug for AuthMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PrivateKey { path, passphrase } => f
                .debug_struct("PrivateKey")
                .field("path", path)
                .field("passphrase", &passphrase.as_ref().map(|_| "<redacted>"))
                .finish(),
            Self::Password(_) => f.write_str("Password(<redacted>)"),
        }
    }
}

/// Policy used to verify the server's host key during the handshake.
#[derive(Debug, Clone)]
pub enum HostKeyPolicy {
    /// Verify against a known_hosts file. `None` uses `$HOME/.ssh/known_hosts`.
    KnownHosts(Option<PathBuf>),
    /// Require the server key to match this exact public key.
    Pinned(PublicKey),
}

impl Default for HostKeyPolicy {
    fn default() -> Self {
        Self::KnownHosts(None)
    }
}

impl HostKeyPolicy {
    /// Uses a specific known_hosts file.
    #[must_use]
    pub fn known_hosts(path: impl Into<PathBuf>) -> Self {
        Self::KnownHosts(Some(path.into()))
    }

    /// Requires the given public key.
    #[must_use]
    pub fn pinned(key: PublicKey) -> Self {
        Self::Pinned(key)
    }
}

/// Options applied when opening a connection.
#[derive(Debug, Clone)]
pub struct SshConnectOptions {
    /// Authentication method.
    pub auth: AuthMethod,
    /// Host-key verification policy.
    pub host_key_policy: HostKeyPolicy,
    /// Timeout for the TCP/handshake and authentication phases.
    pub connect_timeout: Duration,
    /// Interval between keepalive messages.
    pub keepalive_interval: Option<Duration>,
    /// Maximum unanswered keepalives before the connection is closed.
    pub keepalive_max: usize,
    /// Optional inactivity timeout for the whole connection.
    pub inactivity_timeout: Option<Duration>,
}

impl SshConnectOptions {
    /// Creates options with conservative defaults.
    #[must_use]
    pub fn new(auth: AuthMethod) -> Self {
        Self {
            auth,
            host_key_policy: HostKeyPolicy::default(),
            connect_timeout: Duration::from_secs(15),
            keepalive_interval: Some(Duration::from_secs(30)),
            keepalive_max: 3,
            inactivity_timeout: None,
        }
    }

    /// Sets the host-key verification policy.
    #[must_use]
    pub fn with_host_key_policy(mut self, policy: HostKeyPolicy) -> Self {
        self.host_key_policy = policy;
        self
    }

    /// Sets the connection and authentication timeout.
    #[must_use]
    pub fn with_connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }

    /// Sets keepalive behaviour.
    #[must_use]
    pub fn with_keepalive(mut self, interval: Option<Duration>, max: usize) -> Self {
        self.keepalive_interval = interval;
        self.keepalive_max = max;
        self
    }

    /// Sets the inactivity timeout.
    #[must_use]
    pub fn with_inactivity_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.inactivity_timeout = timeout;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_auth_debug_redacts_secret() {
        let debug = format!("{:?}", AuthMethod::password("super-secret"));
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains("super-secret"));
    }

    #[test]
    fn private_key_debug_redacts_passphrase() {
        let debug = format!(
            "{:?}",
            AuthMethod::private_key_with_passphrase("/tmp/key", "super-secret")
        );
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains("super-secret"));
    }

    #[test]
    fn status_display_is_stable() {
        assert_eq!(ConnectionStatus::Connected.to_string(), "connected");
        assert_eq!(ConnectionStatus::Failed.to_string(), "failed");
    }
}
