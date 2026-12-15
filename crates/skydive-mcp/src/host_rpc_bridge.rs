//! PM Studio bidirectional `HostRpc` IPC framing and `<= 2 fps` `PiP` activity-frame throttler.

use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;
use skydive_proto::HostRpcNotification;
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader};

use crate::server::{MAX_PIP_HEIGHT, MAX_PIP_WIDTH, validate_activity_frame};

/// Minimum interval between `host.activity_frame` `PiP` notifications (`500 ms` = max `2 fps`).
pub const MIN_PIP_INTERVAL: Duration = Duration::from_millis(500);

/// Enforces both `<= 480x300` resolution bounds and `<= 2 fps` rate limiting on `host.activity_frame`.
#[derive(Debug, Default)]
pub struct PipFrameThrottler {
    last_sent_at: Option<Instant>,
}

impl PipFrameThrottler {
    /// Creates a new `PiP` throttler.
    pub const fn new() -> Self {
        Self { last_sent_at: None }
    }

    /// Returns `true` if `notif` satisfies size bounds and rate-limit interval at `now`.
    pub fn allow(&mut self, notif: &HostRpcNotification, now: Instant) -> bool {
        if !validate_activity_frame(notif) {
            return false;
        }
        if let Some(prev) = self.last_sent_at
            && now.saturating_duration_since(prev) < MIN_PIP_INTERVAL
        {
            return false;
        }
        self.last_sent_at = Some(now);
        true
    }

    /// Returns the maximum permitted `(width, height)` for `host.activity_frame`.
    pub const fn max_dimensions() -> (u16, u16) {
        (MAX_PIP_WIDTH, MAX_PIP_HEIGHT)
    }
}

/// Line-delimited JSON-RPC transport over any local IPC stream (Windows `NamedPipe` / macOS `UnixStream`).
#[derive(Debug)]
pub struct HostRpcIpc<S> {
    reader: BufReader<S>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> HostRpcIpc<S> {
    /// Wraps a bidirectional local IPC stream.
    pub fn new(stream: S) -> Self {
        Self {
            reader: BufReader::new(stream),
        }
    }

    /// Sends one JSON-encoded `HostRpcRequest`, `HostRpcResponse`, or `HostRpcNotification` line.
    pub async fn send<T: Serialize>(&mut self, msg: &T) -> std::io::Result<()> {
        let mut line = serde_json::to_string(msg)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        line.push('\n');
        self.reader.get_mut().write_all(line.as_bytes()).await?;
        self.reader.get_mut().flush().await
    }

    /// Reads the next JSON line and deserializes it into `T` (`Ok(None)` on EOF).
    pub async fn recv<T: DeserializeOwned>(&mut self) -> std::io::Result<Option<T>> {
        let mut line = String::new();
        let n = self.reader.read_line(&mut line).await?;
        if n == 0 {
            return Ok(None);
        }
        let parsed = serde_json::from_str(line.trim())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        Ok(Some(parsed))
    }
}
