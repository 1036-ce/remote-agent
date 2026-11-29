use std::sync::Arc;

use async_trait::async_trait;
use remote_common::HostId;
use ssh_core::{ExecOutput, ExecRequest, ExecResult, SshManager};
use task_manager::{TaskError, TaskExecutor};
use tokio::sync::mpsc;

use crate::catalog::HostCatalog;

/// Routes task execution to the configured host through a shared SSH manager.
pub struct SshTaskExecutor {
    ssh: Arc<SshManager>,
    catalog: Arc<dyn HostCatalog>,
}

impl SshTaskExecutor {
    /// Creates an executor over a host catalog and SSH manager.
    #[must_use]
    pub fn new(ssh: Arc<SshManager>, catalog: Arc<dyn HostCatalog>) -> Self {
        Self { ssh, catalog }
    }
}

#[async_trait]
impl TaskExecutor for SshTaskExecutor {
    async fn execute(
        &self,
        host_id: &HostId,
        request: ExecRequest,
        output: mpsc::Sender<ExecOutput>,
    ) -> task_manager::Result<ExecResult> {
        let host = self
            .catalog
            .get(host_id)
            .ok_or_else(|| TaskError::Execution(format!("host not found: {host_id}")))?;
        let connection = self
            .ssh
            .connect(host.config, host.options)
            .await
            .map_err(TaskError::from)?;

        connection
            .exec_streaming(request, output)
            .await
            .map_err(TaskError::from)
    }
}
