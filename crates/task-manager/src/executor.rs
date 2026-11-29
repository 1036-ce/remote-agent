use async_trait::async_trait;
use remote_common::HostId;
use ssh_core::{ExecOutput, ExecRequest, ExecResult, SshConnection};
use tokio::sync::mpsc;

use crate::error::Result;

/// Port used by the task manager to execute a remote command on a host.
#[async_trait]
pub trait TaskExecutor: Send + Sync {
    /// Executes a command, forwarding output chunks as they arrive.
    async fn execute(
        &self,
        host_id: &HostId,
        request: ExecRequest,
        output: mpsc::Sender<ExecOutput>,
    ) -> Result<ExecResult>;
}

#[async_trait]
impl TaskExecutor for SshConnection {
    async fn execute(
        &self,
        _host_id: &HostId,
        request: ExecRequest,
        output: mpsc::Sender<ExecOutput>,
    ) -> Result<ExecResult> {
        self.exec_streaming(request, output)
            .await
            .map_err(Into::into)
    }
}
