use thiserror::Error;

/// Result alias used by `ssh-core`.
pub type Result<T, E = SshError> = std::result::Result<T, E>;

/// Errors produced by the SSH transport layer.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SshError {
    /// The connection could not be established.
    #[error("connection failed: {0}")]
    Connection(String),

    /// The server rejected authentication.
    #[error("authentication failed ({0})")]
    Authentication(&'static str),

    /// Host-key verification failed.
    #[error("host key verification failed for {host}:{port}: {reason}")]
    HostKey {
        /// Hostname used for the connection.
        host: String,
        /// Port used for the connection.
        port: u16,
        /// Why the key was rejected.
        reason: String,
    },

    /// An operation exceeded its configured timeout.
    #[error("timed out during {0}")]
    Timeout(&'static str),

    /// The underlying connection has closed.
    #[error("connection is closed")]
    ConnectionClosed,

    /// The configuration is invalid.
    #[error("invalid SSH configuration: {0}")]
    Config(String),

    /// An error from the SSH protocol implementation.
    #[error("SSH protocol error: {0}")]
    Russh(#[from] russh::Error),

    /// A key could not be loaded or parsed.
    #[error("SSH key error: {0}")]
    Key(#[from] russh::keys::Error),

    /// An SFTP operation failed.
    #[error("SFTP error: {0}")]
    Sftp(#[from] russh_sftp::client::error::Error),

    /// Local filesystem or I/O failed.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
