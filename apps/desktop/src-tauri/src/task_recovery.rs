use std::time::{SystemTime, UNIX_EPOCH};

use storage::{StorageError, StoredTaskStatus, TaskStore};

const RECOVERY_LIMIT: usize = 1000;

/// Marks tasks left Pending/Running by a previous desktop process as Failed.
///
/// The desktop task database is owned by this process; stdio `remote-mcp` uses
/// its own database by default. This prevents history from showing tasks that
/// can never finish after an abnormal GUI/process exit.
pub async fn recover_stale_tasks(store: &dyn TaskStore) -> Result<usize, StorageError> {
    let now = now_ms();
    let mut recovered = 0;

    for mut task in store.list(RECOVERY_LIMIT).await? {
        if !matches!(
            task.status,
            StoredTaskStatus::Pending | StoredTaskStatus::Running
        ) {
            continue;
        }

        task.status = StoredTaskStatus::Failed;
        task.error = Some("application exited before the task finished".to_owned());
        task.finished_at_ms = Some(now);
        store.upsert(&task).await?;
        recovered += 1;
    }

    Ok(recovered)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use remote_common::{HostId, TaskId};
    use storage::{InMemoryTaskStore, StoredTask};

    use super::*;

    fn task(id: &str, status: StoredTaskStatus) -> StoredTask {
        StoredTask {
            id: TaskId::new(id),
            host_id: HostId::new("host-1"),
            command: "sleep 30".to_owned(),
            status,
            exit_status: None,
            timed_out: false,
            cancelled: false,
            truncated: false,
            stdout: Vec::new(),
            stderr: Vec::new(),
            error: None,
            created_at_ms: 1,
            started_at_ms: Some(2),
            finished_at_ms: None,
        }
    }

    #[tokio::test]
    async fn marks_pending_and_running_tasks_failed() {
        let store = InMemoryTaskStore::new();
        store
            .upsert(&task("pending", StoredTaskStatus::Pending))
            .await
            .expect("pending");
        store
            .upsert(&task("running", StoredTaskStatus::Running))
            .await
            .expect("running");
        store
            .upsert(&task("done", StoredTaskStatus::Completed))
            .await
            .expect("done");

        let recovered = recover_stale_tasks(&store).await.expect("recover");
        assert_eq!(recovered, 2);

        let pending = store
            .get(&TaskId::new("pending"))
            .await
            .expect("get")
            .expect("pending");
        assert_eq!(pending.status, StoredTaskStatus::Failed);
        assert!(pending.error.is_some());
        assert!(pending.finished_at_ms.is_some());

        let running = store
            .get(&TaskId::new("running"))
            .await
            .expect("get")
            .expect("running");
        assert_eq!(running.status, StoredTaskStatus::Failed);

        let done = store
            .get(&TaskId::new("done"))
            .await
            .expect("get")
            .expect("done");
        assert_eq!(done.status, StoredTaskStatus::Completed);
        assert!(done.error.is_none());
    }
}
