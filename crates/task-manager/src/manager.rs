use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use remote_common::{HostId, TaskId};
use ssh_core::{ExecOutput, ExecRequest, ExecResult};
use storage::{StoredTask, StoredTaskStatus, TaskStore};
use tokio::sync::{Mutex, Semaphore, broadcast, mpsc, watch};
use tokio_util::sync::CancellationToken;
use tracing::warn;
use uuid::Uuid;

use crate::error::{Result, TaskError};
use crate::events::{TaskEvent, TaskEventKind, TaskInfo, TaskStatus, TaskSubscription};
use crate::executor::TaskExecutor;
use crate::request::{TaskManagerConfig, TaskRequest};

const EVENT_BUFFER: usize = 256;

/// A submitted task and its early-event subscription.
pub struct SubmittedTask {
    /// Identifier used for status, cancellation, and result lookup.
    pub id: TaskId,
    /// Subscription created before execution started, so no events are missed.
    pub subscription: TaskSubscription,
}

/// Owns task lifecycle, concurrency limits, event fan-out, and persistence.
pub struct TaskManager {
    executor: Arc<dyn TaskExecutor>,
    store: Arc<dyn TaskStore>,
    tasks: Mutex<HashMap<TaskId, Arc<TaskHandle>>>,
    semaphore: Arc<Semaphore>,
    config: TaskManagerConfig,
    global_events: broadcast::Sender<TaskEvent>,
}

struct TaskHandle {
    id: TaskId,
    host_id: HostId,
    command: String,
    cancel: CancellationToken,
    state: Mutex<TaskState>,
    events: broadcast::Sender<TaskEvent>,
    history: Mutex<Vec<TaskEvent>>,
    done: watch::Sender<bool>,
}

struct TaskState {
    status: TaskStatus,
    result: Option<ExecResult>,
    error: Option<String>,
    created_at_ms: i64,
    started_at_ms: Option<i64>,
    finished_at_ms: Option<i64>,
}

impl TaskManager {
    /// Creates a manager with the given executor, persistence store, and limits.
    #[must_use]
    pub fn new(
        executor: Arc<dyn TaskExecutor>,
        store: Arc<dyn TaskStore>,
        config: TaskManagerConfig,
    ) -> Self {
        let (global_events, _) = broadcast::channel(EVENT_BUFFER);
        let max_concurrent_tasks = config.max_concurrent_tasks.max(1);

        Self {
            executor,
            store,
            tasks: Mutex::new(HashMap::new()),
            semaphore: Arc::new(Semaphore::new(max_concurrent_tasks)),
            config,
            global_events,
        }
    }

    /// Submits a task and starts it as soon as a concurrency slot is available.
    pub async fn submit(&self, request: TaskRequest) -> Result<SubmittedTask> {
        let TaskRequest {
            host_id,
            command,
            timeout,
            max_output_bytes,
        } = request;

        let command = command.trim().to_owned();
        if command.is_empty() {
            return Err(TaskError::InvalidConfig(
                "command must not be empty".to_owned(),
            ));
        }
        if host_id.as_str().trim().is_empty() {
            return Err(TaskError::InvalidConfig(
                "host id must not be empty".to_owned(),
            ));
        }

        let id = TaskId::new(Uuid::new_v4().to_string());
        let timeout = timeout.or(self.config.default_timeout);
        let max_output_bytes = max_output_bytes.unwrap_or(self.config.max_output_bytes);
        let handle = Arc::new(TaskHandle::new(id.clone(), host_id, command, now_ms()));

        self.store.upsert(&handle.to_stored().await).await?;
        self.tasks
            .lock()
            .await
            .insert(id.clone(), Arc::clone(&handle));

        let subscription = TaskSubscription::new(handle.events.subscribe());
        let executor = Arc::clone(&self.executor);
        let store = Arc::clone(&self.store);
        let semaphore = Arc::clone(&self.semaphore);
        let global_events = self.global_events.clone();

        tokio::spawn(async move {
            run_task(
                executor,
                store,
                semaphore,
                global_events,
                handle,
                timeout,
                max_output_bytes,
            )
            .await;
        });

        Ok(SubmittedTask { id, subscription })
    }

    /// Returns the current status, if the task is known in this process.
    pub async fn status(&self, id: &TaskId) -> Option<TaskStatus> {
        let handle = self.handle(id).await.ok()?;
        Some(handle.state.lock().await.status)
    }

    /// Returns a task summary, if known in this process.
    pub async fn info(&self, id: &TaskId) -> Option<TaskInfo> {
        let handle = self.handle(id).await.ok()?;
        Some(handle.info().await)
    }

    /// Returns the execution result once one has been produced.
    pub async fn result(&self, id: &TaskId) -> Option<ExecResult> {
        let handle = self.handle(id).await.ok()?;
        handle.state.lock().await.result.clone()
    }

    /// Returns the in-process event history for a task.
    pub async fn events(&self, id: &TaskId) -> Option<Vec<TaskEvent>> {
        let handle = self.handle(id).await.ok()?;
        Some(handle.history.lock().await.clone())
    }

    /// Subscribes to future events for one task.
    ///
    /// Use [`Self::events`] for events that already happened. [`Self::submit`]
    /// returns an early subscription that includes events from the start.
    pub async fn subscribe(&self, id: &TaskId) -> Result<TaskSubscription> {
        let handle = self.handle(id).await?;
        Ok(TaskSubscription::new(handle.events.subscribe()))
    }

    /// Subscribes to future events for all tasks.
    pub fn subscribe_all(&self) -> TaskSubscription {
        TaskSubscription::new(self.global_events.subscribe())
    }

    /// Requests cancellation. Calling this on a terminal task is a no-op.
    pub async fn cancel(&self, id: &TaskId) -> Result<()> {
        let handle = self.handle(id).await?;
        handle.cancel.cancel();
        Ok(())
    }

    /// Waits for a terminal state and returns the execution result.
    ///
    /// A cancelled task with a partial result returns that result (with
    /// `cancelled = true`). A failed task returns an execution error; its
    /// partial result, if any, is available through [`Self::result`].
    pub async fn wait(&self, id: &TaskId) -> Result<ExecResult> {
        let handle = self.handle(id).await?;
        let mut done = handle.done.subscribe();

        loop {
            if *done.borrow_and_update() {
                let state = handle.state.lock().await;
                return result_from_state(id, &state);
            }

            if done.changed().await.is_err() {
                let state = handle.state.lock().await;
                return result_from_state(id, &state);
            }
        }
    }

    /// Loads persisted task history, newest first.
    pub async fn history(&self, limit: usize) -> Result<Vec<TaskInfo>> {
        let tasks = self.store.list(limit).await?;
        Ok(tasks.into_iter().map(TaskInfo::from).collect())
    }

    /// Loads a persisted task snapshot, including retained output.
    ///
    /// Unlike [`Self::result`], this works after the process has restarted.
    pub async fn stored_task(&self, id: &TaskId) -> Result<Option<StoredTask>> {
        Ok(self.store.get(id).await?)
    }

    async fn handle(&self, id: &TaskId) -> Result<Arc<TaskHandle>> {
        self.tasks
            .lock()
            .await
            .get(id)
            .cloned()
            .ok_or_else(|| TaskError::NotFound(id.clone()))
    }
}

impl TaskHandle {
    fn new(id: TaskId, host_id: HostId, command: String, created_at_ms: i64) -> Self {
        let (events, _) = broadcast::channel(EVENT_BUFFER);
        let (done, _) = watch::channel(false);

        Self {
            id,
            host_id,
            command,
            cancel: CancellationToken::new(),
            state: Mutex::new(TaskState {
                status: TaskStatus::Pending,
                result: None,
                error: None,
                created_at_ms,
                started_at_ms: None,
                finished_at_ms: None,
            }),
            events,
            history: Mutex::new(Vec::new()),
            done,
        }
    }

    async fn info(&self) -> TaskInfo {
        let state = self.state.lock().await;
        TaskInfo {
            id: self.id.clone(),
            host_id: self.host_id.clone(),
            command: self.command.clone(),
            status: state.status,
            error: state.error.clone(),
            created_at_ms: state.created_at_ms,
            started_at_ms: state.started_at_ms,
            finished_at_ms: state.finished_at_ms,
        }
    }

    async fn to_stored(&self) -> StoredTask {
        let state = self.state.lock().await;
        let result = state.result.as_ref();

        StoredTask {
            id: self.id.clone(),
            host_id: self.host_id.clone(),
            command: self.command.clone(),
            status: state.status.into(),
            exit_status: result.and_then(|result| result.exit_status),
            timed_out: result.is_some_and(|result| result.timed_out),
            cancelled: state.status == TaskStatus::Cancelled
                || result.is_some_and(|result| result.cancelled),
            truncated: result.is_some_and(|result| result.truncated),
            stdout: result
                .map(|result| result.stdout.clone())
                .unwrap_or_default(),
            stderr: result
                .map(|result| result.stderr.clone())
                .unwrap_or_default(),
            error: state.error.clone(),
            created_at_ms: state.created_at_ms,
            started_at_ms: state.started_at_ms,
            finished_at_ms: state.finished_at_ms,
        }
    }
}

async fn run_task(
    executor: Arc<dyn TaskExecutor>,
    store: Arc<dyn TaskStore>,
    semaphore: Arc<Semaphore>,
    global_events: broadcast::Sender<TaskEvent>,
    handle: Arc<TaskHandle>,
    timeout: Option<Duration>,
    max_output_bytes: usize,
) {
    let permit = tokio::select! {
        permit = semaphore.acquire_owned() => match permit {
            Ok(permit) => permit,
            Err(error) => {
                finish_failed(
                    store.as_ref(),
                    &global_events,
                    &handle,
                    format!("task scheduler stopped: {error}"),
                    None,
                )
                .await;
                return;
            }
        },
        _ = handle.cancel.cancelled() => {
            finish_cancelled(store.as_ref(), &global_events, &handle).await;
            return;
        }
    };

    {
        let mut state = handle.state.lock().await;
        state.status = TaskStatus::Running;
        state.started_at_ms = Some(now_ms());
    }
    persist(store.as_ref(), &handle).await;
    emit(&global_events, &handle, TaskEventKind::Started).await;

    let (output_sender, mut output_receiver) = mpsc::channel(64);
    let output_handle = Arc::clone(&handle);
    let output_global = global_events.clone();
    let output_task = tokio::spawn(async move {
        while let Some(output) = output_receiver.recv().await {
            let event = match output {
                ExecOutput::Stdout(data) => TaskEventKind::Stdout(data),
                ExecOutput::Stderr(data) => TaskEventKind::Stderr(data),
            };
            emit(&output_global, &output_handle, event).await;
        }
    });

    let mut request = ExecRequest::new(handle.command.clone()).with_cancel(handle.cancel.clone());
    if let Some(timeout) = timeout {
        request = request.with_timeout(timeout);
    }
    request = request.with_max_output_bytes(max_output_bytes);

    let result = executor
        .execute(&handle.host_id, request, output_sender)
        .await;
    let _ = output_task.await;
    drop(permit);

    match result {
        Ok(result) if result.cancelled => {
            finish_with_result(
                store.as_ref(),
                &global_events,
                &handle,
                TaskStatus::Cancelled,
                result,
                TaskEventKind::Cancelled,
            )
            .await;
        }
        Ok(result) if result.timed_out => {
            let event = TaskEventKind::TimedOut(result.clone());
            finish_with_result(
                store.as_ref(),
                &global_events,
                &handle,
                TaskStatus::TimedOut,
                result,
                event,
            )
            .await;
        }
        Ok(result) if result.exit_status.is_none() => {
            finish_failed(
                store.as_ref(),
                &global_events,
                &handle,
                "remote command ended without an exit status".to_owned(),
                Some(result),
            )
            .await;
        }
        Ok(result) => {
            let event = TaskEventKind::Completed(result.clone());
            finish_with_result(
                store.as_ref(),
                &global_events,
                &handle,
                TaskStatus::Completed,
                result,
                event,
            )
            .await;
        }
        Err(error) => {
            finish_failed(
                store.as_ref(),
                &global_events,
                &handle,
                error.to_string(),
                None,
            )
            .await;
        }
    }
}

async fn finish_with_result(
    store: &dyn TaskStore,
    global_events: &broadcast::Sender<TaskEvent>,
    handle: &Arc<TaskHandle>,
    status: TaskStatus,
    result: ExecResult,
    event: TaskEventKind,
) {
    {
        let mut state = handle.state.lock().await;
        state.status = status;
        state.result = Some(result);
        state.finished_at_ms = Some(now_ms());
    }

    persist(store, handle).await;
    emit(global_events, handle, event).await;
    handle.done.send_replace(true);
}

async fn finish_failed(
    store: &dyn TaskStore,
    global_events: &broadcast::Sender<TaskEvent>,
    handle: &Arc<TaskHandle>,
    message: String,
    result: Option<ExecResult>,
) {
    {
        let mut state = handle.state.lock().await;
        state.status = TaskStatus::Failed;
        state.error = Some(message.clone());
        state.result = result;
        state.finished_at_ms = Some(now_ms());
    }

    persist(store, handle).await;
    emit(global_events, handle, TaskEventKind::Failed(message)).await;
    handle.done.send_replace(true);
}

async fn finish_cancelled(
    store: &dyn TaskStore,
    global_events: &broadcast::Sender<TaskEvent>,
    handle: &Arc<TaskHandle>,
) {
    {
        let mut state = handle.state.lock().await;
        state.status = TaskStatus::Cancelled;
        state.finished_at_ms = Some(now_ms());
    }

    persist(store, handle).await;
    emit(global_events, handle, TaskEventKind::Cancelled).await;
    handle.done.send_replace(true);
}

async fn persist(store: &dyn TaskStore, handle: &TaskHandle) {
    let stored = handle.to_stored().await;
    if let Err(error) = store.upsert(&stored).await {
        warn!(
            task_id = %handle.id,
            %error,
            "failed to persist task state"
        );
    }
}

async fn emit(
    global_events: &broadcast::Sender<TaskEvent>,
    handle: &TaskHandle,
    event: TaskEventKind,
) {
    let event = TaskEvent {
        task_id: handle.id.clone(),
        event,
    };

    handle.history.lock().await.push(event.clone());
    let _ = handle.events.send(event.clone());
    let _ = global_events.send(event);
}

fn result_from_state(id: &TaskId, state: &TaskState) -> Result<ExecResult> {
    match state.status {
        TaskStatus::Failed => Err(TaskError::Execution(
            state
                .error
                .clone()
                .unwrap_or_else(|| "task failed".to_owned()),
        )),
        TaskStatus::Cancelled if state.result.is_none() => Err(TaskError::Cancelled(id.clone())),
        _ => state
            .result
            .clone()
            .ok_or_else(|| TaskError::Execution("task finished without a result".to_owned())),
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

impl From<TaskStatus> for StoredTaskStatus {
    fn from(status: TaskStatus) -> Self {
        match status {
            TaskStatus::Pending => Self::Pending,
            TaskStatus::Running => Self::Running,
            TaskStatus::TimedOut => Self::TimedOut,
            TaskStatus::Completed => Self::Completed,
            TaskStatus::Failed => Self::Failed,
            TaskStatus::Cancelled => Self::Cancelled,
        }
    }
}

impl From<StoredTaskStatus> for TaskStatus {
    fn from(status: StoredTaskStatus) -> Self {
        match status {
            StoredTaskStatus::Pending => Self::Pending,
            StoredTaskStatus::Running => Self::Running,
            StoredTaskStatus::TimedOut => Self::TimedOut,
            StoredTaskStatus::Completed => Self::Completed,
            StoredTaskStatus::Failed => Self::Failed,
            StoredTaskStatus::Cancelled => Self::Cancelled,
        }
    }
}

impl From<StoredTask> for TaskInfo {
    fn from(task: StoredTask) -> Self {
        Self {
            id: task.id,
            host_id: task.host_id,
            command: task.command,
            status: task.status.into(),
            error: task.error,
            created_at_ms: task.created_at_ms,
            started_at_ms: task.started_at_ms,
            finished_at_ms: task.finished_at_ms,
        }
    }
}
