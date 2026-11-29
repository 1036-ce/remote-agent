use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use remote_core::{Approver, PermissionDecision, PermissionRequest};
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::{Mutex, oneshot};
use uuid::Uuid;

const APPROVAL_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const APPROVAL_EVENT: &str = "permission-request";
const APPROVAL_RESOLVED_EVENT: &str = "approval-resolved";
const MAX_HISTORY: usize = 100;

/// A mutating operation waiting for a user decision.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingApproval {
    /// Identifier used by `resolve_approval`.
    pub id: String,
    /// Operation details shown to the user.
    pub request: PermissionRequest,
    /// Creation time as Unix milliseconds.
    pub created_at_ms: i64,
}

/// An approval that has already been decided.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRecord {
    /// Identifier of the original request.
    pub id: String,
    /// Operation details.
    pub request: PermissionRequest,
    /// `allowed`, `denied`, `expired`, or `withdrawn`.
    pub decision: String,
    /// Human-readable reason, when available.
    pub reason: Option<String>,
    /// Creation time as Unix milliseconds.
    pub created_at_ms: i64,
    /// Resolution time as Unix milliseconds.
    pub resolved_at_ms: i64,
}

struct PendingEntry {
    request: PermissionRequest,
    created_at_ms: i64,
    sender: oneshot::Sender<bool>,
}

#[derive(Default)]
struct BrokerInner {
    pending: HashMap<String, PendingEntry>,
    history: VecDeque<ApprovalRecord>,
}

/// Bridges `Confirm` mode to the desktop UI.
#[derive(Clone)]
pub struct ApprovalBroker {
    app: AppHandle,
    inner: Arc<Mutex<BrokerInner>>,
}

impl ApprovalBroker {
    /// Creates a broker that emits approval requests to the frontend.
    #[must_use]
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            inner: Arc::new(Mutex::new(BrokerInner::default())),
        }
    }

    /// Returns current pending approvals, oldest first.
    pub async fn list(&self) -> Vec<PendingApproval> {
        let inner = self.inner.lock().await;
        let mut pending: Vec<_> = inner
            .pending
            .iter()
            .map(|(id, entry)| PendingApproval {
                id: id.clone(),
                request: entry.request.clone(),
                created_at_ms: entry.created_at_ms,
            })
            .collect();
        pending.sort_by(|left, right| {
            left.created_at_ms
                .cmp(&right.created_at_ms)
                .then_with(|| left.id.cmp(&right.id))
        });
        pending
    }

    /// Returns recent resolved approvals, newest first.
    pub async fn history(&self) -> Vec<ApprovalRecord> {
        self.inner
            .lock()
            .await
            .history
            .iter()
            .rev()
            .cloned()
            .collect()
    }

    /// Resolves one approval. Returns `false` when the request is no longer pending.
    pub async fn resolve(&self, id: &str, approved: bool) -> bool {
        let mut inner = self.inner.lock().await;
        let Some(entry) = inner.pending.remove(id) else {
            return false;
        };

        let sent = entry.sender.send(approved).is_ok();
        let (decision, reason) = if !sent {
            (
                "withdrawn",
                Some("approval request was withdrawn".to_owned()),
            )
        } else if approved {
            ("allowed", None)
        } else {
            ("denied", Some("denied by user".to_owned()))
        };
        let record = ApprovalRecord {
            id: id.to_owned(),
            request: entry.request,
            decision: decision.to_owned(),
            reason,
            created_at_ms: entry.created_at_ms,
            resolved_at_ms: now_ms(),
        };
        push_history(&mut inner, record.clone());
        drop(inner);

        if let Err(error) = self.app.emit(APPROVAL_RESOLVED_EVENT, record) {
            tracing::warn!(%error, "failed to emit approval resolution");
        }
        tracing::info!(approval_id = %id, approved, resolved = sent, "approval resolved");
        sent
    }

    async fn request(&self, request: &PermissionRequest) -> PermissionDecision {
        let id = Uuid::new_v4().to_string();
        let created_at_ms = now_ms();
        let (sender, receiver) = oneshot::channel();

        self.inner.lock().await.pending.insert(
            id.clone(),
            PendingEntry {
                request: request.clone(),
                created_at_ms,
                sender,
            },
        );

        tracing::info!(
            approval_id = %id,
            tool = %request.tool,
            host = ?request.host_id,
            "approval requested"
        );

        let payload = PendingApproval {
            id: id.clone(),
            request: request.clone(),
            created_at_ms,
        };
        if let Err(error) = self.app.emit(APPROVAL_EVENT, payload) {
            self.inner.lock().await.pending.remove(&id);
            return PermissionDecision::Deny(format!("failed to notify the desktop UI: {error}"));
        }

        match tokio::time::timeout(APPROVAL_TIMEOUT, receiver).await {
            Ok(Ok(true)) => PermissionDecision::Allow,
            Ok(Ok(false)) => PermissionDecision::Deny("denied by user".to_owned()),
            Ok(Err(_)) => PermissionDecision::Deny("approval request was withdrawn".to_owned()),
            Err(_) => {
                let mut inner = self.inner.lock().await;
                if let Some(entry) = inner.pending.remove(&id) {
                    let record = ApprovalRecord {
                        id: id.clone(),
                        request: entry.request,
                        decision: "expired".to_owned(),
                        reason: Some("approval timed out".to_owned()),
                        created_at_ms: entry.created_at_ms,
                        resolved_at_ms: now_ms(),
                    };
                    push_history(&mut inner, record.clone());
                    drop(inner);
                    if let Err(error) = self.app.emit(APPROVAL_RESOLVED_EVENT, record) {
                        tracing::warn!(%error, "failed to emit approval resolution");
                    }
                }
                tracing::warn!(approval_id = %id, "approval timed out");
                PermissionDecision::Deny("approval timed out".to_owned())
            }
        }
    }
}

#[async_trait]
impl Approver for ApprovalBroker {
    async fn approve(&self, request: &PermissionRequest) -> PermissionDecision {
        self.request(request).await
    }
}

fn push_history(inner: &mut BrokerInner, record: ApprovalRecord) {
    inner.history.push_back(record);
    while inner.history.len() > MAX_HISTORY {
        inner.history.pop_front();
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}
