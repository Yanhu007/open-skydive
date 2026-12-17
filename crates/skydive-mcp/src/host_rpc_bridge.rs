//! Bidirectional `HostRpc` IPC framing and `<= 2 fps` `PiP` activity-frame throttler.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;
use skydive_proto::{
    HostRpcNotification, HostSettingsSchema, SettingControlKind, UpgradeOutcome,
    default_host_settings_schema,
};
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader};

use crate::server::{MAX_PIP_HEIGHT, MAX_PIP_WIDTH, validate_activity_frame};

/// Thread-safe dynamic settings store backing `host.get_settings_schema` and `host.update_settings`.
#[derive(Debug)]
pub struct HostSettingsStore {
    schema: Mutex<HostSettingsSchema>,
}

impl Default for HostSettingsStore {
    fn default() -> Self {
        Self::new()
    }
}

impl HostSettingsStore {
    /// Initializes the store from [`default_host_settings_schema`].
    pub fn new() -> Self {
        Self {
            schema: Mutex::new(default_host_settings_schema()),
        }
    }

    /// Returns a snapshot of the current dynamic settings schema.
    pub fn schema(&self) -> HostSettingsSchema {
        self.schema
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Validates and applies `updates`, returning the list of keys successfully applied.
    pub fn apply_updates(
        &self,
        updates: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<Vec<String>, String> {
        let mut guard = self
            .schema
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut applied = Vec::new();
        for (key, val) in updates {
            let Some(desc) = guard.controls.iter_mut().find(|c| c.key == *key) else {
                return Err(format!("unknown setting key `{key}`"));
            };
            match &mut desc.control {
                SettingControlKind::Toggle { value } => {
                    let b = val
                        .as_bool()
                        .ok_or_else(|| format!("setting `{key}` expects a boolean"))?;
                    *value = b;
                }
                SettingControlKind::Slider {
                    value, min, max, ..
                } => {
                    let n = val
                        .as_f64()
                        .ok_or_else(|| format!("setting `{key}` expects a number"))?;
                    if !n.is_finite() || n < *min || n > *max {
                        return Err(format!("setting `{key}` value {n} outside [{min}, {max}]"));
                    }
                    *value = n;
                }
                SettingControlKind::Select { value, options } => {
                    let s = val
                        .as_str()
                        .ok_or_else(|| format!("setting `{key}` expects a string"))?;
                    if !options.iter().any(|opt| opt == s) {
                        return Err(format!(
                            "setting `{key}` value `{s}` not in allowed options"
                        ));
                    }
                    s.clone_into(value);
                }
            }
            applied.push(key.clone());
        }
        Ok(applied)
    }
}

/// Coordinates idle-safe atomic daemon upgrades (`host.update_if_idle`).
#[derive(Debug, Default)]
pub struct IdleUpgradeGate {
    active_tasks: AtomicU32,
    upgrade_latched: AtomicBool,
}

impl IdleUpgradeGate {
    /// Creates a new idle upgrade gate with zero active tasks.
    pub const fn new() -> Self {
        Self {
            active_tasks: AtomicU32::new(0),
            upgrade_latched: AtomicBool::new(false),
        }
    }

    /// Marks a task as started; returns `false` if an atomic upgrade is already latched.
    pub fn enter_task(&self) -> bool {
        if self.upgrade_latched.load(Ordering::Acquire) {
            return false;
        }
        self.active_tasks.fetch_add(1, Ordering::AcqRel);
        if self.upgrade_latched.load(Ordering::Acquire) {
            self.active_tasks.fetch_sub(1, Ordering::AcqRel);
            return false;
        }
        true
    }

    /// Marks a task as finished.
    pub fn leave_task(&self) {
        self.active_tasks.fetch_sub(1, Ordering::AcqRel);
    }

    /// Evaluates an `host.update_if_idle` upgrade request.
    ///
    /// Returns [`UpgradeOutcome::DeferredBusy`] while tasks remain active, or latches
    /// `upgrade_latched` and returns [`UpgradeOutcome::ReadyToSwap`] when idle.
    pub fn try_begin_upgrade(&self, target_version: &str, staging_path: &str) -> UpgradeOutcome {
        if target_version.trim().is_empty() || staging_path.trim().is_empty() {
            return UpgradeOutcome::Rejected {
                reason: "target_version and staging_path must be non-empty".to_owned(),
            };
        }
        if self.upgrade_latched.load(Ordering::Acquire) {
            return UpgradeOutcome::Rejected {
                reason: "upgrade already in progress".to_owned(),
            };
        }
        let active = self.active_tasks.load(Ordering::Acquire);
        if active > 0 {
            return UpgradeOutcome::DeferredBusy {
                active_tasks: active,
            };
        }
        if self
            .upgrade_latched
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return UpgradeOutcome::Rejected {
                reason: "upgrade already in progress".to_owned(),
            };
        }
        // Double-check against a concurrent task entry right before the CAS.
        let post_active = self.active_tasks.load(Ordering::Acquire);
        if post_active > 0 {
            self.upgrade_latched.store(false, Ordering::Release);
            return UpgradeOutcome::DeferredBusy {
                active_tasks: post_active,
            };
        }
        UpgradeOutcome::ReadyToSwap
    }
}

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
