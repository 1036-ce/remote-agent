use russh::client;
use russh::{ChannelMsg, ChannelWriteHalf};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::connection::SshConnection;
use crate::error::Result;

/// Configuration for an interactive PTY session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtyOptions {
    /// Terminal type sent to the server.
    pub term: String,
    /// Terminal width in columns.
    pub cols: u32,
    /// Terminal height in rows.
    pub rows: u32,
    /// Pixel width, when known.
    pub pix_width: u32,
    /// Pixel height, when known.
    pub pix_height: u32,
}

impl Default for PtyOptions {
    fn default() -> Self {
        Self {
            term: "xterm".to_owned(),
            cols: 80,
            rows: 24,
            pix_width: 0,
            pix_height: 0,
        }
    }
}

impl PtyOptions {
    /// Creates options for the given terminal type and size.
    #[must_use]
    pub fn new(term: impl Into<String>, cols: u32, rows: u32) -> Self {
        Self {
            term: term.into(),
            cols,
            rows,
            pix_width: 0,
            pix_height: 0,
        }
    }

    /// Sets the pixel dimensions.
    #[must_use]
    pub fn with_pixel_size(mut self, width: u32, height: u32) -> Self {
        self.pix_width = width;
        self.pix_height = height;
        self
    }
}

/// Events emitted by a PTY session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtyEvent {
    /// Data written to the terminal.
    Data(Vec<u8>),
    /// Extended data (typically stderr).
    ExtendedData {
        /// Extended-data type, usually 1 for stderr.
        ext: u32,
        /// Payload.
        data: Vec<u8>,
    },
    /// The remote process exited with this status.
    ExitStatus(u32),
    /// The channel was closed.
    Closed,
}

/// An interactive shell backed by a PTY channel.
pub struct PtySession {
    write_half: ChannelWriteHalf<client::Msg>,
    events: mpsc::Receiver<PtyEvent>,
    reader: Option<JoinHandle<()>>,
}

impl SshConnection {
    /// Opens an interactive shell with a PTY.
    pub async fn open_pty(&self, options: PtyOptions) -> Result<PtySession> {
        let channel = self.open_session().await?;
        let (mut read_half, write_half) = channel.split();

        write_half
            .request_pty(
                true,
                &options.term,
                options.cols,
                options.rows,
                options.pix_width,
                options.pix_height,
                &[],
            )
            .await?;
        write_half.request_shell(true).await?;

        let (sender, receiver) = mpsc::channel(64);
        let reader = tokio::spawn(async move {
            while let Some(message) = read_half.wait().await {
                let event = match message {
                    ChannelMsg::Data { data } => PtyEvent::Data(data.to_vec()),
                    ChannelMsg::ExtendedData { data, ext } => PtyEvent::ExtendedData {
                        ext,
                        data: data.to_vec(),
                    },
                    ChannelMsg::ExitStatus { exit_status } => PtyEvent::ExitStatus(exit_status),
                    // Eof only closes the data stream; exit status and Close
                    // may still follow.
                    ChannelMsg::Eof => continue,
                    ChannelMsg::Close => break,
                    _ => continue,
                };

                if sender.send(event).await.is_err() {
                    return;
                }
            }

            let _ = sender.send(PtyEvent::Closed).await;
        });

        Ok(PtySession {
            write_half,
            events: receiver,
            reader: Some(reader),
        })
    }
}

impl PtySession {
    /// Writes bytes to the remote shell's stdin.
    pub async fn write(&self, data: impl AsRef<[u8]>) -> Result<()> {
        self.write_half.data_bytes(data.as_ref().to_vec()).await?;
        Ok(())
    }

    /// Resizes the remote terminal.
    pub async fn resize(&self, cols: u32, rows: u32) -> Result<()> {
        self.write_half.window_change(cols, rows, 0, 0).await?;
        Ok(())
    }

    /// Sends EOF to the remote shell without waiting for it to exit.
    pub async fn eof(&self) -> Result<()> {
        self.write_half.eof().await?;
        Ok(())
    }

    /// Waits for the next PTY event.
    pub async fn next_event(&mut self) -> Option<PtyEvent> {
        self.events.recv().await
    }

    /// Closes the shell and stops the output reader.
    pub async fn close(mut self) -> Result<()> {
        let _ = self.write_half.eof().await;
        let _ = self.write_half.close().await;

        if let Some(reader) = self.reader.take() {
            reader.abort();
            let _ = reader.await;
        }

        Ok(())
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        if let Some(reader) = self.reader.take() {
            reader.abort();
        }
    }
}
