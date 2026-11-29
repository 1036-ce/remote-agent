use std::path::Path;

use async_trait::async_trait;
use remote_common::{HostId, TaskId};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions, SqliteRow};
use sqlx::{Row, SqlitePool};
use tracing::debug;

use crate::error::{Result, StorageError};
use crate::model::{StoredTask, StoredTaskStatus};
use crate::store::TaskStore;

const TASK_COLUMNS: &str = "\
id, host_id, command, status, exit_status, timed_out, cancelled, truncated,
stdout, stderr, error, created_at_ms, started_at_ms, finished_at_ms";

/// SQLite-backed task history.
#[derive(Clone)]
pub struct SqliteTaskStore {
    pool: SqlitePool,
}

impl SqliteTaskStore {
    /// Opens or creates a task database at `path`.
    pub async fn connect(path: impl AsRef<Path>) -> Result<Self> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(options)
            .await?;
        Self::from_pool(pool).await
    }

    /// Creates an isolated in-memory task store, primarily for tests.
    pub async fn connect_in_memory() -> Result<Self> {
        let options = SqliteConnectOptions::new()
            .in_memory(true)
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await?;
        Self::from_pool(pool).await
    }

    async fn from_pool(pool: SqlitePool) -> Result<Self> {
        let store = Self { pool };
        store.ensure_schema().await?;
        Ok(store)
    }

    async fn ensure_schema(&self) -> Result<()> {
        sqlx::query(
            "\
CREATE TABLE IF NOT EXISTS tasks (
    id TEXT PRIMARY KEY NOT NULL,
    host_id TEXT NOT NULL,
    command TEXT NOT NULL,
    status TEXT NOT NULL,
    exit_status INTEGER,
    timed_out INTEGER NOT NULL,
    cancelled INTEGER NOT NULL,
    truncated INTEGER NOT NULL,
    stdout BLOB NOT NULL,
    stderr BLOB NOT NULL,
    error TEXT,
    created_at_ms INTEGER NOT NULL,
    started_at_ms INTEGER,
    finished_at_ms INTEGER
)",
        )
        .execute(&self.pool)
        .await?;

        sqlx::query("CREATE INDEX IF NOT EXISTS tasks_created_at_idx ON tasks(created_at_ms DESC)")
            .execute(&self.pool)
            .await?;

        debug!("task database schema is ready");
        Ok(())
    }
}

#[async_trait]
impl TaskStore for SqliteTaskStore {
    async fn upsert(&self, task: &StoredTask) -> Result<()> {
        debug!(task_id = %task.id, status = task.status.as_str(), "persisting task");

        sqlx::query(
            "\
INSERT INTO tasks (
    id, host_id, command, status, exit_status, timed_out, cancelled, truncated,
    stdout, stderr, error, created_at_ms, started_at_ms, finished_at_ms
) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
ON CONFLICT(id) DO UPDATE SET
    host_id = excluded.host_id,
    command = excluded.command,
    status = excluded.status,
    exit_status = excluded.exit_status,
    timed_out = excluded.timed_out,
    cancelled = excluded.cancelled,
    truncated = excluded.truncated,
    stdout = excluded.stdout,
    stderr = excluded.stderr,
    error = excluded.error,
    created_at_ms = excluded.created_at_ms,
    started_at_ms = excluded.started_at_ms,
    finished_at_ms = excluded.finished_at_ms",
        )
        .bind(task.id.as_str())
        .bind(task.host_id.as_str())
        .bind(&task.command)
        .bind(task.status.as_str())
        .bind(task.exit_status.map(i64::from))
        .bind(bool_to_int(task.timed_out))
        .bind(bool_to_int(task.cancelled))
        .bind(bool_to_int(task.truncated))
        .bind(task.stdout.as_slice())
        .bind(task.stderr.as_slice())
        .bind(task.error.as_deref())
        .bind(task.created_at_ms)
        .bind(task.started_at_ms)
        .bind(task.finished_at_ms)
        .execute(&self.pool)
        .await?;

        Ok(())
    }

    async fn get(&self, id: &TaskId) -> Result<Option<StoredTask>> {
        let query = format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?");
        let row = sqlx::query(&query)
            .bind(id.as_str())
            .fetch_optional(&self.pool)
            .await?;

        row.as_ref().map(row_to_task).transpose()
    }

    async fn list(&self, limit: usize) -> Result<Vec<StoredTask>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let query = format!("SELECT {TASK_COLUMNS} FROM tasks ORDER BY created_at_ms DESC LIMIT ?");
        let rows = sqlx::query(&query)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?;

        rows.iter().map(row_to_task).collect()
    }
}

fn bool_to_int(value: bool) -> i64 {
    if value { 1 } else { 0 }
}

fn row_to_task(row: &SqliteRow) -> Result<StoredTask> {
    let status_text: String = row.try_get("status")?;
    let status = StoredTaskStatus::parse(&status_text).ok_or_else(|| {
        StorageError::Encoding(format!("unknown persisted task status: {status_text}"))
    })?;

    let exit_status = row
        .try_get::<Option<i64>, _>("exit_status")?
        .map(|value| {
            u32::try_from(value).map_err(|_| {
                StorageError::Encoding(format!("invalid persisted exit status: {value}"))
            })
        })
        .transpose()?;

    Ok(StoredTask {
        id: TaskId::new(row.try_get::<String, _>("id")?),
        host_id: HostId::new(row.try_get::<String, _>("host_id")?),
        command: row.try_get("command")?,
        status,
        exit_status,
        timed_out: row.try_get::<i64, _>("timed_out")? != 0,
        cancelled: row.try_get::<i64, _>("cancelled")? != 0,
        truncated: row.try_get::<i64, _>("truncated")? != 0,
        stdout: row.try_get("stdout")?,
        stderr: row.try_get("stderr")?,
        error: row.try_get("error")?,
        created_at_ms: row.try_get("created_at_ms")?,
        started_at_ms: row.try_get("started_at_ms")?,
        finished_at_ms: row.try_get("finished_at_ms")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str, created_at_ms: i64) -> StoredTask {
        StoredTask {
            id: TaskId::new(id),
            host_id: HostId::new("host-01"),
            command: "uname -a".to_owned(),
            status: StoredTaskStatus::Completed,
            exit_status: Some(0),
            timed_out: false,
            cancelled: false,
            truncated: false,
            stdout: b"Linux\n".to_vec(),
            stderr: Vec::new(),
            error: None,
            created_at_ms,
            started_at_ms: Some(created_at_ms + 1),
            finished_at_ms: Some(created_at_ms + 2),
        }
    }

    #[tokio::test]
    async fn sqlite_round_trip_and_list() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("tasks.db");
        let store = SqliteTaskStore::connect(&path).await.expect("connect");

        store.upsert(&task("old", 1)).await.expect("insert old");
        store.upsert(&task("new", 2)).await.expect("insert new");

        let loaded = store
            .get(&TaskId::new("old"))
            .await
            .expect("get")
            .expect("task present");
        assert_eq!(loaded.command, "uname -a");
        assert_eq!(loaded.stdout, b"Linux\n");
        assert_eq!(loaded.status, StoredTaskStatus::Completed);

        let listed = store.list(10).await.expect("list");
        assert_eq!(listed[0].id.as_str(), "new");
        assert_eq!(listed[1].id.as_str(), "old");

        let mut updated = task("old", 1);
        updated.status = StoredTaskStatus::Cancelled;
        updated.cancelled = true;
        updated.exit_status = None;
        store.upsert(&updated).await.expect("update");
        let loaded = store
            .get(&TaskId::new("old"))
            .await
            .expect("get updated")
            .expect("task present");
        assert_eq!(loaded.status, StoredTaskStatus::Cancelled);
        assert!(loaded.cancelled);
    }

    #[tokio::test]
    async fn sqlite_in_memory_round_trip() {
        let store = SqliteTaskStore::connect_in_memory()
            .await
            .expect("connect memory");
        store.upsert(&task("memory", 1)).await.expect("upsert");
        let loaded = store
            .get(&TaskId::new("memory"))
            .await
            .expect("get")
            .expect("task present");
        assert_eq!(loaded.id.as_str(), "memory");
    }
}
