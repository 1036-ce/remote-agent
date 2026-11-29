use std::path::Path;

use russh_sftp::client::SftpSession;
use russh_sftp::protocol::FileType;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;

use crate::connection::SshConnection;
use crate::error::Result;

/// Simplified remote file type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteFileType {
    /// Regular file.
    File,
    /// Directory.
    Directory,
    /// Symbolic link.
    Symlink,
    /// Anything else reported by the server.
    Other,
}

impl From<FileType> for RemoteFileType {
    fn from(file_type: FileType) -> Self {
        match file_type {
            FileType::File => Self::File,
            FileType::Dir => Self::Directory,
            FileType::Symlink => Self::Symlink,
            FileType::Other => Self::Other,
        }
    }
}

/// A remote directory entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteDirEntry {
    /// File name relative to the listed directory.
    pub name: String,
    /// Full path as reported by the server.
    pub path: String,
    /// Size in bytes.
    pub size: u64,
    /// File type.
    pub file_type: RemoteFileType,
}

/// Remote file metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteMetadata {
    /// Size in bytes.
    pub size: u64,
    /// File type.
    pub file_type: RemoteFileType,
    /// Raw POSIX permission bits, when supplied by the server.
    pub permissions: Option<u32>,
    /// Last modification time as Unix seconds, when supplied.
    pub modified: Option<u64>,
}

/// An SFTP client bound to one subsystem channel.
pub struct SftpClient {
    session: SftpSession,
}

impl SshConnection {
    /// Opens a new SFTP subsystem channel on this connection.
    pub async fn sftp(&self) -> Result<SftpClient> {
        let channel = self.open_session().await?;
        channel.request_subsystem(true, "sftp").await?;
        let session = SftpSession::new(channel.into_stream()).await?;
        Ok(SftpClient { session })
    }
}

impl SftpClient {
    /// Uploads a local file to a remote path, returning the number of bytes copied.
    pub async fn upload(&self, local: impl AsRef<Path>, remote: &str) -> Result<u64> {
        let mut local_file = tokio::fs::File::open(local.as_ref()).await?;
        let mut remote_file = self.session.create(remote).await?;
        let copied = tokio::io::copy(&mut local_file, &mut remote_file).await?;
        remote_file.close().await?;
        Ok(copied)
    }

    /// Downloads a remote file to a local path, returning the number of bytes copied.
    pub async fn download(&self, remote: &str, local: impl AsRef<Path>) -> Result<u64> {
        let mut remote_file = self.session.open(remote).await?;
        let mut local_file = tokio::fs::File::create(local.as_ref()).await?;
        let copied = tokio::io::copy(&mut remote_file, &mut local_file).await?;
        remote_file.close().await?;
        local_file.flush().await?;
        Ok(copied)
    }

    /// Reads a remote file into memory.
    pub async fn read(&self, remote: &str) -> Result<Vec<u8>> {
        Ok(self.session.read(remote).await?)
    }

    /// Replaces a remote file with the provided bytes.
    pub async fn write(&self, remote: &str, data: &[u8]) -> Result<()> {
        self.session.write(remote, data).await?;
        Ok(())
    }

    /// Lists a remote directory.
    pub async fn list_dir(&self, remote: &str) -> Result<Vec<RemoteDirEntry>> {
        let entries = self.session.read_dir(remote).await?;
        Ok(entries
            .map(|entry| {
                let metadata = entry.metadata();
                RemoteDirEntry {
                    name: entry.file_name().to_string(),
                    path: entry.path().to_string(),
                    size: metadata.len(),
                    file_type: metadata.file_type().into(),
                }
            })
            .collect())
    }

    /// Returns metadata for a remote path.
    pub async fn metadata(&self, remote: &str) -> Result<RemoteMetadata> {
        let attributes = self.session.metadata(remote).await?;
        Ok(RemoteMetadata {
            size: attributes.len(),
            file_type: attributes.file_type().into(),
            permissions: attributes.permissions,
            modified: attributes.mtime.map(u64::from),
        })
    }

    /// Creates a remote directory.
    pub async fn create_dir(&self, remote: &str) -> Result<()> {
        self.session.create_dir(remote).await?;
        Ok(())
    }

    /// Removes a remote file.
    pub async fn remove_file(&self, remote: &str) -> Result<()> {
        self.session.remove_file(remote).await?;
        Ok(())
    }

    /// Removes an empty remote directory.
    pub async fn remove_dir(&self, remote: &str) -> Result<()> {
        self.session.remove_dir(remote).await?;
        Ok(())
    }

    /// Renames a remote path.
    pub async fn rename(&self, old: &str, new: &str) -> Result<()> {
        self.session.rename(old, new).await?;
        Ok(())
    }

    /// Closes the SFTP subsystem channel.
    pub async fn close(self) -> Result<()> {
        self.session.close().await?;
        Ok(())
    }
}
