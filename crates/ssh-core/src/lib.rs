//! SSH transport primitives: connections, channels, SFTP, and PTY sessions.
//!
//! This crate owns all interactions with `russh`; higher layers must not
//! depend on `russh` directly. A [`SshConnection`] can open multiple exec,
//! SFTP, and PTY channels concurrently, and [`SshManager`] reuses one
//! connection per host.

#![forbid(unsafe_code)]

mod config;
mod connection;
mod error;
mod exec;
mod handler;
mod manager;
mod pty;
mod sftp;

pub use config::{AuthMethod, ConnectionStatus, HostConfig, HostKeyPolicy, SshConnectOptions};
pub use connection::SshConnection;
pub use error::{Result, SshError};
pub use exec::{ExecOutput, ExecRequest, ExecResult};
pub use manager::SshManager;
pub use pty::{PtyEvent, PtyOptions, PtySession};
pub use sftp::{RemoteDirEntry, RemoteFileType, RemoteMetadata, SftpClient};
