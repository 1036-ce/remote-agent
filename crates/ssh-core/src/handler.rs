use std::path::{Path, PathBuf};

use russh::client;
use russh::keys::{PublicKey, PublicKeyOrCertificate, check_known_hosts_path};

use crate::config::HostKeyPolicy;
use crate::error::SshError;

pub(crate) struct ClientHandler {
    host: String,
    port: u16,
    policy: HostKeyPolicy,
}

impl ClientHandler {
    pub(crate) fn new(host: String, port: u16, policy: HostKeyPolicy) -> Self {
        Self { host, port, policy }
    }

    fn verify_host_key(&self, key: &PublicKey) -> Result<(), SshError> {
        match &self.policy {
            HostKeyPolicy::Pinned(expected) => {
                // Compare key material only: OpenSSH public key files carry a
                // comment, while keys received on the wire do not.
                if key.key_data() == expected.key_data() {
                    Ok(())
                } else {
                    Err(SshError::HostKey {
                        host: self.host.clone(),
                        port: self.port,
                        reason: "pinned host key does not match".to_owned(),
                    })
                }
            }
            HostKeyPolicy::KnownHosts(path) => {
                let path = resolve_known_hosts_path(path.as_deref())?;
                match check_known_hosts_path(&self.host, self.port, key, &path) {
                    Ok(true) => Ok(()),
                    Ok(false) => Err(SshError::HostKey {
                        host: self.host.clone(),
                        port: self.port,
                        reason: format!("host key is not present in {}", path.display()),
                    }),
                    Err(error) => Err(SshError::HostKey {
                        host: self.host.clone(),
                        port: self.port,
                        reason: error.to_string(),
                    }),
                }
            }
        }
    }
}

impl client::Handler for ClientHandler {
    type Error = SshError;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = server_public_key.public_key();
        self.verify_host_key(&key)?;
        Ok(true)
    }
}

fn resolve_known_hosts_path(path: Option<&Path>) -> Result<PathBuf, SshError> {
    if let Some(path) = path {
        return Ok(path.to_path_buf());
    }

    let home = std::env::var_os("HOME").ok_or_else(|| {
        SshError::Config("HOME is not set; cannot locate the default known_hosts file".to_owned())
    })?;

    Ok(PathBuf::from(home).join(".ssh").join("known_hosts"))
}
