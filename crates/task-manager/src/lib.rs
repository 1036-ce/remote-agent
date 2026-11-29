//! Task lifecycle management, output streaming, cancellation, and timeouts.
//!
//! A [`TaskManager`] wraps a [`TaskExecutor`] (normally an SSH connection) and
//! turns command execution into observable tasks. Tasks are queued through a
//! concurrency limiter, emit [`TaskEvent`]s through broadcast subscriptions,
//! and persist snapshots through [`storage::TaskStore`].

#![forbid(unsafe_code)]

mod error;
mod events;
mod executor;
mod manager;
mod request;

pub use error::{Result, TaskError};
pub use events::{TaskEvent, TaskEventKind, TaskInfo, TaskStatus, TaskSubscription};
pub use executor::TaskExecutor;
pub use manager::{SubmittedTask, TaskManager};
pub use request::{TaskManagerConfig, TaskRequest};
