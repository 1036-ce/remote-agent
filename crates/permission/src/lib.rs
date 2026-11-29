//! Permission modes, trusted scopes, and approval decisions.
//!
//! The permission layer is deliberately transport-agnostic. Tool
//! implementations build a [`PermissionRequest`] and call
//! [`PermissionService::check`]. The service either allows the operation
//! immediately, asks an [`Approver`] for a decision, or rejects it.
//!
//! `Trusted` mode is never unrestricted: callers must configure an explicit
//! tool scope, host scope, and local/remote path roots.

#![forbid(unsafe_code)]

use std::collections::HashSet;
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;

use async_trait::async_trait;
use remote_common::HostId;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::{debug, info};

/// How mutating operations are authorized.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PermissionMode {
    /// Only read-only operations are allowed.
    ReadOnly,
    /// Mutating operations require an approval decision.
    Confirm,
    /// Operations inside an explicit trusted scope are allowed without a prompt.
    Trusted,
}

impl PermissionMode {
    /// Returns the stable lowercase name used by configuration and tooling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::Confirm => "confirm",
            Self::Trusted => "trusted",
        }
    }
}

impl fmt::Display for PermissionMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for PermissionMode {
    type Err = PermissionError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "read-only" | "readonly" | "read_only" => Ok(Self::ReadOnly),
            "confirm" => Ok(Self::Confirm),
            "trusted" => Ok(Self::Trusted),
            other => Err(PermissionError::InvalidRequest(format!(
                "unknown permission mode: {other}"
            ))),
        }
    }
}

/// Bounded authority granted to `Trusted` mode.
///
/// An empty scope denies every operation that reaches the trusted policy.
/// Tools must still be listed explicitly, even when they are read-only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedScope {
    /// Hosts on which tools may operate.
    pub allowed_hosts: HashSet<HostId>,
    /// Tool names that may operate.
    pub allowed_tools: HashSet<String>,
    /// Local filesystem roots for file tools.
    pub local_roots: Vec<PathBuf>,
    /// Remote absolute path roots for file tools.
    pub remote_roots: Vec<String>,
}

impl TrustedScope {
    /// Adds a host to the trusted scope.
    #[must_use]
    pub fn with_host(mut self, host: impl Into<HostId>) -> Self {
        self.allowed_hosts.insert(host.into());
        self
    }

    /// Adds a tool to the trusted scope.
    #[must_use]
    pub fn with_tool(mut self, tool: impl Into<String>) -> Self {
        self.allowed_tools.insert(tool.into());
        self
    }

    /// Adds a local filesystem root.
    #[must_use]
    pub fn with_local_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.local_roots.push(root.into());
        self
    }

    /// Adds a remote absolute path root.
    #[must_use]
    pub fn with_remote_root(mut self, root: impl Into<String>) -> Self {
        self.remote_roots.push(root.into());
        self
    }

    /// Returns whether the tool is listed in the scope.
    #[must_use]
    pub fn allows_tool(&self, tool: &str) -> bool {
        self.allowed_tools.contains(tool)
    }

    /// Returns whether the host is listed in the scope.
    #[must_use]
    pub fn allows_host(&self, host: &HostId) -> bool {
        self.allowed_hosts.contains(host)
    }

    /// Returns whether every local path falls under a configured root.
    #[must_use]
    pub fn allows_local_paths(&self, paths: &[PathBuf]) -> bool {
        paths.iter().all(|path| {
            let Some(path) = normalize_local(path) else {
                return false;
            };
            self.local_roots
                .iter()
                .any(|root| normalize_local(root).is_some_and(|root| path.starts_with(root)))
        })
    }

    /// Returns whether every remote path falls under a configured root.
    #[must_use]
    pub fn allows_remote_paths(&self, paths: &[String]) -> bool {
        paths.iter().all(|path| {
            let Some(path) = normalize_remote(path) else {
                return false;
            };
            self.remote_roots.iter().any(|root| {
                normalize_remote(root).is_some_and(|root| remote_path_is_within(&path, &root))
            })
        })
    }
}

/// Details of an operation for which permission is requested.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionRequest {
    /// MCP/tool name.
    pub tool: String,
    /// Target host, when the tool targets one.
    pub host_id: Option<HostId>,
    /// Whether the operation only reads remote or local state.
    pub read_only: bool,
    /// Local paths involved in the operation.
    pub local_paths: Vec<PathBuf>,
    /// Remote paths involved in the operation.
    pub remote_paths: Vec<String>,
    /// Short human-readable description shown to an approver.
    pub summary: String,
}

impl PermissionRequest {
    /// Creates a request for a tool.
    #[must_use]
    pub fn new(tool: impl Into<String>, read_only: bool) -> Self {
        Self {
            tool: tool.into(),
            host_id: None,
            read_only,
            local_paths: Vec::new(),
            remote_paths: Vec::new(),
            summary: String::new(),
        }
    }

    /// Sets the target host.
    #[must_use]
    pub fn with_host(mut self, host_id: impl Into<HostId>) -> Self {
        self.host_id = Some(host_id.into());
        self
    }

    /// Adds a local path.
    #[must_use]
    pub fn with_local_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.local_paths.push(path.into());
        self
    }

    /// Adds a remote path.
    #[must_use]
    pub fn with_remote_path(mut self, path: impl Into<String>) -> Self {
        self.remote_paths.push(path.into());
        self
    }

    /// Sets the summary shown to an approver.
    #[must_use]
    pub fn with_summary(mut self, summary: impl Into<String>) -> Self {
        self.summary = summary.into();
        self
    }
}

/// Result of an approval request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", content = "reason", rename_all = "snake_case")]
pub enum PermissionDecision {
    /// The operation may proceed.
    Allow,
    /// The operation must not proceed.
    Deny(String),
}

/// Decides whether a mutating operation may proceed in `Confirm` mode.
#[async_trait]
pub trait Approver: Send + Sync {
    /// Returns the approval decision for `request`.
    async fn approve(&self, request: &PermissionRequest) -> PermissionDecision;
}

/// An approver that allows every request. Intended for tests and explicit
/// development setups, never as an implicit default.
#[derive(Debug, Clone, Copy, Default)]
pub struct AutoApprove;

#[async_trait]
impl Approver for AutoApprove {
    async fn approve(&self, _request: &PermissionRequest) -> PermissionDecision {
        PermissionDecision::Allow
    }
}

/// An approver that denies every request.
#[derive(Debug, Clone, Copy, Default)]
pub struct AutoDeny;

#[async_trait]
impl Approver for AutoDeny {
    async fn approve(&self, _request: &PermissionRequest) -> PermissionDecision {
        PermissionDecision::Deny("no interactive approver is available".to_owned())
    }
}

/// Evaluates permission requests.
pub struct PermissionService {
    mode: PermissionMode,
    trusted_scope: TrustedScope,
    approver: Arc<dyn Approver>,
}

impl PermissionService {
    /// Creates a service for a mode, trusted scope, and approval handler.
    #[must_use]
    pub fn new(
        mode: PermissionMode,
        trusted_scope: TrustedScope,
        approver: Arc<dyn Approver>,
    ) -> Self {
        Self {
            mode,
            trusted_scope,
            approver,
        }
    }

    /// Creates a read-only service.
    #[must_use]
    pub fn read_only() -> Self {
        Self::new(
            PermissionMode::ReadOnly,
            TrustedScope::default(),
            Arc::new(AutoDeny),
        )
    }

    /// Returns the configured mode.
    #[must_use]
    pub fn mode(&self) -> PermissionMode {
        self.mode
    }

    /// Returns the configured trusted scope.
    #[must_use]
    pub fn trusted_scope(&self) -> &TrustedScope {
        &self.trusted_scope
    }

    /// Checks a request, returning an error when it is not permitted.
    pub async fn check(&self, request: &PermissionRequest) -> Result<(), PermissionError> {
        if request.tool.trim().is_empty() {
            return Err(PermissionError::InvalidRequest(
                "tool name must not be empty".to_owned(),
            ));
        }

        let result = match self.mode {
            PermissionMode::ReadOnly => {
                if request.read_only {
                    Ok(())
                } else {
                    Err(PermissionError::ReadOnlyDenied {
                        tool: request.tool.clone(),
                    })
                }
            }
            PermissionMode::Confirm => {
                if request.read_only {
                    Ok(())
                } else {
                    match self.approver.approve(request).await {
                        PermissionDecision::Allow => Ok(()),
                        PermissionDecision::Deny(reason) => {
                            Err(PermissionError::DeniedByApprover {
                                tool: request.tool.clone(),
                                reason,
                            })
                        }
                    }
                }
            }
            PermissionMode::Trusted => self.check_trusted(request),
        };

        match &result {
            Ok(()) => info!(
                tool = %request.tool,
                host = ?request.host_id,
                mode = %self.mode,
                read_only = request.read_only,
                "permission allowed"
            ),
            Err(error) => info!(
                tool = %request.tool,
                host = ?request.host_id,
                mode = %self.mode,
                read_only = request.read_only,
                reason = %error,
                "permission denied"
            ),
        }

        if !request.local_paths.is_empty() || !request.remote_paths.is_empty() {
            debug!(
                local_paths = ?request.local_paths,
                remote_paths = ?request.remote_paths,
                "permission request paths"
            );
        }

        result
    }

    fn check_trusted(&self, request: &PermissionRequest) -> Result<(), PermissionError> {
        if !self.trusted_scope.allows_tool(&request.tool) {
            return Err(PermissionError::ToolNotInTrustedScope {
                tool: request.tool.clone(),
            });
        }

        if let Some(host) = &request.host_id
            && !self.trusted_scope.allows_host(host)
        {
            return Err(PermissionError::HostNotInTrustedScope {
                host: host.clone(),
                tool: request.tool.clone(),
            });
        }

        if !self.trusted_scope.allows_local_paths(&request.local_paths) {
            return Err(PermissionError::LocalPathNotInTrustedScope {
                tool: request.tool.clone(),
            });
        }

        if !self
            .trusted_scope
            .allows_remote_paths(&request.remote_paths)
        {
            return Err(PermissionError::RemotePathNotInTrustedScope {
                tool: request.tool.clone(),
            });
        }

        Ok(())
    }
}

impl fmt::Debug for PermissionService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PermissionService")
            .field("mode", &self.mode)
            .field("trusted_scope", &self.trusted_scope)
            .finish_non_exhaustive()
    }
}

/// Errors produced while evaluating a permission request.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum PermissionError {
    /// The request is malformed.
    #[error("invalid permission request: {0}")]
    InvalidRequest(String),

    /// Read-only mode rejected a mutating tool.
    #[error("tool {tool} is not allowed in read-only mode")]
    ReadOnlyDenied {
        /// Tool that was rejected.
        tool: String,
    },

    /// An approval handler rejected the operation.
    #[error("approval denied for {tool}: {reason}")]
    DeniedByApprover {
        /// Tool that was rejected.
        tool: String,
        /// Human-readable reason.
        reason: String,
    },

    /// The tool is not in the trusted scope.
    #[error("tool {tool} is not in the trusted scope")]
    ToolNotInTrustedScope {
        /// Tool that was rejected.
        tool: String,
    },

    /// The host is not in the trusted scope.
    #[error("host {host} is not in the trusted scope for {tool}")]
    HostNotInTrustedScope {
        /// Host that was rejected.
        host: HostId,
        /// Tool that was rejected.
        tool: String,
    },

    /// A local path is outside the trusted roots.
    #[error("a local path used by {tool} is outside the trusted roots")]
    LocalPathNotInTrustedScope {
        /// Tool that was rejected.
        tool: String,
    },

    /// A remote path is outside the trusted roots.
    #[error("a remote path used by {tool} is outside the trusted roots")]
    RemotePathNotInTrustedScope {
        /// Tool that was rejected.
        tool: String,
    },
}

fn normalize_local(path: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() {
        return None;
    }

    let absolute = std::path::absolute(path).ok()?;
    let mut normalized = PathBuf::new();

    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                normalized.push(component.as_os_str());
            }
        }
    }

    Some(normalized)
}

fn remote_path_is_within(path: &str, root: &str) -> bool {
    if root == "/" {
        return path.starts_with('/');
    }

    path == root
        || path
            .strip_prefix(root)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

fn normalize_remote(path: &str) -> Option<String> {
    let path = path.trim();
    if !path.starts_with('/') {
        return None;
    }

    let mut components = Vec::new();
    for component in path.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                components.pop()?;
            }
            other => components.push(other),
        }
    }

    let mut normalized = String::from("/");
    normalized.push_str(&components.join("/"));
    Some(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(tool: &str, read_only: bool) -> PermissionRequest {
        PermissionRequest::new(tool, read_only).with_host("host-1")
    }

    #[tokio::test]
    async fn read_only_allows_reads_and_denies_mutations() {
        let service = PermissionService::new(
            PermissionMode::ReadOnly,
            TrustedScope::default(),
            Arc::new(AutoApprove),
        );

        service
            .check(&request("ssh_list_dir", true))
            .await
            .expect("read-only operation");
        let error = service
            .check(&request("ssh_exec", false))
            .await
            .expect_err("mutation denied");
        assert!(matches!(error, PermissionError::ReadOnlyDenied { .. }));
    }

    #[tokio::test]
    async fn confirm_uses_the_approver_for_mutations() {
        let allow = PermissionService::new(
            PermissionMode::Confirm,
            TrustedScope::default(),
            Arc::new(AutoApprove),
        );
        allow
            .check(&request("ssh_exec", false))
            .await
            .expect("approved");

        let deny = PermissionService::new(
            PermissionMode::Confirm,
            TrustedScope::default(),
            Arc::new(AutoDeny),
        );
        let error = deny
            .check(&request("ssh_exec", false))
            .await
            .expect_err("denied");
        assert!(matches!(error, PermissionError::DeniedByApprover { .. }));
    }

    #[tokio::test]
    async fn trusted_requires_tool_host_and_paths() {
        let scope = TrustedScope::default()
            .with_tool("ssh_exec")
            .with_tool("ssh_upload")
            .with_host("host-1")
            .with_local_root("/tmp/remote-agent")
            .with_remote_root("/srv/app");
        let service = PermissionService::new(PermissionMode::Trusted, scope, Arc::new(AutoDeny));

        service
            .check(&request("ssh_exec", false))
            .await
            .expect("trusted exec");

        let mut missing_tool = request("ssh_download", false);
        missing_tool
            .local_paths
            .push(PathBuf::from("/tmp/remote-agent/out.txt"));
        let error = service
            .check(&missing_tool)
            .await
            .expect_err("tool not listed");
        assert!(matches!(
            error,
            PermissionError::ToolNotInTrustedScope { .. }
        ));

        let mut wrong_host = request("ssh_exec", false);
        wrong_host.host_id = Some(HostId::new("host-2"));
        let error = service
            .check(&wrong_host)
            .await
            .expect_err("host not listed");
        assert!(matches!(
            error,
            PermissionError::HostNotInTrustedScope { .. }
        ));

        let mut upload = request("ssh_upload", false);
        upload
            .local_paths
            .push(PathBuf::from("/tmp/remote-agent/input.txt"));
        upload.remote_paths.push("/srv/app/input.txt".to_owned());
        service.check(&upload).await.expect("trusted upload");

        upload.local_paths = vec![PathBuf::from("/etc/passwd")];
        let error = service
            .check(&upload)
            .await
            .expect_err("local path outside roots");
        assert!(matches!(
            error,
            PermissionError::LocalPathNotInTrustedScope { .. }
        ));

        upload.local_paths = vec![PathBuf::from("/tmp/remote-agent/input.txt")];
        upload.remote_paths = vec!["/srv/../../etc/passwd".to_owned()];
        let error = service
            .check(&upload)
            .await
            .expect_err("remote path outside roots");
        assert!(matches!(
            error,
            PermissionError::RemotePathNotInTrustedScope { .. }
        ));

        upload.remote_paths = vec!["/srv/application/input.txt".to_owned()];
        let error = service
            .check(&upload)
            .await
            .expect_err("sibling prefix must not match a root");
        assert!(matches!(
            error,
            PermissionError::RemotePathNotInTrustedScope { .. }
        ));
    }

    #[test]
    fn root_slash_allows_every_absolute_remote_path() {
        let scope = TrustedScope::default().with_remote_root("/");
        assert!(scope.allows_remote_paths(&["/etc/passwd".to_owned()]));
        assert!(scope.allows_remote_paths(&["/srv/app".to_owned()]));
        assert!(!scope.allows_remote_paths(&["relative/path".to_owned()]));
    }

    #[test]
    fn path_normalization_rejects_escapes() {
        assert_eq!(
            normalize_remote("/srv/app/../secret"),
            Some("/srv/secret".to_owned())
        );
        assert_eq!(normalize_remote("../etc/passwd"), None);
        assert_eq!(normalize_remote("/../../etc/passwd"), None);
        assert_eq!(normalize_remote("relative/path"), None);

        let normalized = normalize_local(Path::new("/tmp/remote-agent/../secret")).expect("path");
        assert_eq!(normalized, PathBuf::from("/tmp/secret"));
    }

    #[test]
    fn scope_requires_absolute_remote_roots() {
        let scope = TrustedScope::default().with_remote_root("srv/app");
        assert!(!scope.allows_remote_paths(&["/srv/app/file".to_owned()]));
    }

    #[test]
    fn permission_mode_parses_cli_names() {
        assert_eq!(
            "read-only".parse::<PermissionMode>().expect("mode"),
            PermissionMode::ReadOnly
        );
        assert_eq!(
            "trusted".parse::<PermissionMode>().expect("mode"),
            PermissionMode::Trusted
        );
        assert!("unknown".parse::<PermissionMode>().is_err());
    }
}
