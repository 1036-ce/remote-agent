use std::collections::HashMap;

use async_trait::async_trait;
use remote_common::TaskId;
use tokio::sync::RwLock;

use crate::error::Result;
use crate::model::StoredTask;
use crate::store::TaskStore;

/// Ephemeral task store for tests and single-process runs.
#[derive(Default)]
pub struct InMemoryTaskStore {
    tasks: RwLock<HashMap<TaskId, StoredTask>>,
}

impl InMemoryTaskStore {
    /// Creates an empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl TaskStore for InMemoryTaskStore {
    async fn upsert(&self, task: &StoredTask) -> Result<()> {
        self.tasks
            .write()
            .await
            .insert(task.id.clone(), task.clone());
        Ok(())
    }

    async fn get(&self, id: &TaskId) -> Result<Option<StoredTask>> {
        Ok(self.tasks.read().await.get(id).cloned())
    }

    async fn list(&self, limit: usize) -> Result<Vec<StoredTask>> {
        let tasks = self.tasks.read().await;
        let mut values: Vec<_> = tasks.values().cloned().collect();
        values.sort_by_key(|task| std::cmp::Reverse(task.created_at_ms));
        values.truncate(limit);
        Ok(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::StoredTaskStatus;
    use remote_common::HostId;

    fn task(id: &str, created_at_ms: i64) -> StoredTask {
        StoredTask {
            id: TaskId::new(id),
            host_id: HostId::new("host"),
            command: "true".to_owned(),
            status: StoredTaskStatus::Completed,
            exit_status: Some(0),
            timed_out: false,
            cancelled: false,
            truncated: false,
            stdout: Vec::new(),
            stderr: Vec::new(),
            error: None,
            created_at_ms,
            started_at_ms: Some(created_at_ms),
            finished_at_ms: Some(created_at_ms),
        }
    }

    #[tokio::test]
    async fn stores_and_lists_newest_first() {
        let store = InMemoryTaskStore::new();
        store.upsert(&task("old", 1)).await.expect("upsert old");
        store.upsert(&task("new", 2)).await.expect("upsert new");

        let loaded = store
            .get(&TaskId::new("old"))
            .await
            .expect("get")
            .expect("present");
        assert_eq!(loaded.command, "true");

        let listed = store.list(10).await.expect("list");
        assert_eq!(listed[0].id.as_str(), "new");
        assert_eq!(listed[1].id.as_str(), "old");
    }
}
