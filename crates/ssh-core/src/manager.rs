use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use remote_common::HostId;
use tokio::sync::Mutex;

use crate::config::{ConnectionStatus, HostConfig, SshConnectOptions};
use crate::connection::SshConnection;
use crate::error::{Result, SshError};

/// Reuses one authenticated connection per host.
///
/// Concurrent callers for the same host share the same connection, while
/// different hosts connect independently.
#[derive(Default)]
pub struct SshManager {
    entries: Mutex<HashMap<HostId, Arc<ConnectionSlot>>>,
}

struct ConnectionSlot {
    host: HostConfig,
    options: SshConnectOptions,
    connection: Mutex<Option<Arc<SshConnection>>>,
    status: AtomicU8,
}

impl SshManager {
    /// Creates an empty manager.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Connects to a host, reusing an existing live connection.
    ///
    /// The first call for a host stores `options`; later calls reuse those
    /// stored options until the host is disconnected or reconnected.
    pub async fn connect(
        &self,
        host: HostConfig,
        options: SshConnectOptions,
    ) -> Result<Arc<SshConnection>> {
        let slot = {
            let mut entries = self.entries.lock().await;
            entries
                .entry(host.id.clone())
                .or_insert_with(|| {
                    Arc::new(ConnectionSlot {
                        host: host.clone(),
                        options: options.clone(),
                        connection: Mutex::new(None),
                        status: AtomicU8::new(ConnectionStatus::Disconnected as u8),
                    })
                })
                .clone()
        };

        slot.ensure_connected().await
    }

    /// Returns an existing connection without opening a new one.
    pub async fn get(&self, id: &HostId) -> Option<Arc<SshConnection>> {
        let slot = self.entries.lock().await.get(id).cloned()?;
        slot.connection.lock().await.clone()
    }

    /// Returns the current status for a known host.
    pub async fn status(&self, id: &HostId) -> Option<ConnectionStatus> {
        let slot = self.entries.lock().await.get(id).cloned()?;
        let guard = slot.connection.lock().await;

        if let Some(connection) = guard.as_ref()
            && connection.is_closed().await
        {
            slot.set_status(ConnectionStatus::Disconnected);
        }

        Some(slot.status())
    }

    /// Forces a new connection for a known host.
    pub async fn reconnect(&self, id: &HostId) -> Result<Arc<SshConnection>> {
        let slot = self
            .entries
            .lock()
            .await
            .get(id)
            .cloned()
            .ok_or_else(|| SshError::Config(format!("host {id} has not been configured")))?;

        slot.reconnect().await
    }

    /// Disconnects and forgets a host.
    pub async fn disconnect(&self, id: &HostId) -> Result<()> {
        let slot = self.entries.lock().await.remove(id);
        let Some(slot) = slot else {
            return Ok(());
        };

        let connection = slot.connection.lock().await.take();
        let result = match connection {
            Some(connection) => connection.disconnect().await,
            None => Ok(()),
        };
        slot.set_status(ConnectionStatus::Disconnected);
        result
    }
}

impl ConnectionSlot {
    async fn ensure_connected(&self) -> Result<Arc<SshConnection>> {
        let mut guard = self.connection.lock().await;

        if let Some(connection) = guard.as_ref()
            && !connection.is_closed().await
        {
            self.set_status(ConnectionStatus::Connected);
            return Ok(Arc::clone(connection));
        }

        self.set_status(ConnectionStatus::Connecting);
        match SshConnection::connect(self.host.clone(), self.options.clone()).await {
            Ok(connection) => {
                let connection = Arc::new(connection);
                *guard = Some(Arc::clone(&connection));
                self.set_status(ConnectionStatus::Connected);
                Ok(connection)
            }
            Err(error) => {
                self.set_status(ConnectionStatus::Failed);
                Err(error)
            }
        }
    }

    async fn reconnect(&self) -> Result<Arc<SshConnection>> {
        let mut guard = self.connection.lock().await;

        self.set_status(ConnectionStatus::Reconnecting);
        if let Some(old) = guard.take() {
            let _ = old.disconnect().await;
        }

        match SshConnection::connect(self.host.clone(), self.options.clone()).await {
            Ok(connection) => {
                let connection = Arc::new(connection);
                *guard = Some(Arc::clone(&connection));
                self.set_status(ConnectionStatus::Connected);
                Ok(connection)
            }
            Err(error) => {
                self.set_status(ConnectionStatus::Failed);
                Err(error)
            }
        }
    }

    fn status(&self) -> ConnectionStatus {
        ConnectionStatus::from_u8(self.status.load(Ordering::Relaxed))
    }

    fn set_status(&self, status: ConnectionStatus) {
        self.status.store(status as u8, Ordering::Relaxed);
    }
}
