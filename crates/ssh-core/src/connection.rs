use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use russh::client;
use russh::keys::{PrivateKey, PrivateKeyWithHashAlg, load_secret_key};
use tokio::sync::Mutex;
use tokio::time::timeout;
use tracing::{debug, info, warn};

use crate::config::{AuthMethod, ConnectionStatus, HostConfig, SshConnectOptions};
use crate::error::{Result, SshError};
use crate::handler::ClientHandler;

/// A single authenticated SSH connection.
///
/// A connection can open multiple channels concurrently. Share it through an
/// `Arc`; channel creation is briefly serialized, but channel I/O is not.
pub struct SshConnection {
    host: HostConfig,
    handle: Mutex<client::Handle<ClientHandler>>,
    status: AtomicU8,
}

enum PreparedAuth {
    PrivateKey(Arc<PrivateKey>),
    Password(String),
}

impl SshConnection {
    /// Connects and authenticates to `host`.
    pub async fn connect(host: HostConfig, options: SshConnectOptions) -> Result<Self> {
        validate(&host, &options)?;

        let prepared_auth = match &options.auth {
            AuthMethod::PrivateKey { path, passphrase } => {
                let key = load_secret_key(path, passphrase.as_deref())?;
                PreparedAuth::PrivateKey(Arc::new(key))
            }
            AuthMethod::Password(password) => PreparedAuth::Password(password.clone()),
        };

        let client_config = Arc::new(client::Config {
            keepalive_interval: options.keepalive_interval,
            keepalive_max: options.keepalive_max,
            inactivity_timeout: options.inactivity_timeout,
            nodelay: true,
            ..client::Config::default()
        });

        let handler = ClientHandler::new(
            host.hostname.clone(),
            host.port,
            options.host_key_policy.clone(),
        );

        debug!(
            host = %host.hostname,
            port = host.port,
            username = %host.username,
            "connecting to SSH host"
        );

        let connect_result = timeout(
            options.connect_timeout,
            client::connect(client_config, (host.hostname.as_str(), host.port), handler),
        )
        .await;

        let mut handle = match connect_result {
            Ok(Ok(handle)) => handle,
            Ok(Err(error)) => return Err(error),
            Err(_) => return Err(SshError::Timeout("SSH connection")),
        };

        let auth_kind = match &prepared_auth {
            PreparedAuth::PrivateKey(_) => "publickey",
            PreparedAuth::Password(_) => "password",
        };

        let auth_result = timeout(
            options.connect_timeout,
            authenticate(&mut handle, &host, prepared_auth),
        )
        .await;

        let auth_result = match auth_result {
            Ok(Ok(result)) => result,
            Ok(Err(error)) => return Err(error),
            Err(_) => return Err(SshError::Timeout("SSH authentication")),
        };

        if !auth_result.success() {
            warn!(
                host = %host.hostname,
                port = host.port,
                method = auth_kind,
                "SSH authentication rejected"
            );
            return Err(SshError::Authentication(auth_kind));
        }

        info!(
            host = %host.hostname,
            port = host.port,
            method = auth_kind,
            "SSH connection authenticated"
        );

        Ok(Self {
            host,
            handle: Mutex::new(handle),
            status: AtomicU8::new(ConnectionStatus::Connected as u8),
        })
    }

    /// Returns the configured host.
    #[must_use]
    pub fn host(&self) -> &HostConfig {
        &self.host
    }

    /// Returns the current runtime status.
    #[must_use]
    pub fn status(&self) -> ConnectionStatus {
        ConnectionStatus::from_u8(self.status.load(Ordering::Relaxed))
    }

    /// Returns whether the underlying session has closed.
    pub async fn is_closed(&self) -> bool {
        let handle = self.handle.lock().await;
        let closed = handle.is_closed();
        drop(handle);

        if closed {
            self.set_status(ConnectionStatus::Disconnected);
        }

        closed
    }

    /// Gracefully disconnects the connection.
    pub async fn disconnect(&self) -> Result<()> {
        let handle = self.handle.lock().await;

        let result = if handle.is_closed() {
            Ok(())
        } else {
            handle
                .disconnect(russh::Disconnect::ByApplication, "", "en")
                .await
                .map_err(SshError::from)
        };

        drop(handle);
        self.set_status(ConnectionStatus::Disconnected);
        result
    }

    pub(crate) async fn open_session(&self) -> Result<russh::Channel<client::Msg>> {
        let handle = self.handle.lock().await;

        if handle.is_closed() {
            drop(handle);
            self.set_status(ConnectionStatus::Disconnected);
            return Err(SshError::ConnectionClosed);
        }

        let channel = handle.channel_open_session().await?;
        drop(handle);
        Ok(channel)
    }

    fn set_status(&self, status: ConnectionStatus) {
        self.status.store(status as u8, Ordering::Relaxed);
    }
}

async fn authenticate(
    handle: &mut client::Handle<ClientHandler>,
    host: &HostConfig,
    prepared: PreparedAuth,
) -> Result<client::AuthResult> {
    match prepared {
        PreparedAuth::PrivateKey(key) => {
            let hash_alg = handle.best_supported_rsa_hash().await?.flatten();
            let key = PrivateKeyWithHashAlg::new(key, hash_alg);
            Ok(handle.authenticate_publickey(&host.username, key).await?)
        }
        PreparedAuth::Password(password) => Ok(handle
            .authenticate_password(&host.username, password)
            .await?),
    }
}

fn validate(host: &HostConfig, options: &SshConnectOptions) -> Result<()> {
    if host.hostname.trim().is_empty() {
        return Err(SshError::Config("hostname must not be empty".to_owned()));
    }
    if host.username.trim().is_empty() {
        return Err(SshError::Config("username must not be empty".to_owned()));
    }
    if host.port == 0 {
        return Err(SshError::Config("port must not be zero".to_owned()));
    }
    if options.connect_timeout.is_zero() {
        return Err(SshError::Config(
            "connect timeout must be greater than zero".to_owned(),
        ));
    }
    if options.keepalive_max == 0 {
        return Err(SshError::Config(
            "keepalive_max must be greater than zero".to_owned(),
        ));
    }
    match &options.auth {
        AuthMethod::PrivateKey { path, .. } if path.as_os_str().is_empty() => Err(
            SshError::Config("private key path must not be empty".to_owned()),
        ),
        AuthMethod::Password(password) if password.is_empty() => {
            Err(SshError::Config("password must not be empty".to_owned()))
        }
        _ => Ok(()),
    }
}
