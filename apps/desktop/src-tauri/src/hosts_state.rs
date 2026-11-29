use std::path::PathBuf;
use std::sync::Arc;

use remote_common::HostId;
use remote_core::{
    DynamicHostCatalog, HostCatalog, HostEntry, HostFileDocument, HostInfo,
    load_host_catalog_if_exists,
};
use serde::Serialize;
use ssh_core::SshManager;
use tokio::sync::Mutex;
use tracing::{info, warn};

struct HostConfigInner {
    document: Option<HostFileDocument>,
    error: Option<String>,
}

/// Owns the editable hosts document and the live dynamic catalog.
pub struct HostConfigState {
    /// Canonical `hosts.json` path.
    pub path: PathBuf,
    /// Catalog shared with `RemoteCore`, tools, and the HTTP MCP server.
    pub catalog: Arc<DynamicHostCatalog>,
    inner: Mutex<HostConfigInner>,
}

/// Frontend snapshot of the host document.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostsSnapshot {
    /// Canonical `hosts.json` path.
    pub path: String,
    /// Parse or validation error, when the file cannot be used.
    pub error: Option<String>,
    /// Editable host entries.
    pub hosts: Vec<HostEntry>,
}

impl HostConfigState {
    /// Loads the host document and builds the initial dynamic catalog.
    #[must_use]
    pub fn load(path: PathBuf) -> Self {
        let loaded = load_document(&path);
        Self {
            path,
            catalog: Arc::new(loaded.catalog),
            inner: Mutex::new(HostConfigInner {
                document: loaded.document,
                error: loaded.error,
            }),
        }
    }

    /// Returns the current document snapshot.
    pub async fn snapshot(&self) -> HostsSnapshot {
        let inner = self.inner.lock().await;
        HostsSnapshot {
            path: self.path.display().to_string(),
            error: inner.error.clone(),
            hosts: inner
                .document
                .as_ref()
                .map(|document| document.hosts.clone())
                .unwrap_or_default(),
        }
    }

    /// Inserts or updates one host, validates, persists, and reloads the live
    /// catalog. An existing connection for the host is closed so new options
    /// take effect on the next operation.
    pub async fn save_host(
        &self,
        entry: HostEntry,
        ssh: &SshManager,
    ) -> Result<HostsSnapshot, String> {
        let mut inner = self.inner.lock().await;
        let Some(document) = inner.document.as_ref() else {
            return Err(
                "hosts.json could not be parsed; fix the file before editing hosts".to_owned(),
            );
        };

        let mut next = document.clone();
        next.upsert(entry.clone());
        let catalog = next.build_catalog().map_err(|error| error.to_string())?;
        next.save(&self.path).map_err(|error| error.to_string())?;
        self.catalog
            .replace_all(catalog.into_hosts())
            .map_err(|error| error.to_string())?;

        inner.document = Some(next);
        inner.error = None;
        drop(inner);

        info!(host = %entry.id, "host configuration saved");
        if let Err(error) = ssh.disconnect(&HostId::new(entry.id.as_str())).await {
            warn!(host = %entry.id, %error, "failed to close old host connection");
        }

        Ok(self.snapshot().await)
    }

    /// Removes a host, persists the document, and disconnects it.
    pub async fn delete_host(&self, id: &str, ssh: &SshManager) -> Result<HostsSnapshot, String> {
        let mut inner = self.inner.lock().await;
        let Some(document) = inner.document.as_ref() else {
            return Err(
                "hosts.json could not be parsed; fix the file before editing hosts".to_owned(),
            );
        };

        let mut next = document.clone();
        if !next.remove(id) {
            drop(inner);
            return Ok(self.snapshot().await);
        }

        let catalog = next.build_catalog().map_err(|error| error.to_string())?;
        next.save(&self.path).map_err(|error| error.to_string())?;
        self.catalog
            .replace_all(catalog.into_hosts())
            .map_err(|error| error.to_string())?;

        inner.document = Some(next);
        inner.error = None;
        drop(inner);

        info!(host = %id, "host configuration deleted");
        if let Err(error) = ssh.disconnect(&HostId::new(id)).await {
            warn!(host = %id, %error, "failed to close deleted host connection");
        }

        Ok(self.snapshot().await)
    }

    /// Reloads the document from disk, for external edits or a retry.
    pub async fn reload(&self) -> Result<HostsSnapshot, String> {
        let loaded = load_document(&self.path);
        self.catalog
            .replace_all(loaded.catalog_hosts)
            .map_err(|error| error.to_string())?;

        let mut inner = self.inner.lock().await;
        inner.document = loaded.document;
        inner.error = loaded.error;
        drop(inner);

        Ok(self.snapshot().await)
    }

    /// Returns current host views and connection status.
    pub async fn host_infos(&self, ssh: &SshManager) -> Vec<HostInfo> {
        let mut hosts = Vec::new();
        for host in self.catalog.list() {
            let status = ssh
                .status(&host.config.id)
                .await
                .unwrap_or(ssh_core::ConnectionStatus::Disconnected);
            hosts.push(HostInfo::from_config(&host.config, status));
        }
        hosts
    }
}

struct LoadedHosts {
    document: Option<HostFileDocument>,
    error: Option<String>,
    catalog: DynamicHostCatalog,
    catalog_hosts: Vec<remote_core::ManagedHost>,
}

fn load_document(path: &PathBuf) -> LoadedHosts {
    let static_catalog = match load_host_catalog_if_exists(path) {
        Ok(Some(catalog)) => catalog,
        Ok(None) => {
            return LoadedHosts {
                document: Some(HostFileDocument::default()),
                error: None,
                catalog: DynamicHostCatalog::empty(),
                catalog_hosts: Vec::new(),
            };
        }
        Err(error) => {
            // Parse errors leave the document unavailable; validation errors
            // (for example a missing password env var) keep it editable.
            let document = HostFileDocument::load(path).ok();
            return LoadedHosts {
                document,
                error: Some(error.to_string()),
                catalog: DynamicHostCatalog::empty(),
                catalog_hosts: Vec::new(),
            };
        }
    };

    let document = HostFileDocument::load(path).ok();
    let catalog_hosts = static_catalog.into_hosts();
    let catalog = DynamicHostCatalog::try_new(catalog_hosts.clone()).unwrap_or_default();
    LoadedHosts {
        document,
        error: None,
        catalog,
        catalog_hosts,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use remote_core::{AuthSpec, HostKeySpec};

    fn entry(id: &str) -> HostEntry {
        HostEntry {
            id: id.to_owned(),
            name: Some("Test".to_owned()),
            hostname: "203.0.113.10".to_owned(),
            port: 22,
            username: "deploy".to_owned(),
            auth: AuthSpec::PrivateKey {
                path: "/tmp/id_ed25519".to_owned(),
                passphrase_env: None,
            },
            host_key: HostKeySpec::default(),
            connect_timeout_secs: Some(15),
            keepalive_secs: Some(30),
            keepalive_max: Some(3),
            inactivity_timeout_secs: None,
        }
    }

    #[tokio::test]
    async fn loads_saves_and_deletes_hosts() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("hosts.json");
        let state = HostConfigState::load(path.clone());
        let ssh = SshManager::new();

        let snapshot = state.snapshot().await;
        assert!(snapshot.error.is_none());
        assert!(snapshot.hosts.is_empty());

        let saved = state
            .save_host(entry("host-1"), &ssh)
            .await
            .expect("save host");
        assert_eq!(saved.hosts.len(), 1);
        assert_eq!(saved.hosts[0].id, "host-1");
        assert!(path.exists());
        assert!(state.catalog.get(&HostId::new("host-1")).is_some());

        let deleted = state
            .delete_host("host-1", &ssh)
            .await
            .expect("delete host");
        assert!(deleted.hosts.is_empty());
        assert!(state.catalog.get(&HostId::new("host-1")).is_none());
    }

    #[tokio::test]
    async fn invalid_file_blocks_edits_until_fixed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("hosts.json");
        std::fs::write(&path, "{not json").expect("write invalid hosts");
        let state = HostConfigState::load(path.clone());
        let snapshot = state.snapshot().await;
        assert!(snapshot.error.is_some());
        assert!(snapshot.hosts.is_empty());

        let error = state
            .save_host(entry("host-1"), &SshManager::new())
            .await
            .expect_err("save should be blocked");
        assert!(error.contains("could not be parsed"));
    }
}
