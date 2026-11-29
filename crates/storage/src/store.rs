use async_trait::async_trait;
use remote_common::TaskId;

use crate::error::Result;
use crate::model::StoredTask;

/// Persistence port used by the task manager.
#[async_trait]
pub trait TaskStore: Send + Sync {
    /// Inserts or replaces a task snapshot.
    async fn upsert(&self, task: &StoredTask) -> Result<()>;

    /// Loads one task by identifier.
    async fn get(&self, id: &TaskId) -> Result<Option<StoredTask>>;

    /// Lists tasks newest first.
    async fn list(&self, limit: usize) -> Result<Vec<StoredTask>>;
}
