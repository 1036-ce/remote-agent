use std::sync::Arc;

use permission::PermissionService;
use remote_tools::{HostCatalog, SshTaskExecutor, ToolService};
use ssh_core::SshManager;
use storage::TaskStore;
use task_manager::{TaskManager, TaskManagerConfig};

/// Shared composition root for every Remote Agent frontend.
///
/// The desktop backend and the stdio MCP server build the same core, so tool
/// permissions, task state, and host management behave identically.
pub struct RemoteCore {
    tools: Arc<ToolService>,
    ssh: Arc<SshManager>,
    tasks: Arc<TaskManager>,
    permissions: Arc<PermissionService>,
    catalog: Arc<dyn HostCatalog>,
}

impl RemoteCore {
    /// Builds the core from already-configured components.
    #[must_use]
    pub fn new(
        catalog: Arc<dyn HostCatalog>,
        store: Arc<dyn TaskStore>,
        permissions: Arc<PermissionService>,
        task_config: TaskManagerConfig,
    ) -> Self {
        let ssh = Arc::new(SshManager::new());
        let executor = Arc::new(SshTaskExecutor::new(Arc::clone(&ssh), Arc::clone(&catalog)));
        let tasks = Arc::new(TaskManager::new(executor, store, task_config));
        let tools = Arc::new(ToolService::new(
            Arc::clone(&catalog),
            Arc::clone(&ssh),
            Arc::clone(&tasks),
            Arc::clone(&permissions),
        ));

        Self {
            tools,
            ssh,
            tasks,
            permissions,
            catalog,
        }
    }

    /// Returns the shared tool service.
    #[must_use]
    pub fn tools(&self) -> Arc<ToolService> {
        Arc::clone(&self.tools)
    }

    /// Returns the shared SSH manager.
    #[must_use]
    pub fn ssh(&self) -> Arc<SshManager> {
        Arc::clone(&self.ssh)
    }

    /// Returns the shared task manager.
    #[must_use]
    pub fn tasks(&self) -> Arc<TaskManager> {
        Arc::clone(&self.tasks)
    }

    /// Returns the shared permission service.
    #[must_use]
    pub fn permissions(&self) -> Arc<PermissionService> {
        Arc::clone(&self.permissions)
    }

    /// Returns the configured host catalog.
    #[must_use]
    pub fn catalog(&self) -> Arc<dyn HostCatalog> {
        Arc::clone(&self.catalog)
    }

    /// Returns the number of configured hosts.
    #[must_use]
    pub fn host_count(&self) -> usize {
        self.catalog.list().len()
    }
}

impl std::fmt::Debug for RemoteCore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteCore")
            .field("permission_mode", &self.permissions.mode())
            .field("host_count", &self.catalog.list().len())
            .finish_non_exhaustive()
    }
}

/// Returns the workspace core version.
#[must_use]
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
