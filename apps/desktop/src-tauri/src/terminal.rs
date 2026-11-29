use std::collections::HashMap;
use std::sync::Arc;

use serde::Serialize;
use ssh_core::{PtyEvent, PtySession};
use tauri::{AppHandle, Emitter};
use tokio::sync::{Mutex, mpsc};
use uuid::Uuid;

enum PtyCommand {
    Write(Vec<u8>),
    Resize { cols: u32, rows: u32 },
    Close,
}

/// Event sent to the renderer for one terminal session.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalEvent {
    /// Session identifier returned by `open_terminal`.
    pub session_id: String,
    /// PTY payload.
    pub event: TerminalEventKind,
}

/// PTY payload variants exposed to xterm.js.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TerminalEventKind {
    /// Standard output bytes.
    Data {
        /// Raw bytes.
        data: Vec<u8>,
    },
    /// Extended output bytes, typically stderr.
    ExtendedData {
        /// Extended-data type.
        ext: u32,
        /// Raw bytes.
        data: Vec<u8>,
    },
    /// Remote process exit status.
    ExitStatus {
        /// Exit status.
        status: u32,
    },
    /// Channel closed.
    Closed,
    /// Local write/resize failure.
    Error {
        /// Human-readable error.
        message: String,
    },
}

/// Owns PTY driver tasks and command channels.
pub struct TerminalManager {
    app: AppHandle,
    sessions: Arc<Mutex<HashMap<String, mpsc::Sender<PtyCommand>>>>,
}

impl TerminalManager {
    /// Creates an empty terminal manager.
    #[must_use]
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            sessions: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Registers an opened PTY and starts its driver task.
    pub async fn register(&self, pty: PtySession) -> String {
        let session_id = Uuid::new_v4().to_string();
        let (sender, receiver) = mpsc::channel(64);
        self.sessions
            .lock()
            .await
            .insert(session_id.clone(), sender);

        let app = self.app.clone();
        let sessions = Arc::clone(&self.sessions);
        let task_id = session_id.clone();
        tokio::spawn(async move {
            run_session(pty, receiver, app, task_id.clone()).await;
            sessions.lock().await.remove(&task_id);
        });

        session_id
    }

    /// Writes bytes to a session.
    pub async fn write(&self, session_id: &str, data: Vec<u8>) -> Result<(), String> {
        let sender = self
            .sessions
            .lock()
            .await
            .get(session_id)
            .cloned()
            .ok_or_else(|| format!("terminal session not found: {session_id}"))?;
        sender
            .send(PtyCommand::Write(data))
            .await
            .map_err(|_| "terminal session is closed".to_owned())
    }

    /// Resizes a session.
    pub async fn resize(&self, session_id: &str, cols: u32, rows: u32) -> Result<(), String> {
        let sender = self
            .sessions
            .lock()
            .await
            .get(session_id)
            .cloned()
            .ok_or_else(|| format!("terminal session not found: {session_id}"))?;
        sender
            .send(PtyCommand::Resize { cols, rows })
            .await
            .map_err(|_| "terminal session is closed".to_owned())
    }

    /// Requests session close. Returns `false` when it was already gone.
    pub async fn close(&self, session_id: &str) -> bool {
        let sender = self.sessions.lock().await.remove(session_id);
        match sender {
            Some(sender) => sender.send(PtyCommand::Close).await.is_ok(),
            None => false,
        }
    }
}

async fn run_session(
    mut pty: PtySession,
    mut commands: mpsc::Receiver<PtyCommand>,
    app: AppHandle,
    session_id: String,
) {
    loop {
        tokio::select! {
            command = commands.recv() => {
                match command {
                    Some(PtyCommand::Write(data)) => {
                        if let Err(error) = pty.write(&data).await {
                            emit(
                                &app,
                                &session_id,
                                TerminalEventKind::Error {
                                    message: error.to_string(),
                                },
                            );
                            break;
                        }
                    }
                    Some(PtyCommand::Resize { cols, rows }) => {
                        if let Err(error) = pty.resize(cols, rows).await {
                            emit(
                                &app,
                                &session_id,
                                TerminalEventKind::Error {
                                    message: error.to_string(),
                                },
                            );
                        }
                    }
                    Some(PtyCommand::Close) | None => {
                        let _ = pty.close().await;
                        emit(&app, &session_id, TerminalEventKind::Closed);
                        break;
                    }
                }
            }
            event = pty.next_event() => {
                match event {
                    Some(PtyEvent::Data(data)) => {
                        emit(&app, &session_id, TerminalEventKind::Data { data });
                    }
                    Some(PtyEvent::ExtendedData { ext, data }) => {
                        emit(
                            &app,
                            &session_id,
                            TerminalEventKind::ExtendedData { ext, data },
                        );
                    }
                    Some(PtyEvent::ExitStatus(status)) => {
                        emit(
                            &app,
                            &session_id,
                            TerminalEventKind::ExitStatus { status },
                        );
                    }
                    Some(PtyEvent::Closed) | None => {
                        emit(&app, &session_id, TerminalEventKind::Closed);
                        break;
                    }
                }
            }
        }
    }
}

fn emit(app: &AppHandle, session_id: &str, event: TerminalEventKind) {
    let payload = TerminalEvent {
        session_id: session_id.to_owned(),
        event,
    };
    if let Err(error) = app.emit("pty-event", payload) {
        tracing::warn!(%error, "failed to emit terminal event");
    }
}
