use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;
use thiserror::Error;

const MIN_TOKEN_LEN: usize = 16;
const TOKEN_FILE: &str = "mcp-token";

/// Returns the private token file path inside the application data directory.
#[must_use]
pub fn token_path(app_data: &Path) -> PathBuf {
    app_data.join(TOKEN_FILE)
}

/// Where the active MCP token came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenSource {
    /// `REMOTE_AGENT_MCP_TOKEN` environment variable.
    Environment,
    /// Private token file in the application data directory.
    File,
}

impl TokenSource {
    /// Returns a stable string for the frontend.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Environment => "environment",
            Self::File => "file",
        }
    }
}

/// An MCP bearer token and its provenance.
#[derive(Debug, Clone)]
pub struct McpToken {
    value: String,
    source: TokenSource,
    path: PathBuf,
}

impl McpToken {
    /// Returns the token value.
    #[must_use]
    pub fn value(&self) -> &str {
        &self.value
    }

    /// Returns where the token came from.
    #[must_use]
    pub fn source(&self) -> TokenSource {
        self.source
    }

    /// Returns the token file path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns whether rotation is allowed.
    #[must_use]
    pub fn can_rotate(&self) -> bool {
        self.source == TokenSource::File
    }
}

/// Loads the environment token or the private token file, creating the file
/// on first use.
pub fn load_or_create_token(app_data: &Path) -> Result<McpToken, TokenError> {
    let path = app_data.join(TOKEN_FILE);
    if let Some(value) = environment_token()? {
        return Ok(McpToken {
            value,
            source: TokenSource::Environment,
            path,
        });
    }

    match fs::read_to_string(&path) {
        Ok(contents) => {
            let value = validate_token(contents.trim(), &path)?;
            Ok(McpToken {
                value,
                source: TokenSource::File,
                path,
            })
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let value = mcp_adapter::generate_token();
            write_token(&path, &value)?;
            Ok(McpToken {
                value,
                source: TokenSource::File,
                path,
            })
        }
        Err(source) => Err(TokenError::Read { path, source }),
    }
}

/// Generates and persists a new file-backed token.
pub fn rotate_token(app_data: &Path) -> Result<McpToken, TokenError> {
    if environment_token()?.is_some() {
        return Err(TokenError::EnvironmentControlled);
    }

    let path = app_data.join(TOKEN_FILE);
    let value = mcp_adapter::generate_token();
    write_token(&path, &value)?;
    Ok(McpToken {
        value,
        source: TokenSource::File,
        path,
    })
}

/// Ensures the application data directory exists and is private on Unix.
pub fn ensure_private_dir(path: &Path) -> Result<(), TokenError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|source| TokenError::Write {
            path: parent.to_path_buf(),
            source,
        })?;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|source| {
            TokenError::Write {
                path: path.to_path_buf(),
                source,
            }
        })?;
    }

    Ok(())
}

fn environment_token() -> Result<Option<String>, TokenError> {
    let Ok(value) = std::env::var("REMOTE_AGENT_MCP_TOKEN") else {
        return Ok(None);
    };
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    validate_token(value, Path::new("REMOTE_AGENT_MCP_TOKEN")).map(Some)
}

fn validate_token(value: &str, path: &Path) -> Result<String, TokenError> {
    if value.len() < MIN_TOKEN_LEN {
        return Err(TokenError::Invalid {
            path: path.to_path_buf(),
            reason: format!("token must be at least {MIN_TOKEN_LEN} characters"),
        });
    }
    if value.chars().any(char::is_whitespace) {
        return Err(TokenError::Invalid {
            path: path.to_path_buf(),
            reason: "token must not contain whitespace".to_owned(),
        });
    }
    Ok(value.to_owned())
}

fn write_token(path: &Path, token: &str) -> Result<(), TokenError> {
    let Some(file_name) = path.file_name() else {
        return Err(TokenError::Write {
            path: path.to_path_buf(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "token path must include a file name",
            ),
        });
    };
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|source| TokenError::Write {
            path: path.to_path_buf(),
            source,
        })?;
    }

    let mut temporary_name = file_name.to_os_string();
    temporary_name.push(".tmp");
    let temporary = path.with_file_name(temporary_name);

    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        file.write_all(token.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        }
        Ok::<(), std::io::Error>(())
    })();

    if let Err(source) = result {
        let _ = fs::remove_file(&temporary);
        return Err(TokenError::Write {
            path: path.to_path_buf(),
            source,
        });
    }

    Ok(())
}

/// Errors produced while loading or persisting the MCP token.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum TokenError {
    /// The token file could not be read.
    #[error("failed to read MCP token file {path}: {source}")]
    Read {
        /// Path that failed.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// The token file could not be written.
    #[error("failed to write {path}: {source}")]
    Write {
        /// Path that failed.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// The token is invalid.
    #[error("{path}: {reason}")]
    Invalid {
        /// Source path or environment variable name.
        path: PathBuf,
        /// Validation failure.
        reason: String,
    },

    /// Rotation is disabled when an environment variable controls the token.
    #[error("MCP token is controlled by REMOTE_AGENT_MCP_TOKEN; unset it to rotate the file token")]
    EnvironmentControlled,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_a_private_token_file_and_reuses_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let first = load_or_create_token(dir.path()).expect("create token");
        assert_eq!(first.source(), TokenSource::File);
        assert!(first.can_rotate());
        assert_eq!(first.value().len(), 64);

        let second = load_or_create_token(dir.path()).expect("load token");
        assert_eq!(first.value(), second.value());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(first.path())
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn rotation_changes_the_file_token() {
        let dir = tempfile::tempdir().expect("temp dir");
        let first = load_or_create_token(dir.path()).expect("create token");
        let rotated = rotate_token(dir.path()).expect("rotate token");
        assert_ne!(first.value(), rotated.value());
        let reloaded = load_or_create_token(dir.path()).expect("reload token");
        assert_eq!(rotated.value(), reloaded.value());
    }

    #[test]
    fn rejects_short_file_tokens() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(dir.path().join(TOKEN_FILE), "short\n").expect("write token");
        let error = load_or_create_token(dir.path()).expect_err("short token");
        assert!(matches!(error, TokenError::Invalid { .. }));
    }
}
