use std::ops::Range;
use std::time::Duration;

use russh::ChannelMsg;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until};
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

use crate::connection::SshConnection;
use crate::error::Result;

/// A one-shot remote command request.
#[derive(Debug, Clone)]
pub struct ExecRequest {
    /// Command passed to the remote shell.
    pub command: String,
    /// Optional execution deadline.
    pub timeout: Option<Duration>,
    /// Optional cancellation signal.
    pub cancel: Option<CancellationToken>,
    /// Maximum combined stdout + stderr bytes to retain.
    ///
    /// When the limit is reached, the channel is still drained so the exit
    /// status can be collected, but further output is discarded and
    /// [`ExecResult::truncated`] is set.
    pub max_output_bytes: Option<usize>,
}

impl ExecRequest {
    /// Creates a request for a command.
    #[must_use]
    pub fn new(command: impl Into<String>) -> Self {
        Self {
            command: command.into(),
            timeout: None,
            cancel: None,
            max_output_bytes: None,
        }
    }

    /// Sets an execution deadline.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Attaches a cancellation token.
    #[must_use]
    pub fn with_cancel(mut self, cancel: CancellationToken) -> Self {
        self.cancel = Some(cancel);
        self
    }

    /// Limits retained output across stdout and stderr.
    #[must_use]
    pub fn with_max_output_bytes(mut self, max_output_bytes: usize) -> Self {
        self.max_output_bytes = Some(max_output_bytes);
        self
    }
}

/// A chunk of output produced while a command is running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecOutput {
    /// Standard output bytes.
    Stdout(Vec<u8>),
    /// Standard error bytes.
    Stderr(Vec<u8>),
}

/// Result of a one-shot remote command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecResult {
    /// Bytes written to stdout.
    pub stdout: Vec<u8>,
    /// Bytes written to stderr.
    pub stderr: Vec<u8>,
    /// Exit status reported by the server, if it sent one.
    pub exit_status: Option<u32>,
    /// Whether the deadline was reached.
    pub timed_out: bool,
    /// Whether the cancellation token fired.
    pub cancelled: bool,
    /// Whether output was discarded because of the configured limit.
    pub truncated: bool,
}

impl ExecResult {
    /// Returns `true` when the command exited successfully.
    #[must_use]
    pub fn success(&self) -> bool {
        self.exit_status == Some(0) && !self.timed_out && !self.cancelled
    }

    /// Returns a human-readable summary of the command result.
    ///
    /// Output is decoded as UTF-8 lossily, so arbitrary remote bytes never make
    /// this method fail. Empty streams are rendered as `(empty)`.
    #[must_use]
    pub fn human_readable_string(&self) -> String {
        let status = if self.timed_out {
            "timed out"
        } else if self.cancelled {
            "cancelled"
        } else if self.success() {
            "success"
        } else {
            "failed"
        };

        let exit_status = self
            .exit_status
            .map_or_else(|| "unknown".to_owned(), |status| status.to_string());
        let truncation = if self.truncated {
            "\noutput truncated: true"
        } else {
            ""
        };

        format!(
            "status: {status}\nexit status: {exit_status}{truncation}\nstdout:\n{}\nstderr:\n{}",
            render_stream(&self.stdout),
            render_stream(&self.stderr),
        )
    }
}

fn render_stream(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    if bytes.is_empty() {
        std::borrow::Cow::Borrowed("(empty)")
    } else {
        String::from_utf8_lossy(bytes)
    }
}

impl SshConnection {
    /// Executes a command on a dedicated session channel.
    ///
    /// stdout and stderr are captured separately. On timeout or cancellation,
    /// the channel is terminated and the partial output is returned with the
    /// corresponding flag set.
    pub async fn exec(&self, request: ExecRequest) -> Result<ExecResult> {
        self.exec_inner(request, None).await
    }

    /// Executes a command while streaming output chunks through `output`.
    ///
    /// The returned result still contains the retained output. The sender is
    /// dropped when execution finishes; a closed receiver does not stop the
    /// remote command.
    pub async fn exec_streaming(
        &self,
        request: ExecRequest,
        output: mpsc::Sender<ExecOutput>,
    ) -> Result<ExecResult> {
        self.exec_inner(request, Some(output)).await
    }

    async fn exec_inner(
        &self,
        request: ExecRequest,
        mut output: Option<mpsc::Sender<ExecOutput>>,
    ) -> Result<ExecResult> {
        let ExecRequest {
            command,
            timeout,
            cancel,
            max_output_bytes,
        } = request;

        let mut channel = self.open_session().await?;
        debug!(command_len = command.len(), "executing remote command");
        channel.exec(true, command).await?;

        let output_limit = max_output_bytes.unwrap_or(usize::MAX);
        let mut retained_output = 0usize;
        let mut truncated = false;
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut exit_status = None;
        let mut timed_out = false;
        let mut cancelled = false;

        let deadline = timeout.map(|duration| Instant::now() + duration);
        let timeout_future = async {
            match deadline {
                Some(deadline) => sleep_until(deadline).await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::pin!(timeout_future);

        let cancel_future = async {
            match &cancel {
                Some(token) => token.cancelled().await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::pin!(cancel_future);

        loop {
            tokio::select! {
                message = channel.wait() => {
                    match message {
                        Some(ChannelMsg::Data { data }) => {
                            if let Some(range) = retain_range(
                                data.len(),
                                &mut retained_output,
                                output_limit,
                                &mut truncated,
                            ) {
                                let chunk = data.slice(range);
                                stdout.extend_from_slice(&chunk);
                                send_output(&mut output, ExecOutput::Stdout(chunk.to_vec())).await;
                            }
                        }
                        Some(ChannelMsg::ExtendedData { data, ext: 1 }) => {
                            if let Some(range) = retain_range(
                                data.len(),
                                &mut retained_output,
                                output_limit,
                                &mut truncated,
                            ) {
                                let chunk = data.slice(range);
                                stderr.extend_from_slice(&chunk);
                                send_output(&mut output, ExecOutput::Stderr(chunk.to_vec())).await;
                            }
                        }
                        Some(ChannelMsg::ExitStatus { exit_status: status }) => {
                            exit_status = Some(status);
                        }
                        // Eof only closes the data stream; the exit status may
                        // arrive after it. Wait for Close (or end of channel).
                        Some(ChannelMsg::Eof) => {
                            if exit_status.is_some() {
                                break;
                            }
                        }
                        Some(ChannelMsg::Close) | None => break,
                        _ => {}
                    }
                }
                _ = &mut timeout_future => {
                    timed_out = true;
                    break;
                }
                _ = &mut cancel_future => {
                    cancelled = true;
                    break;
                }
            }
        }

        if timed_out || cancelled {
            warn!(timed_out, cancelled, "remote command interrupted");
            let _ = channel.signal(russh::Sig::TERM).await;
            let _ = channel.close().await;
        }

        Ok(ExecResult {
            stdout,
            stderr,
            exit_status,
            timed_out,
            cancelled,
            truncated,
        })
    }
}

fn retain_range(
    len: usize,
    retained: &mut usize,
    limit: usize,
    truncated: &mut bool,
) -> Option<Range<usize>> {
    if limit == 0 {
        if len > 0 {
            *truncated = true;
        }
        return None;
    }

    let remaining = limit.saturating_sub(*retained);
    if remaining == 0 {
        if len > 0 {
            *truncated = true;
        }
        return None;
    }

    let keep = len.min(remaining);
    *retained = (*retained).saturating_add(keep);
    if keep < len {
        *truncated = true;
    }

    (keep > 0).then_some(0..keep)
}

async fn send_output(output: &mut Option<mpsc::Sender<ExecOutput>>, event: ExecOutput) {
    let send_result = match output.as_ref() {
        Some(sender) => sender.send(event).await,
        None => return,
    };

    if send_result.is_err() {
        *output = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_readable_string_reports_success() {
        let result = ExecResult {
            stdout: b"hello\n".to_vec(),
            stderr: Vec::new(),
            exit_status: Some(0),
            timed_out: false,
            cancelled: false,
            truncated: false,
        };

        let text = result.human_readable_string();
        assert!(text.contains("status: success"));
        assert!(text.contains("exit status: 0"));
        assert!(text.contains("hello"));
        assert!(text.contains("stderr:\n(empty)"));
    }

    #[test]
    fn human_readable_string_reports_interruption_and_lossy_output() {
        let timeout = ExecResult {
            stdout: vec![0xff],
            stderr: b"err\n".to_vec(),
            exit_status: None,
            timed_out: true,
            cancelled: false,
            truncated: true,
        };
        let text = timeout.human_readable_string();
        assert!(text.contains("status: timed out"));
        assert!(text.contains("exit status: unknown"));
        assert!(text.contains("output truncated: true"));
        assert!(text.contains('\u{fffd}'));
        assert!(text.contains("err"));

        let cancelled = ExecResult {
            stdout: Vec::new(),
            stderr: Vec::new(),
            exit_status: Some(7),
            timed_out: false,
            cancelled: true,
            truncated: false,
        };
        assert!(
            cancelled
                .human_readable_string()
                .contains("status: cancelled")
        );

        let failed = ExecResult {
            stdout: Vec::new(),
            stderr: b"boom\n".to_vec(),
            exit_status: Some(7),
            timed_out: false,
            cancelled: false,
            truncated: false,
        };
        assert!(failed.human_readable_string().contains("status: failed"));
    }

    #[test]
    fn retain_range_shares_the_limit_across_streams() {
        let mut retained = 0;
        let mut truncated = false;

        assert_eq!(
            retain_range(3, &mut retained, 5, &mut truncated),
            Some(0..3)
        );
        assert_eq!(
            retain_range(4, &mut retained, 5, &mut truncated),
            Some(0..2)
        );
        assert!(truncated);
        assert_eq!(retain_range(1, &mut retained, 5, &mut truncated), None);
        assert_eq!(retained, 5);
    }
}
