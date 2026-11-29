#![cfg(unix)]

use std::env;
use std::sync::Arc;
use std::time::Duration;

use remote_common::TaskId;
use ssh_core::{AuthMethod, HostConfig, HostKeyPolicy, SshConnectOptions, SshConnection};
use storage::{InMemoryTaskStore, StoredTaskStatus, TaskStore};
use task_manager::{
    TaskEvent, TaskEventKind, TaskManager, TaskManagerConfig, TaskRequest, TaskStatus,
    TaskSubscription,
};

fn required_env(name: &str) -> String {
    env::var(name).unwrap_or_else(|_| panic!("{name} must be set"))
}

fn connect_options() -> SshConnectOptions {
    let key_path = required_env("REMOTE_AGENT_SSH_KEY");
    let auth = match env::var("REMOTE_AGENT_SSH_KEY_PASSPHRASE") {
        Ok(passphrase) => AuthMethod::private_key_with_passphrase(key_path, passphrase),
        Err(_) => AuthMethod::private_key(key_path),
    };

    let mut options = SshConnectOptions::new(auth)
        .with_connect_timeout(Duration::from_secs(20))
        .with_keepalive(Some(Duration::from_secs(30)), 3);
    if let Ok(path) = env::var("REMOTE_AGENT_SSH_KNOWN_HOSTS") {
        options.host_key_policy = HostKeyPolicy::known_hosts(path);
    }
    options
}

async fn collect_until_terminal(subscription: &mut TaskSubscription) -> Vec<TaskEvent> {
    let mut events = Vec::new();

    loop {
        let event = tokio::time::timeout(Duration::from_secs(30), subscription.next())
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
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);

    loop {
        if manager.status(id).await == Some(status) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "task did not reach {status:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn stdout_contains(events: &[TaskEvent], needle: &[u8]) -> bool {
    events.iter().any(|event| {
        matches!(
            &event.event,
            TaskEventKind::Stdout(data)
                if data.windows(needle.len()).any(|window| window == needle)
        )
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires REMOTE_AGENT_SSH_HOST/USER/KEY and a reachable SSH server"]
async fn real_vps_task_acceptance() {
    let host = required_env("REMOTE_AGENT_SSH_HOST");
    let port = env::var("REMOTE_AGENT_SSH_PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(22);
    let username = required_env("REMOTE_AGENT_SSH_USER");

    let connection = Arc::new(
        SshConnection::connect(
            HostConfig::new("vps", "VPS", host, port, username),
            connect_options(),
        )
        .await
        .expect("connect to the VPS"),
    );
    let store = Arc::new(InMemoryTaskStore::new());
    let manager = TaskManager::new(
        connection.clone(),
        store.clone(),
        TaskManagerConfig {
            max_concurrent_tasks: 4,
            ..TaskManagerConfig::default()
        },
    );

    let mut long = manager
        .submit(TaskRequest::new(
            "vps",
            "sh -c 'echo long-start; sleep 30; echo long-done'",
        ))
        .await
        .expect("submit long task");
    wait_for_status(&manager, &long.id, TaskStatus::Running).await;
    manager.cancel(&long.id).await.expect("cancel long task");
    let long_events = collect_until_terminal(&mut long.subscription).await;
    assert!(matches!(
        long_events.last().expect("terminal event").event,
        TaskEventKind::Cancelled
    ));
    let long_result = manager.wait(&long.id).await.expect("long task result");
    assert!(long_result.cancelled);

    let mut first = manager
        .submit(TaskRequest::new(
            "vps",
            "sh -c 'echo first; sleep 0.2; echo first-done'",
        ))
        .await
        .expect("submit first");
    let mut second = manager
        .submit(TaskRequest::new(
            "vps",
            "sh -c 'echo second; sleep 0.2; echo second-done'",
        ))
        .await
        .expect("submit second");

    let first_events = collect_until_terminal(&mut first.subscription).await;
    let second_events = collect_until_terminal(&mut second.subscription).await;

    assert!(stdout_contains(&first_events, b"first-done"));
    assert!(!stdout_contains(&first_events, b"second-done"));
    assert!(stdout_contains(&second_events, b"second-done"));
    assert!(!stdout_contains(&second_events, b"first-done"));

    let first_result = manager.wait(&first.id).await.expect("first result");
    let second_result = manager.wait(&second.id).await.expect("second result");
    assert_eq!(first_result.stdout, b"first\nfirst-done\n");
    assert_eq!(second_result.stdout, b"second\nsecond-done\n");
    assert_eq!(first_result.exit_status, Some(0));
    assert_eq!(second_result.exit_status, Some(0));

    assert_eq!(manager.status(&first.id).await, Some(TaskStatus::Completed));
    assert_eq!(
        manager.status(&second.id).await,
        Some(TaskStatus::Completed)
    );

    let stored_first = store
        .get(&first.id)
        .await
        .expect("store first")
        .expect("stored first");
    assert_eq!(stored_first.status, StoredTaskStatus::Completed);
    assert_eq!(stored_first.stdout, b"first\nfirst-done\n");

    let timed = manager
        .submit(TaskRequest::new("vps", "sleep 30").with_timeout(Duration::from_secs(1)))
        .await
        .expect("submit timed task");
    let timed_result = manager.wait(&timed.id).await.expect("timed task result");
    assert!(timed_result.timed_out);
    assert_eq!(manager.status(&timed.id).await, Some(TaskStatus::TimedOut));
    let stored_timed = store
        .get(&timed.id)
        .await
        .expect("store timed")
        .expect("stored timed");
    assert_eq!(stored_timed.status, StoredTaskStatus::TimedOut);
    assert!(stored_timed.timed_out);

    let limited = manager
        .submit(TaskRequest::new("vps", "printf '0123456789'").with_max_output_bytes(4))
        .await
        .expect("submit limited task");
    let limited_result = manager.wait(&limited.id).await.expect("limited result");
    assert_eq!(limited_result.stdout, b"0123");
    assert!(limited_result.truncated);
    let stored_limited = store
        .get(&limited.id)
        .await
        .expect("store limited")
        .expect("stored limited");
    assert!(stored_limited.truncated);
    assert_eq!(stored_limited.stdout, b"0123");

    let mut disconnected = manager
        .submit(TaskRequest::new("vps", "sleep 30"))
        .await
        .expect("submit disconnect task");
    wait_for_status(&manager, &disconnected.id, TaskStatus::Running).await;
    connection.disconnect().await.expect("disconnect");
    let outcome = tokio::time::timeout(Duration::from_secs(10), manager.wait(&disconnected.id))
        .await
        .expect("task did not finish after connection loss");
    assert!(outcome.is_err(), "task should fail after connection loss");
    assert_eq!(
        manager.status(&disconnected.id).await,
        Some(TaskStatus::Failed)
    );

    let disconnect_events = collect_until_terminal(&mut disconnected.subscription).await;
    assert!(matches!(
        disconnect_events.last().expect("terminal event").event,
        TaskEventKind::Failed(_)
    ));
}
