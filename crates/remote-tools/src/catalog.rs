use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use remote_common::HostId;
use serde::{Deserialize, Serialize};
use ssh_core::{ConnectionStatus, HostConfig, SshConnectOptions};

use crate::error::ToolError;

/// A configured host and the options used to connect to it.
#[derive(Debug, Clone)]
pub struct ManagedHost {
    /// Public connection metadata.
    pub config: HostConfig,
    /// Authentication and transport options, which may include secrets.
    pub options: SshConnectOptions,
}

impl ManagedHost {
    /// Creates a managed host.
    #[must_use]
    pub fn new(config: HostConfig, options: SshConnectOptions) -> Self {
        Self { config, options }
    }
}

/// Read-only view of a host safe to return through a tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostInfo {
    /// Stable host identifier.
    pub id: HostId,
    /// Display name.
    pub name: String,
    /// Hostname or address.
    pub hostname: String,
    /// TCP port.
    pub port: u16,
    /// Remote username.
    pub username: String,
    /// Current connection status.
    pub status: ConnectionStatus,
}

impl HostInfo {
    /// Builds a public host view from a configuration and connection status.
    #[must_use]
    pub fn from_config(config: &HostConfig, status: ConnectionStatus) -> Self {
        Self {
            id: config.id.clone(),
            name: config.name.clone(),
            hostname: config.hostname.clone(),
            port: config.port,
            username: config.username.clone(),
            status,
        }
    }
}

/// Source of configured hosts.
pub trait HostCatalog: Send + Sync {
    /// Returns all configured hosts, sorted by identifier.
    fn list(&self) -> Vec<ManagedHost>;

    /// Returns one host by identifier.
    fn get(&self, id: &HostId) -> Option<ManagedHost>;

    /// Returns whether a host is configured.
    fn contains(&self, id: &HostId) -> bool {
        self.get(id).is_some()
    }
}

/// Immutable in-memory host catalog.
#[derive(Debug, Clone, Default)]
pub struct StaticHostCatalog {
    hosts: HashMap<HostId, ManagedHost>,
}

impl StaticHostCatalog {
    /// Creates an empty catalog.
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// Creates a catalog from hosts, rejecting duplicate identifiers.
    pub fn try_new(hosts: impl IntoIterator<Item = ManagedHost>) -> Result<Self, ToolError> {
        let mut catalog = Self::empty();

        for host in hosts {
            let id = host.config.id.clone();
            if catalog.hosts.insert(id.clone(), host).is_some() {
                return Err(ToolError::InvalidArgument(format!(
                    "duplicate host id: {id}"
                )));
            }
        }

        Ok(catalog)
    }

    /// Adds a host, rejecting a duplicate identifier.
    pub fn insert(&mut self, host: ManagedHost) -> Result<(), ToolError> {
        let id = host.config.id.clone();
        if self.hosts.contains_key(&id) {
            return Err(ToolError::InvalidArgument(format!(
                "duplicate host id: {id}"
            )));
        }
        self.hosts.insert(id, host);
        Ok(())
    }

    /// Returns the number of configured hosts.
    #[must_use]
    pub fn len(&self) -> usize {
        self.hosts.len()
    }

    /// Returns whether the catalog is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.hosts.is_empty()
    }

    /// Converts the catalog into a shared trait object.
    #[must_use]
    pub fn into_arc(self) -> Arc<dyn HostCatalog> {
        Arc::new(self)
    }

    /// Consumes the catalog and returns its hosts.
    #[must_use]
    pub fn into_hosts(self) -> Vec<ManagedHost> {
        self.hosts.into_values().collect()
    }
}

impl HostCatalog for StaticHostCatalog {
    fn list(&self) -> Vec<ManagedHost> {
        let mut hosts: Vec<_> = self.hosts.values().cloned().collect();
        hosts.sort_by(|left, right| left.config.id.cmp(&right.config.id));
        hosts
    }

    fn get(&self, id: &HostId) -> Option<ManagedHost> {
        self.hosts.get(id).cloned()
    }
}

/// Mutable host catalog used by the desktop host editor.
///
/// Reads are brief and synchronous; writes replace the whole map so readers
/// never observe a partially updated catalog.
#[derive(Debug, Default)]
pub struct DynamicHostCatalog {
    hosts: RwLock<HashMap<HostId, ManagedHost>>,
}

impl DynamicHostCatalog {
    /// Creates an empty dynamic catalog.
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// Creates a catalog from hosts, rejecting duplicate identifiers.
    pub fn try_new(hosts: impl IntoIterator<Item = ManagedHost>) -> Result<Self, ToolError> {
        let catalog = Self::empty();
        catalog.replace_all(hosts)?;
        Ok(catalog)
    }

    /// Replaces every host, rejecting duplicate identifiers.
    pub fn replace_all(
        &self,
        hosts: impl IntoIterator<Item = ManagedHost>,
    ) -> Result<(), ToolError> {
        let mut next = HashMap::new();
        for host in hosts {
            let id = host.config.id.clone();
            if next.insert(id.clone(), host).is_some() {
                return Err(ToolError::InvalidArgument(format!(
                    "duplicate host id: {id}"
                )));
            }
        }

        *self
            .hosts
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = next;
        Ok(())
    }

    /// Inserts or replaces one host.
    pub fn upsert(&self, host: ManagedHost) -> Option<ManagedHost> {
        self.hosts
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(host.config.id.clone(), host)
    }

    /// Removes one host.
    pub fn remove(&self, id: &HostId) -> Option<ManagedHost> {
        self.hosts
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id)
    }

    /// Returns the number of configured hosts.
    #[must_use]
    pub fn len(&self) -> usize {
        self.hosts
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    /// Returns whether the catalog is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Converts the catalog into a shared trait object.
    #[must_use]
    pub fn into_arc(self) -> Arc<dyn HostCatalog> {
        Arc::new(self)
    }

    /// Returns a shared handle that still supports mutation.
    #[must_use]
    pub fn shared(self) -> Arc<Self> {
        Arc::new(self)
    }
}

impl HostCatalog for DynamicHostCatalog {
    fn list(&self) -> Vec<ManagedHost> {
        let mut hosts: Vec<_> = self
            .hosts
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        hosts.sort_by(|left, right| left.config.id.cmp(&right.config.id));
        hosts
    }

    fn get(&self, id: &HostId) -> Option<ManagedHost> {
        self.hosts
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(id)
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use ssh_core::{AuthMethod, HostConfig, SshConnectOptions};

    use super::*;

    fn host(id: &str) -> ManagedHost {
        ManagedHost::new(
            HostConfig::new(id, id, "127.0.0.1", 22, "tester"),
            SshConnectOptions::new(AuthMethod::password("test")),
        )
    }

    #[test]
    fn catalog_rejects_duplicate_ids() {
        let error =
            StaticHostCatalog::try_new([host("one"), host("one")]).expect_err("duplicate host id");
        assert!(matches!(error, ToolError::InvalidArgument(_)));
    }

    #[test]
    fn catalog_lists_hosts_in_identifier_order() {
        let catalog = StaticHostCatalog::try_new([host("beta"), host("alpha")]).expect("catalog");
        let ids: Vec<_> = catalog
            .list()
            .into_iter()
            .map(|host| host.config.id.to_string())
            .collect();
        assert_eq!(ids, ["alpha", "beta"]);
    }

    #[test]
    fn duplicate_insert_does_not_replace_the_existing_host() {
        let mut catalog = StaticHostCatalog::try_new([host("one")]).expect("catalog");
        let error = catalog.insert(host("one")).expect_err("duplicate insert");
        assert!(matches!(error, ToolError::InvalidArgument(_)));
        assert_eq!(catalog.len(), 1);
        assert_eq!(
            catalog
                .get(&remote_common::HostId::new("one"))
                .expect("existing host")
                .config
                .hostname,
            "127.0.0.1"
        );
    }

    #[test]
    fn dynamic_catalog_replaces_and_upserts_hosts() {
        let catalog = DynamicHostCatalog::try_new([host("beta"), host("alpha")]).expect("catalog");
        assert_eq!(catalog.len(), 2);
        assert_eq!(
            catalog.list().first().expect("first").config.id.as_str(),
            "alpha"
        );

        catalog
            .replace_all([host("gamma")])
            .expect("replace catalog");
        assert_eq!(catalog.len(), 1);
        assert!(catalog.get(&remote_common::HostId::new("alpha")).is_none());
        assert!(catalog.get(&remote_common::HostId::new("gamma")).is_some());

        catalog.upsert(host("delta"));
        assert_eq!(catalog.len(), 2);
        assert!(
            catalog
                .remove(&remote_common::HostId::new("delta"))
                .is_some()
        );
        assert_eq!(catalog.len(), 1);
    }

    #[test]
    fn dynamic_catalog_rejects_duplicate_replacement() {
        let catalog = DynamicHostCatalog::empty();
        let error = catalog
            .replace_all([host("same"), host("same")])
            .expect_err("duplicate");
        assert!(matches!(error, ToolError::InvalidArgument(_)));
        assert!(catalog.is_empty());
    }
}
