use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use remote_common::TaskId;
use ssh_core::{ExecOutput, ExecRequest, ExecResult};
use storage::{InMemoryTaskStore, SqliteTaskStore, StoredTaskStatus, TaskStore};
use task_manager::{
    Result as TaskResult, SubmittedTask, TaskError, TaskEvent, TaskEventKind, TaskExecutor,
    TaskManager, TaskManagerConfig, TaskRequest, TaskStatus, TaskSubscription,
};
use tokio::sync::mpsc;

#[derive(Clone, Copy)]
enum FakeMode {
    Echo,
    Slow(Duration),
    Error,
    WaitForCancel,
    Timeout,
}

struct FakeExecutor {
    mode: FakeMode,
    active: AtomicUsize,
    max_active: AtomicUsize,
    recorded: std::sync::Mutex<Option<(Option<Duration>, Option<usize>)>>,
}

impl FakeExecutor {
    fn new(mode: FakeMode) -> Arc<Self> {
        Arc::new(Self {
            mode,
            active: AtomicUsize::new(0),
            max_active: AtomicUsize::new(0),
            recorded: std::sync::Mutex::new(None),
        })
    }

    fn max_active(&self) -> usize {
        self.max_active.load(Ordering::SeqCst)
    }

    fn recorded_request(&self) -> Option<(Option<Duration>, Option<usize>)> {
        *self.recorded.lock().expect("recorded request lock")
    }

    async fn echo(&self, output: mpsc::Sender<ExecOutput>) -> TaskResult<ExecResult> {
        let stdout = b"fake-out\n".to_vec();
        let stderr = b"fake-err\n".to_vec();
        let _ = output.send(ExecOutput::Stdout(stdout.clone())).await;
        let _ = output.send(ExecOutput::Stderr(stderr.clone())).await;

        Ok(ExecResult {
            stdout,
            stderr,
            exit_status: Some(0),
            timed_out: false,
            cancelled: false,
            truncated: false,
        })
    }
}

#[async_trait]
impl TaskExecutor for FakeExecutor {
    async fn execute(
        &self,
        _host_id: &remote_common::HostId,
        request: ExecRequest,
        output: mpsc::Sender<ExecOutput>,
    ) -> TaskResult<ExecResult> {
        *self.recorded.lock().expect("recorded request lock") =
            Some((request.timeout, request.max_output_bytes));

        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active.fetch_max(active, Ordering::SeqCst);

        let result = match self.mode {
            FakeMode::Echo => self.echo(output).await,
            FakeMode::Slow(duration) => {
                tokio::time::sleep(duration).await;
                self.echo(output).await
            }
            FakeMode::Error => Err(TaskError::Execution("fake failure".to_owned())),
            FakeMode::WaitForCancel => {
                let cancel = request.cancel.clone();
                let output = output.clone();
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(5)) => self.echo(output).await,
                    _ = async {
                        match &cancel {
                            Some(token) => token.cancelled().await,
                            None => std::future::pending::<()>().await,
                        }
                    } => Ok(ExecResult {
                        stdout: b"partial\n".to_vec(),
                        stderr: Vec::new(),
                        exit_status: None,
                        timed_out: false,
                        cancelled: true,
                        truncated: false,
                    }),
                }
            }
            FakeMode::Timeout => Ok(ExecResult {
                stdout: b"partial\n".to_vec(),
                stderr: Vec::new(),
                exit_status: None,
                timed_out: true,
                cancelled: false,
                truncated: false,
            }),
        };

        self.active.fetch_sub(1, Ordering::SeqCst);
        result
    }
}

fn manager(
    executor: Arc<FakeExecutor>,
    store: Arc<dyn TaskStore>,
    max_concurrent_tasks: usize,
) -> TaskManager {
    TaskManager::new(
        executor,
        store,
        TaskManagerConfig {
            max_concurrent_tasks,
            ..TaskManagerConfig::default()
        },
    )
}

async fn collect_until_terminal(subscription: &mut TaskSubscription) -> Vec<TaskEvent> {
    let mut events = Vec::new();

    loop {
        let event = tokio::time::timeout(Duration::from_secs(3), subscription.next())
            .await
            .expect("timed out waiting for task event")
            .expect("task subscription closed");
        let terminal = matches!(
            event.event,
            TaskEventKind::Completed(_)
                | TaskEventKind::TimedOut(_)
                | TaskEventKind::Failed(_)
                | TaskEventKind::Cancelled
        );
        events.push(event);

        if terminal {
            break;
        }
    }

    events
}

async fn wait_for_status(manager: &TaskManager, id: &TaskId, status: TaskStatus) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);

    loop {
        if manager.status(id).await == Some(status) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "task did not reach {status:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn submit_streams_events_and_returns_result() {
    let store = Arc::new(InMemoryTaskStore::new());
    let manager = manager(
        FakeExecutor::new(FakeMode::Echo),
        store.clone(),
        TaskManagerConfig::default().max_concurrent_tasks,
    );

    let mut submitted = manager
        .submit(TaskRequest::new("host-1", "echo fake"))
        .await
        .expect("submit");
    let events = collect_until_terminal(&mut submitted.subscription).await;

    assert!(
        events
            .iter()
            .any(|event| matches!(event.event, TaskEventKind::Started))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event.event, TaskEventKind::Stdout(_)))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event.event, TaskEventKind::Stderr(_)))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event.event, TaskEventKind::Completed(_)))
    );
    assert_eq!(
        manager.status(&submitted.id).await,
        Some(TaskStatus::Completed)
    );

    let result = manager.wait(&submitted.id).await.expect("wait");
    assert_eq!(result.stdout, b"fake-out\n");
    assert_eq!(result.stderr, b"fake-err\n");

    let history = manager.events(&submitted.id).await.expect("event history");
    assert!(
        history
            .iter()
            .any(|event| matches!(event.event, TaskEventKind::Completed(_)))
    );

    let stored = store
        .get(&submitted.id)
        .await
        .expect("store get")
        .expect("stored task");
    assert_eq!(stored.status, StoredTaskStatus::Completed);
    assert_eq!(stored.stdout, b"fake-out\n");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_running_task_marks_cancelled() {
    let store = Arc::new(InMemoryTaskStore::new());
    let manager = manager(
        FakeExecutor::new(FakeMode::WaitForCancel),
        store.clone(),
        TaskManagerConfig::default().max_concurrent_tasks,
    );

    let mut submitted = manager
        .submit(TaskRequest::new("host-1", "sleep 5"))
        .await
        .expect("submit");
    wait_for_status(&manager, &submitted.id, TaskStatus::Running).await;
    manager.cancel(&submitted.id).await.expect("cancel");

    let events = collect_until_terminal(&mut submitted.subscription).await;
    assert!(matches!(
        events.last().expect("terminal event").event,
        TaskEventKind::Cancelled
    ));
    assert_eq!(
        manager.status(&submitted.id).await,
        Some(TaskStatus::Cancelled)
    );

    let result = manager.wait(&submitted.id).await.expect("cancelled result");
    assert!(result.cancelled);

    let stored = store
        .get(&submitted.id)
        .await
        .expect("store get")
        .expect("stored task");
    assert_eq!(stored.status, StoredTaskStatus::Cancelled);
    assert!(stored.cancelled);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_pending_task_marks_cancelled() {
    let executor = FakeExecutor::new(FakeMode::Slow(Duration::from_millis(300)));
    let store = Arc::new(InMemoryTaskStore::new());
    let manager = manager(executor, store, 1);

    let first = manager
        .submit(TaskRequest::new("host-1", "slow"))
        .await
        .expect("submit first");
    wait_for_status(&manager, &first.id, TaskStatus::Running).await;

    let mut second = manager
        .submit(TaskRequest::new("host-1", "queued"))
        .await
        .expect("submit second");
    assert_eq!(manager.status(&second.id).await, Some(TaskStatus::Pending));

    manager.cancel(&second.id).await.expect("cancel second");
    let events = collect_until_terminal(&mut second.subscription).await;
    assert!(matches!(
        events.last().expect("terminal event").event,
        TaskEventKind::Cancelled
    ));
    assert_eq!(
        manager.status(&second.id).await,
        Some(TaskStatus::Cancelled)
    );

    let error = manager
        .wait(&second.id)
        .await
        .expect_err("pending cancellation has no result");
    assert!(matches!(error, TaskError::Cancelled(_)));

    manager.wait(&first.id).await.expect("first completes");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrency_limit_caps_running_tasks() {
    let executor = FakeExecutor::new(FakeMode::Slow(Duration::from_millis(100)));
    let observer = Arc::clone(&executor);
    let manager = manager(executor, Arc::new(InMemoryTaskStore::new()), 2);

    let mut tasks = Vec::new();
    for index in 0..6 {
        tasks.push(
            manager
                .submit(TaskRequest::new("host-1", format!("echo {index}")))
                .await
                .expect("submit"),
        );
    }

    for task in &tasks {
        manager.wait(&task.id).await.expect("wait");
    }

    assert!(
        observer.max_active() <= 2,
        "max active was {}",
        observer.max_active()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn executor_error_marks_task_failed_and_persists_error() {
    let store = Arc::new(InMemoryTaskStore::new());
    let manager = manager(
        FakeExecutor::new(FakeMode::Error),
        store.clone(),
        TaskManagerConfig::default().max_concurrent_tasks,
    );

    let mut submitted = manager
        .submit(TaskRequest::new("host-1", "false"))
        .await
        .expect("submit");
    let events = collect_until_terminal(&mut submitted.subscription).await;
    assert!(matches!(
        events.last().expect("terminal event").event,
        TaskEventKind::Failed(_)
    ));
    assert_eq!(
        manager.status(&submitted.id).await,
        Some(TaskStatus::Failed)
    );

    let error = manager
        .wait(&submitted.id)
        .await
        .expect_err("execution must fail");
    assert!(matches!(error, TaskError::Execution(_)));

    let stored = store
        .get(&submitted.id)
        .await
        .expect("store get")
        .expect("stored task");
    assert_eq!(stored.status, StoredTaskStatus::Failed);
    assert!(
        stored
            .error
            .as_deref()
            .is_some_and(|message| message.contains("fake failure"))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timed_out_result_has_dedicated_status_and_event() {
    let store = Arc::new(InMemoryTaskStore::new());
    let manager = manager(
        FakeExecutor::new(FakeMode::Timeout),
        store.clone(),
        TaskManagerConfig::default().max_concurrent_tasks,
    );

    let mut submitted = manager
        .submit(TaskRequest::new("host-1", "sleep 5").with_timeout(Duration::from_secs(1)))
        .await
        .expect("submit");
    let events = collect_until_terminal(&mut submitted.subscription).await;
    assert!(matches!(
        events.last().expect("terminal event").event,
        TaskEventKind::TimedOut(_)
    ));

    let result = manager.wait(&submitted.id).await.expect("timed out result");
    assert!(result.timed_out);
    assert_eq!(
        manager.status(&submitted.id).await,
        Some(TaskStatus::TimedOut)
    );

    let stored = store
        .get(&submitted.id)
        .await
        .expect("store get")
        .expect("stored task");
    assert_eq!(stored.status, StoredTaskStatus::TimedOut);
    assert!(stored.timed_out);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manager_config_parameterizes_timeout_and_output_limit() {
    let executor = FakeExecutor::new(FakeMode::Echo);
    let observer = Arc::clone(&executor);
    let manager = TaskManager::new(
        executor,
        Arc::new(InMemoryTaskStore::new()),
        TaskManagerConfig::new(1, Some(Duration::from_secs(3)), 1234),
    );

    let submitted = manager
        .submit(TaskRequest::new("host-1", "echo config"))
        .await
        .expect("submit");
    manager.wait(&submitted.id).await.expect("wait");

    let recorded = observer.recorded_request().expect("recorded request");
    assert_eq!(recorded.0, Some(Duration::from_secs(3)));
    assert_eq!(recorded.1, Some(1234));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropping_subscriber_does_not_cancel_task() {
    let manager = manager(
        FakeExecutor::new(FakeMode::Slow(Duration::from_millis(100))),
        Arc::new(InMemoryTaskStore::new()),
        TaskManagerConfig::default().max_concurrent_tasks,
    );

    let SubmittedTask { id, subscription } = manager
        .submit(TaskRequest::new("host-1", "echo detached"))
        .await
        .expect("submit");
    drop(subscription);

    let result = manager
        .wait(&id)
        .await
        .expect("task continues without subscriber");
    assert_eq!(result.stdout, b"fake-out\n");
    assert_eq!(manager.status(&id).await, Some(TaskStatus::Completed));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sqlite_history_survives_manager_recreation() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("tasks.db");

    let store = Arc::new(SqliteTaskStore::connect(&db_path).await.expect("connect"));
    let manager = manager(
        FakeExecutor::new(FakeMode::Echo),
        store.clone(),
        TaskManagerConfig::default().max_concurrent_tasks,
    );
    let submitted = manager
        .submit(TaskRequest::new("host-persist", "echo persisted"))
        .await
        .expect("submit");
    manager.wait(&submitted.id).await.expect("wait");
    drop(manager);

    let reopened = SqliteTaskStore::connect(&db_path).await.expect("reopen");
    let stored = reopened
        .get(&submitted.id)
        .await
        .expect("get")
        .expect("stored task");
    assert_eq!(stored.status, StoredTaskStatus::Completed);
    assert_eq!(stored.stdout, b"fake-out\n");

    let manager = TaskManager::new(
        FakeExecutor::new(FakeMode::Echo),
        Arc::new(reopened),
        TaskManagerConfig::default(),
    );
    let history = manager.history(10).await.expect("history");
    let info = history
        .iter()
        .find(|info| info.id == submitted.id)
        .expect("task in history");
    assert_eq!(info.status, TaskStatus::Completed);

    let persisted = manager
        .stored_task(&submitted.id)
        .await
        .expect("load stored task")
        .expect("persisted task");
    assert_eq!(persisted.stdout, b"fake-out\n");
}
