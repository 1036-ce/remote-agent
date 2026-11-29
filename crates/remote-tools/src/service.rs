use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use permission::{PermissionRequest, PermissionService};
use remote_common::{HostId, TaskId};
use ssh_core::{ConnectionStatus, SshManager};
use task_manager::{TaskManager, TaskRequest, TaskStatus};
use tracing::debug;

use crate::catalog::{HostCatalog, HostInfo, ManagedHost};
use crate::error::{Result, ToolError};
use crate::tool::ToolName;
use crate::types::{DirectoryListing, FileContent, TaskView, TransferResult};

const MAX_COMMAND_BYTES: usize = 64 * 1024;
const MAX_PATH_BYTES: usize = 4096;
const MAX_ID_BYTES: usize = 256;
const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;
const MAX_REMOTE_READ_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);
const CANCEL_WAIT: Duration = Duration::from_secs(5);

/// Unified, transport-agnostic implementation of the Remote Agent tools.
pub struct ToolService {
    catalog: Arc<dyn HostCatalog>,
    ssh: Arc<SshManager>,
    tasks: Arc<TaskManager>,
    permissions: Arc<PermissionService>,
}

impl ToolService {
    /// Creates a tool service over the shared core components.
    #[must_use]
    pub fn new(
        catalog: Arc<dyn HostCatalog>,
        ssh: Arc<SshManager>,
        tasks: Arc<TaskManager>,
        permissions: Arc<PermissionService>,
    ) -> Self {
        Self {
            catalog,
            ssh,
            tasks,
            permissions,
        }
    }

    /// Lists configured hosts and their connection status.
    pub async fn list_hosts(&self) -> Result<Vec<HostInfo>> {
        self.authorize(
            PermissionRequest::new(ToolName::ListHosts.as_str(), true)
                .with_summary("list configured hosts"),
        )
        .await?;

        let mut hosts = Vec::new();
        for host in self.catalog.list() {
            hosts.push(self.host_info(&host).await);
        }
        Ok(hosts)
    }

    /// Returns one host and its current connection status.
    pub async fn get_host_status(&self, host_id: &HostId) -> Result<HostInfo> {
        validate_host_id(host_id)?;
        let host = self.host(host_id)?;
        self.authorize(
            PermissionRequest::new(ToolName::GetHostStatus.as_str(), true)
                .with_host(host_id.clone())
                .with_summary(format!("read connection status for host {host_id}")),
        )
        .await?;

        Ok(self.host_info(&host).await)
    }

    /// Opens or reuses a connection for a host.
    pub async fn connect(&self, host_id: &HostId) -> Result<HostInfo> {
        validate_host_id(host_id)?;
        let host = self.host(host_id)?;
        self.authorize(
            PermissionRequest::new(ToolName::SshConnect.as_str(), true)
                .with_host(host_id.clone())
                .with_summary(format!("connect to host {host_id}")),
        )
        .await?;

        self.ssh
            .connect(host.config.clone(), host.options.clone())
            .await?;
        Ok(self.host_info(&host).await)
    }

    /// Executes a command as a managed task.
    ///
    /// With `wait = true` the task is awaited; with `wait = false` the call
    /// returns the task identifier and current status for later polling.
    pub async fn exec(
        &self,
        host_id: &HostId,
        command: &str,
        timeout: Option<Duration>,
        max_output_bytes: Option<usize>,
        wait: bool,
    ) -> Result<TaskView> {
        validate_host_id(host_id)?;
        let command = command.trim();
        if command.is_empty() {
            return Err(ToolError::InvalidArgument(
                "command must not be empty".to_owned(),
            ));
        }
        if command.len() > MAX_COMMAND_BYTES {
            return Err(ToolError::InvalidArgument(format!(
                "command exceeds {MAX_COMMAND_BYTES} bytes"
            )));
        }
        if timeout.is_some_and(|timeout| timeout.is_zero() || timeout > MAX_TIMEOUT) {
            return Err(ToolError::InvalidArgument(
                "timeout must be between 1 second and 24 hours".to_owned(),
            ));
        }
        if max_output_bytes.is_some_and(|limit| limit == 0 || limit > MAX_OUTPUT_BYTES) {
            return Err(ToolError::InvalidArgument(format!(
                "max_output_bytes must be between 1 and {MAX_OUTPUT_BYTES}"
            )));
        }

        self.host(host_id)?;
        let preview: String = command.chars().take(200).collect();
        self.authorize(
            PermissionRequest::new(ToolName::SshExec.as_str(), false)
                .with_host(host_id.clone())
                .with_summary(format!("run command on host {host_id}: {preview}")),
        )
        .await?;

        let mut request = TaskRequest::new(host_id.clone(), command);
        if let Some(timeout) = timeout {
            request = request.with_timeout(timeout);
        }
        if let Some(limit) = max_output_bytes {
            request = request.with_max_output_bytes(limit);
        }

        let submitted = self.tasks.submit(request).await?;
        debug!(task_id = %submitted.id, host = %host_id, "ssh_exec submitted task");

        if wait {
            let wait_result = self.tasks.wait(&submitted.id).await;
            if let Some(stored) = self.tasks.stored_task(&submitted.id).await? {
                return Ok(TaskView::from_stored(stored));
            }

            if let Err(error) = wait_result {
                return Err(error.into());
            }
        }

        self.task_view(&submitted.id).await
    }

    /// Returns a task snapshot, including retained output.
    pub async fn get_task(&self, task_id: &TaskId) -> Result<TaskView> {
        validate_task_id(task_id)?;
        let stored = self.tasks.stored_task(task_id).await?;

        let permission = match &stored {
            Some(task) => PermissionRequest::new(ToolName::GetTask.as_str(), true)
                .with_host(task.host_id.clone())
                .with_summary(format!("read task {task_id}")),
            None => PermissionRequest::new(ToolName::GetTask.as_str(), true)
                .with_summary(format!("read task {task_id}")),
        };
        self.authorize(permission).await?;

        if let Some(stored) = stored {
            return Ok(TaskView::from_stored(stored));
        }

        if let Some(info) = self.tasks.info(task_id).await {
            let result = self.tasks.result(task_id).await;
            return Ok(TaskView::from_info(&info, result.as_ref()));
        }

        Err(task_manager::TaskError::NotFound(task_id.clone()).into())
    }

    /// Requests cancellation of a task.
    pub async fn cancel_task(&self, task_id: &TaskId) -> Result<TaskView> {
        validate_task_id(task_id)?;

        let stored = self.tasks.stored_task(task_id).await?;
        let info = self.tasks.info(task_id).await;
        let host_id = stored
            .as_ref()
            .map(|task| task.host_id.clone())
            .or_else(|| info.as_ref().map(|info| info.host_id.clone()))
            .ok_or_else(|| task_manager::TaskError::NotFound(task_id.clone()))?;

        self.authorize(
            PermissionRequest::new(ToolName::CancelTask.as_str(), false)
                .with_host(host_id)
                .with_summary(format!("cancel task {task_id}")),
        )
        .await?;

        self.tasks.cancel(task_id).await?;
        let _ = tokio::time::timeout(CANCEL_WAIT, self.tasks.wait(task_id)).await;
        self.task_view(task_id).await
    }

    /// Reads a remote file into memory.
    pub async fn read_file(&self, host_id: &HostId, remote_path: &str) -> Result<FileContent> {
        validate_host_id(host_id)?;
        validate_remote_path(remote_path)?;
        self.host(host_id)?;
        self.authorize(
            PermissionRequest::new(ToolName::SshReadFile.as_str(), true)
                .with_host(host_id.clone())
                .with_remote_path(remote_path)
                .with_summary(format!("read {remote_path} on host {host_id}")),
        )
        .await?;

        let connection = self.ensure_connection(host_id).await?;
        let sftp = connection.sftp().await?;
        let metadata = sftp.metadata(remote_path).await?;
        if metadata.size > MAX_REMOTE_READ_BYTES {
            return Err(ToolError::InvalidArgument(format!(
                "remote file exceeds the {MAX_REMOTE_READ_BYTES}-byte read limit"
            )));
        }
        let bytes = sftp.read(remote_path).await?;
        sftp.close().await?;

        Ok(FileContent {
            path: remote_path.to_owned(),
            bytes,
        })
    }

    /// Lists a remote directory.
    pub async fn list_dir(&self, host_id: &HostId, remote_path: &str) -> Result<DirectoryListing> {
        validate_host_id(host_id)?;
        validate_remote_path(remote_path)?;
        self.host(host_id)?;
        self.authorize(
            PermissionRequest::new(ToolName::SshListDir.as_str(), true)
                .with_host(host_id.clone())
                .with_remote_path(remote_path)
                .with_summary(format!("list {remote_path} on host {host_id}")),
        )
        .await?;

        let connection = self.ensure_connection(host_id).await?;
        let sftp = connection.sftp().await?;
        let entries = sftp.list_dir(remote_path).await?;
        sftp.close().await?;

        Ok(DirectoryListing {
            path: remote_path.to_owned(),
            entries,
        })
    }

    /// Uploads a local file to a remote host.
    pub async fn upload(
        &self,
        host_id: &HostId,
        local_path: &Path,
        remote_path: &str,
    ) -> Result<TransferResult> {
        validate_host_id(host_id)?;
        validate_remote_path(remote_path)?;
        self.host(host_id)?;

        validate_local_path(local_path)?;
        let local_path = resolve_local_file(local_path).await?;
        validate_local_path(&local_path)?;
        self.authorize(
            PermissionRequest::new(ToolName::SshUpload.as_str(), false)
                .with_host(host_id.clone())
                .with_local_path(local_path.clone())
                .with_remote_path(remote_path)
                .with_summary(format!(
                    "upload {} to {remote_path} on host {host_id}",
                    local_path.display()
                )),
        )
        .await?;

        let connection = self.ensure_connection(host_id).await?;
        let sftp = connection.sftp().await?;
        let bytes = sftp.upload(&local_path, remote_path).await?;
        sftp.close().await?;

        Ok(TransferResult {
            local_path,
            remote_path: remote_path.to_owned(),
            bytes,
        })
    }

    /// Downloads a remote file to a local path.
    pub async fn download(
        &self,
        host_id: &HostId,
        remote_path: &str,
        local_path: &Path,
    ) -> Result<TransferResult> {
        validate_host_id(host_id)?;
        validate_remote_path(remote_path)?;
        self.host(host_id)?;

        validate_local_path(local_path)?;
        let local_path = resolve_local_target(local_path).await?;
        validate_local_path(&local_path)?;
        self.authorize(
            PermissionRequest::new(ToolName::SshDownload.as_str(), false)
                .with_host(host_id.clone())
                .with_local_path(local_path.clone())
                .with_remote_path(remote_path)
                .with_summary(format!(
                    "download {remote_path} from host {host_id} to {}",
                    local_path.display()
                )),
        )
        .await?;

        let connection = self.ensure_connection(host_id).await?;
        let sftp = connection.sftp().await?;
        let bytes = sftp.download(remote_path, &local_path).await?;
        sftp.close().await?;

        Ok(TransferResult {
            local_path,
            remote_path: remote_path.to_owned(),
            bytes,
        })
    }

    async fn ensure_connection(&self, host_id: &HostId) -> Result<Arc<ssh_core::SshConnection>> {
        let host = self.host(host_id)?;
        self.ssh
            .connect(host.config, host.options)
            .await
            .map_err(ToolError::from)
    }

    async fn task_view(&self, task_id: &TaskId) -> Result<TaskView> {
        if let Some(stored) = self.tasks.stored_task(task_id).await? {
            return Ok(TaskView::from_stored(stored));
        }

        let info = self
            .tasks
            .info(task_id)
            .await
            .ok_or_else(|| task_manager::TaskError::NotFound(task_id.clone()))?;
        let result = self.tasks.result(task_id).await;
        Ok(TaskView::from_info(&info, result.as_ref()))
    }

    fn host(&self, host_id: &HostId) -> Result<ManagedHost> {
        self.catalog
            .get(host_id)
            .ok_or_else(|| ToolError::HostNotFound(host_id.clone()))
    }

    async fn host_info(&self, host: &ManagedHost) -> HostInfo {
        let status = self
            .ssh
            .status(&host.config.id)
            .await
            .unwrap_or(ConnectionStatus::Disconnected);
        HostInfo::from_config(&host.config, status)
    }

    async fn authorize(&self, request: PermissionRequest) -> Result<()> {
        self.permissions.check(&request).await?;
        Ok(())
    }
}

fn validate_host_id(host_id: &HostId) -> Result<()> {
    validate_identifier("host_id", host_id.as_str())
}

fn validate_task_id(task_id: &TaskId) -> Result<()> {
    validate_identifier("task_id", task_id.as_str())
}

fn validate_identifier(field: &str, value: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(ToolError::InvalidArgument(format!(
            "{field} must not be empty"
        )));
    }
    if value.len() > MAX_ID_BYTES {
        return Err(ToolError::InvalidArgument(format!(
            "{field} exceeds {MAX_ID_BYTES} bytes"
        )));
    }
    Ok(())
}

fn validate_local_path(path: &Path) -> Result<()> {
    let bytes = path.as_os_str().as_encoded_bytes();
    if bytes.is_empty() {
        return Err(ToolError::InvalidArgument(
            "local path must not be empty".to_owned(),
        ));
    }
    if bytes.len() > MAX_PATH_BYTES {
        return Err(ToolError::InvalidArgument(format!(
            "local path exceeds {MAX_PATH_BYTES} bytes"
        )));
    }
    if bytes.contains(&0) {
        return Err(ToolError::InvalidArgument(
            "local path must not contain NUL".to_owned(),
        ));
    }
    Ok(())
}

fn validate_remote_path(path: &str) -> Result<()> {
    if path.trim().is_empty() {
        return Err(ToolError::InvalidArgument(
            "remote path must not be empty".to_owned(),
        ));
    }
    if path.len() > MAX_PATH_BYTES {
        return Err(ToolError::InvalidArgument(format!(
            "remote path exceeds {MAX_PATH_BYTES} bytes"
        )));
    }
    if path.contains('\0') {
        return Err(ToolError::InvalidArgument(
            "remote path must not contain NUL".to_owned(),
        ));
    }
    Ok(())
}

async fn resolve_local_file(path: &Path) -> Result<PathBuf> {
    if path.as_os_str().is_empty() {
        return Err(ToolError::InvalidArgument(
            "local path must not be empty".to_owned(),
        ));
    }

    let canonical = tokio::fs::canonicalize(path).await?;
    let metadata = tokio::fs::metadata(&canonical).await?;
    if !metadata.is_file() {
        return Err(ToolError::InvalidArgument(
            "local upload source must be a regular file".to_owned(),
        ));
    }
    Ok(canonical)
}

async fn resolve_local_target(path: &Path) -> Result<PathBuf> {
    if path.as_os_str().is_empty() {
        return Err(ToolError::InvalidArgument(
            "local path must not be empty".to_owned(),
        ));
    }

    match tokio::fs::symlink_metadata(path).await {
        Ok(_) => {
            let canonical = tokio::fs::canonicalize(path).await?;
            if tokio::fs::metadata(&canonical).await?.is_dir() {
                return Err(ToolError::InvalidArgument(
                    "local download target must not be a directory".to_owned(),
                ));
            }
            Ok(canonical)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let file_name = path.file_name().ok_or_else(|| {
                ToolError::InvalidArgument(
                    "local download target must include a file name".to_owned(),
                )
            })?;
            let parent = path.parent().unwrap_or_else(|| Path::new("."));
            let parent = tokio::fs::canonicalize(parent).await?;
            Ok(parent.join(file_name))
        }
        Err(error) => Err(ToolError::Io(error)),
    }
}

/// Returns whether a task status represents a terminal state.
#[must_use]
pub fn is_terminal_status(status: TaskStatus) -> bool {
    status.is_terminal()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_target_resolves_new_file_under_its_parent() {
        let dir = tempfile::tempdir().expect("temp dir");
        let target = dir.path().join("download.txt");
        let resolved = resolve_local_target(&target).await.expect("resolve target");
        assert_eq!(
            resolved,
            dir.path()
                .canonicalize()
                .expect("canonical")
                .join("download.txt")
        );
    }

    #[tokio::test]
    async fn local_upload_requires_a_regular_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let error = resolve_local_file(dir.path()).await.expect_err("directory");
        assert!(matches!(error, ToolError::InvalidArgument(_)));
    }

    #[test]
    fn remote_paths_reject_nul_and_empty_values() {
        assert!(validate_remote_path("").is_err());
        assert!(validate_remote_path("/tmp/a\0b").is_err());
        assert!(validate_remote_path("/tmp/file").is_ok());
    }

    #[test]
    fn local_paths_and_ids_reject_invalid_values() {
        assert!(validate_local_path(Path::new("")).is_err());
        assert!(validate_local_path(Path::new("/tmp/file")).is_ok());
        assert!(validate_host_id(&HostId::new(" ")).is_err());
        assert!(validate_host_id(&HostId::new("x".repeat(MAX_ID_BYTES + 1))).is_err());
    }
}
