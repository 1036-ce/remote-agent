use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use remote_tools::{ManagedHost, StaticHostCatalog, ToolError};
use serde::{Deserialize, Serialize};
use ssh_core::{AuthMethod, HostConfig as SshHostConfig, HostKeyPolicy, SshConnectOptions};
use thiserror::Error;

const DEFAULT_PORT: u16 = 22;
const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 15;
const DEFAULT_KEEPALIVE_SECS: u64 = 30;
const DEFAULT_KEEPALIVE_MAX: usize = 3;
const MAX_TIMEOUT_SECS: u64 = 60 * 60;

/// Returns the default host configuration path.
///
/// `REMOTE_AGENT_HOSTS_FILE` takes precedence over
/// `$HOME/.config/remote-agent/hosts.json`.
#[must_use]
pub fn default_hosts_path() -> PathBuf {
    std::env::var_os("REMOTE_AGENT_HOSTS_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| config_home().join("remote-agent").join("hosts.json"))
}

/// Editable host file document shared by the CLI and desktop host editor.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HostFileDocument {
    /// Hosts in file order.
    #[serde(default)]
    pub hosts: Vec<HostEntry>,
}

impl HostFileDocument {
    /// Creates a document from host entries.
    #[must_use]
    pub fn new(hosts: Vec<HostEntry>) -> Self {
        Self { hosts }
    }

    /// Loads and parses a host file.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, HostConfigError> {
        let path = path.as_ref();
        let contents = fs::read_to_string(path).map_err(|source| HostConfigError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        serde_json::from_str(&contents).map_err(|source| HostConfigError::Parse {
            path: path.to_path_buf(),
            source,
        })
    }

    /// Saves the document with a private file mode and atomic replacement.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), HostConfigError> {
        let path = path.as_ref();
        let contents =
            serde_json::to_string_pretty(self).map_err(|source| HostConfigError::Serialize {
                path: path.to_path_buf(),
                source,
            })?;
        write_atomic(path, contents.as_bytes())
    }

    /// Validates the document and builds an immutable host catalog.
    pub fn build_catalog(&self) -> Result<StaticHostCatalog, HostConfigError> {
        let mut hosts = Vec::with_capacity(self.hosts.len());
        for (index, entry) in self.hosts.iter().enumerate() {
            hosts.push(build_host(entry, index)?);
        }
        StaticHostCatalog::try_new(hosts).map_err(HostConfigError::from)
    }

    /// Inserts a new host or replaces the entry with the same identifier.
    pub fn upsert(&mut self, entry: HostEntry) {
        if let Some(existing) = self
            .hosts
            .iter_mut()
            .find(|existing| existing.id == entry.id)
        {
            *existing = entry;
        } else {
            self.hosts.push(entry);
        }
    }

    /// Removes a host by identifier.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.hosts.len();
        self.hosts.retain(|entry| entry.id != id);
        self.hosts.len() != before
    }

    /// Returns one host entry.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&HostEntry> {
        self.hosts.iter().find(|entry| entry.id == id)
    }
}

/// One editable host entry in `hosts.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HostEntry {
    /// Stable identifier.
    pub id: String,
    /// Optional display name; defaults to `id`.
    #[serde(default)]
    pub name: Option<String>,
    /// Hostname or IP address.
    pub hostname: String,
    /// TCP port.
    #[serde(default = "default_port")]
    pub port: u16,
    /// Remote username.
    pub username: String,
    /// Authentication configuration without secret values.
    pub auth: AuthSpec,
    /// Host-key verification configuration.
    #[serde(default)]
    pub host_key: HostKeySpec,
    /// Connection and authentication timeout in seconds.
    #[serde(default)]
    pub connect_timeout_secs: Option<u64>,
    /// Keepalive interval in seconds.
    #[serde(default)]
    pub keepalive_secs: Option<u64>,
    /// Maximum unanswered keepalives.
    #[serde(default)]
    pub keepalive_max: Option<usize>,
    /// Optional full-connection inactivity timeout in seconds.
    #[serde(default)]
    pub inactivity_timeout_secs: Option<u64>,
}

impl HostEntry {
    /// Returns the display name, falling back to the identifier.
    #[must_use]
    pub fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }
}

/// Authentication configuration stored in `hosts.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AuthSpec {
    /// Public-key authentication using a private key path.
    PrivateKey {
        /// Path to the private key.
        path: String,
        /// Optional environment variable containing the key passphrase.
        #[serde(default)]
        passphrase_env: Option<String>,
    },
    /// Password authentication using an environment variable.
    PasswordEnv {
        /// Environment variable containing the password.
        var: String,
    },
}

/// Host-key configuration stored in `hosts.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostKeySpec {
    /// Verify the host key against a known_hosts file.
    KnownHosts {
        /// Optional known_hosts path; defaults to `$HOME/.ssh/known_hosts`.
        #[serde(default)]
        path: Option<String>,
    },
}

impl Default for HostKeySpec {
    fn default() -> Self {
        Self::KnownHosts { path: None }
    }
}

/// Loads a host catalog from a JSON file.
pub fn load_host_catalog(path: impl AsRef<Path>) -> Result<StaticHostCatalog, HostConfigError> {
    HostFileDocument::load(path)?.build_catalog()
}

/// Loads a host catalog when the file exists, or returns `None` when it does
/// not. Other I/O and validation errors are still returned.
pub fn load_host_catalog_if_exists(
    path: impl AsRef<Path>,
) -> Result<Option<StaticHostCatalog>, HostConfigError> {
    let path = path.as_ref();
    match fs::metadata(path) {
        Ok(_) => load_host_catalog(path).map(Some),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(HostConfigError::Read {
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn build_host(entry: &HostEntry, index: usize) -> Result<ManagedHost, HostConfigError> {
    let label = if entry.id.trim().is_empty() {
        format!("hosts[{index}]")
    } else {
        entry.id.clone()
    };

    require_non_empty(&label, "id", &entry.id)?;
    require_non_empty(&label, "hostname", &entry.hostname)?;
    require_non_empty(&label, "username", &entry.username)?;

    if entry.port == 0 {
        return invalid(&label, "port must be greater than zero");
    }

    let name = entry.name.clone().unwrap_or_else(|| entry.id.clone());
    require_non_empty(&label, "name", &name)?;

    let auth = match &entry.auth {
        AuthSpec::PrivateKey {
            path,
            passphrase_env,
        } => {
            let path = expand_home(path);
            if path.as_os_str().is_empty() {
                return invalid(&label, "private key path must not be empty");
            }
            let passphrase = passphrase_env
                .as_deref()
                .and_then(|name| std::env::var(name).ok())
                .filter(|value| !value.is_empty());
            AuthMethod::PrivateKey { path, passphrase }
        }
        AuthSpec::PasswordEnv { var } => {
            require_non_empty(&label, "password environment variable", var)?;
            let password = std::env::var(var).map_err(|_| HostConfigError::MissingEnv {
                host: label.clone(),
                var: var.clone(),
            })?;
            if password.is_empty() {
                return invalid(&label, &format!("environment variable {var} is empty"));
            }
            AuthMethod::Password(password)
        }
    };

    let host_key_policy = match &entry.host_key {
        HostKeySpec::KnownHosts { path } => match path {
            Some(path) => {
                let path = expand_home(path);
                if path.as_os_str().is_empty() {
                    return invalid(&label, "known_hosts path must not be empty");
                }
                HostKeyPolicy::known_hosts(path)
            }
            None => HostKeyPolicy::default(),
        },
    };

    let connect_timeout = Duration::from_secs(
        entry
            .connect_timeout_secs
            .unwrap_or(DEFAULT_CONNECT_TIMEOUT_SECS),
    );
    if connect_timeout.is_zero() || connect_timeout > Duration::from_secs(MAX_TIMEOUT_SECS) {
        return invalid(
            &label,
            &format!("connect_timeout_secs must be between 1 and {MAX_TIMEOUT_SECS}"),
        );
    }

    let keepalive_secs = entry.keepalive_secs.unwrap_or(DEFAULT_KEEPALIVE_SECS);
    if keepalive_secs == 0 || keepalive_secs > MAX_TIMEOUT_SECS {
        return invalid(
            &label,
            &format!("keepalive_secs must be between 1 and {MAX_TIMEOUT_SECS}"),
        );
    }

    let keepalive_max = entry.keepalive_max.unwrap_or(DEFAULT_KEEPALIVE_MAX);
    if keepalive_max == 0 {
        return invalid(&label, "keepalive_max must be greater than zero");
    }

    let inactivity_timeout = match entry.inactivity_timeout_secs {
        Some(secs) if secs == 0 || secs > MAX_TIMEOUT_SECS => {
            return invalid(
                &label,
                &format!("inactivity_timeout_secs must be between 1 and {MAX_TIMEOUT_SECS}"),
            );
        }
        Some(secs) => Some(Duration::from_secs(secs)),
        None => None,
    };

    let options = SshConnectOptions::new(auth)
        .with_host_key_policy(host_key_policy)
        .with_connect_timeout(connect_timeout)
        .with_keepalive(Some(Duration::from_secs(keepalive_secs)), keepalive_max)
        .with_inactivity_timeout(inactivity_timeout);

    let config = SshHostConfig::new(
        entry.id.clone(),
        name,
        entry.hostname.clone(),
        entry.port,
        entry.username.clone(),
    );

    Ok(ManagedHost::new(config, options))
}

fn require_non_empty(host: &str, field: &str, value: &str) -> Result<(), HostConfigError> {
    if value.trim().is_empty() {
        Err(HostConfigError::InvalidHost {
            host: host.to_owned(),
            message: format!("{field} must not be empty"),
        })
    } else {
        Ok(())
    }
}

fn invalid<T>(host: &str, message: &str) -> Result<T, HostConfigError> {
    Err(HostConfigError::InvalidHost {
        host: host.to_owned(),
        message: message.to_owned(),
    })
}

fn expand_home(value: &str) -> PathBuf {
    if value == "~" {
        return home_dir();
    }
    if let Some(rest) = value.strip_prefix("~/") {
        return home_dir().join(rest);
    }
    PathBuf::from(value)
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("~"))
}

fn config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"))
}

fn write_atomic(path: &Path, contents: &[u8]) -> Result<(), HostConfigError> {
    let Some(file_name) = path.file_name() else {
        return Err(HostConfigError::Write {
            path: path.to_path_buf(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "hosts path must include a file name",
            ),
        });
    };
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|source| HostConfigError::Write {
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
        file.write_all(contents)?;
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
        return Err(HostConfigError::Write {
            path: path.to_path_buf(),
            source,
        });
    }

    Ok(())
}

const fn default_port() -> u16 {
    DEFAULT_PORT
}

/// Errors produced while loading or saving host configuration.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum HostConfigError {
    /// The hosts file could not be read.
    #[error("failed to read hosts file {path}: {source}")]
    Read {
        /// Path that failed.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// The hosts file is not valid JSON or has the wrong shape.
    #[error("invalid hosts file {path}: {source}")]
    Parse {
        /// Path that failed.
        path: PathBuf,
        /// Underlying JSON error.
        #[source]
        source: serde_json::Error,
    },

    /// The document could not be serialized.
    #[error("failed to serialize hosts file {path}: {source}")]
    Serialize {
        /// Path that failed.
        path: PathBuf,
        /// Underlying JSON error.
        #[source]
        source: serde_json::Error,
    },

    /// The hosts file could not be written.
    #[error("failed to write hosts file {path}: {source}")]
    Write {
        /// Path that failed.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// One host entry is invalid.
    #[error("host {host}: {message}")]
    InvalidHost {
        /// Host identifier or positional label.
        host: String,
        /// Validation failure.
        message: String,
    },

    /// A required environment variable is missing.
    #[error("host {host}: environment variable {var} is not set")]
    MissingEnv {
        /// Host being configured.
        host: String,
        /// Variable that was expected.
        var: String,
    },

    /// Two entries use the same identifier.
    #[error("duplicate or invalid host catalog: {0}")]
    Catalog(#[from] ToolError),
}

#[cfg(test)]
mod tests {
    use remote_tools::HostCatalog;

    use super::*;

    fn write_hosts(contents: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("hosts.json");
        std::fs::write(&path, contents).expect("write hosts file");
        (dir, path)
    }

    #[test]
    fn loads_private_key_host_with_defaults() {
        let (_dir, path) = write_hosts(
            r#"{
                "hosts": [
                    {
                        "id": "vps-01",
                        "hostname": "203.0.113.10",
                        "username": "deploy",
                        "auth": { "type": "private_key", "path": "/tmp/id_ed25519" }
                    }
                ]
            }"#,
        );

        let catalog = load_host_catalog(&path).expect("catalog");
        let hosts = catalog.list();
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0].config.id.as_str(), "vps-01");
        assert_eq!(hosts[0].config.name, "vps-01");
        assert_eq!(hosts[0].config.port, 22);
        assert_eq!(
            hosts[0].options.connect_timeout,
            Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS)
        );
    }

    #[test]
    fn rejects_duplicate_ids() {
        let (_dir, path) = write_hosts(
            r#"{
                "hosts": [
                    {
                        "id": "same",
                        "hostname": "one.example",
                        "username": "user",
                        "auth": { "type": "private_key", "path": "/tmp/id" }
                    },
                    {
                        "id": "same",
                        "hostname": "two.example",
                        "username": "user",
                        "auth": { "type": "private_key", "path": "/tmp/id" }
                    }
                ]
            }"#,
        );

        let error = load_host_catalog(&path).expect_err("duplicate ids");
        assert!(matches!(error, HostConfigError::Catalog(_)));
    }

    #[test]
    fn rejects_empty_host_id() {
        let (_dir, path) = write_hosts(
            r#"{
                "hosts": [
                    {
                        "id": " ",
                        "hostname": "example",
                        "username": "user",
                        "auth": { "type": "private_key", "path": "/tmp/id" }
                    }
                ]
            }"#,
        );

        let error = load_host_catalog(&path).expect_err("empty id");
        assert!(matches!(error, HostConfigError::InvalidHost { .. }));
    }

    #[test]
    fn rejects_unknown_top_level_fields() {
        let (_dir, path) = write_hosts(
            r#"{
                "hosts": [],
                "unexpected": true
            }"#,
        );

        let error = load_host_catalog(&path).expect_err("unknown field");
        assert!(matches!(error, HostConfigError::Parse { .. }));
    }

    #[test]
    fn missing_hosts_file_can_be_ignored() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("missing.json");
        let catalog = load_host_catalog_if_exists(&path).expect("missing is allowed");
        assert!(catalog.is_none());
    }

    #[test]
    fn saves_and_reloads_a_document() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("hosts.json");
        let document = HostFileDocument::new(vec![HostEntry {
            id: "vps-01".to_owned(),
            name: Some("VPS".to_owned()),
            hostname: "203.0.113.10".to_owned(),
            port: 2222,
            username: "deploy".to_owned(),
            auth: AuthSpec::PrivateKey {
                path: "~/.ssh/id_ed25519".to_owned(),
                passphrase_env: None,
            },
            host_key: HostKeySpec::KnownHosts {
                path: Some("~/.ssh/known_hosts".to_owned()),
            },
            connect_timeout_secs: Some(20),
            keepalive_secs: Some(30),
            keepalive_max: Some(3),
            inactivity_timeout_secs: None,
        }]);

        document.save(&path).expect("save hosts");
        let loaded = HostFileDocument::load(&path).expect("load hosts");
        assert_eq!(loaded, document);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn upsert_and_remove_update_document_entries() {
        let mut document = HostFileDocument::default();
        document.upsert(HostEntry {
            id: "host-1".to_owned(),
            name: None,
            hostname: "one.example".to_owned(),
            port: 22,
            username: "user".to_owned(),
            auth: AuthSpec::PrivateKey {
                path: "/tmp/id".to_owned(),
                passphrase_env: None,
            },
            host_key: HostKeySpec::default(),
            connect_timeout_secs: None,
            keepalive_secs: None,
            keepalive_max: None,
            inactivity_timeout_secs: None,
        });
        assert_eq!(document.hosts.len(), 1);
        assert_eq!(
            document.get("host-1").expect("host").display_name(),
            "host-1"
        );

        let mut replacement = document.hosts[0].clone();
        replacement.name = Some("Renamed".to_owned());
        document.upsert(replacement);
        assert_eq!(document.hosts.len(), 1);
        assert_eq!(document.hosts[0].display_name(), "Renamed");

        assert!(document.remove("host-1"));
        assert!(document.hosts.is_empty());
    }
}
