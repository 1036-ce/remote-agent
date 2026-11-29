//! Persistence for hosts, tasks, and execution history.
//!
//! Task history is stored through the [`TaskStore`] port. [`SqliteTaskStore`]
//! is the default durable implementation; [`InMemoryTaskStore`] is useful for
//! tests and ephemeral runs.

#![forbid(unsafe_code)]

mod error;
mod memory;
mod model;
mod sqlite;
mod store;

pub use error::{Result, StorageError};
pub use memory::InMemoryTaskStore;
pub use model::{StoredTask, StoredTaskStatus};
pub use sqlite::SqliteTaskStore;
pub use store::TaskStore;
