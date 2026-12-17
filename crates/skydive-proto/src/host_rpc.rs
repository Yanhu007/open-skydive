//! Bidirectional Host RPC schemas for deep integration with managing desktop hosts.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::events::ApprovalScope;
use crate::types::Point;

/// Short-lived request-scoped Copilot bearer token lease supplied by a host.
///
/// The `Debug` implementation redacts `bearer_token` so credentials are never leaked into logs.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostAuthLease {
    /// Request-scoped GitHub Copilot bearer token (never logged or persisted to disk).
    pub bearer_token: String,
    /// Monotonic host profile/session generation for instant revocation.
    pub profile_generation: u64,
    /// Token expiration timestamp in Unix milliseconds.
    pub expires_at_unix_ms: u64,
    /// Optional custom Copilot API base URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
}

impl fmt::Debug for HostAuthLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostAuthLease")
            .field("bearer_token", &"[REDACTED]")
            .field("profile_generation", &self.profile_generation)
            .field("expires_at_unix_ms", &self.expires_at_unix_ms)
            .field("endpoint", &self.endpoint)
            .finish()
    }
}

/// UI control kind described by [`SettingControlDescriptor`] for dynamic host settings rendering.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SettingControlKind {
    /// Boolean on/off switch.
    Toggle {
        /// Current boolean value.
        value: bool,
    },
    /// Bounded numeric slider.
    Slider {
        /// Current numeric value.
        value: f64,
        /// Minimum permitted value.
        min: f64,
        /// Maximum permitted value.
        max: f64,
        /// UI step increment.
        step: f64,
    },
    /// Discrete single-choice enum picker.
    Select {
        /// Currently selected option.
        value: String,
        /// Allowed option identifiers.
        options: Vec<String>,
    },
}

/// Single dynamically rendered setting descriptor exposed over `host.get_settings_schema`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingControlDescriptor {
    /// Stable setting identifier key.
    pub key: String,
    /// Human-readable control label.
    pub label: String,
    /// Concise helper text for the host settings UI.
    pub description: String,
    /// Typed control definition and current value.
    pub control: SettingControlKind,
}

/// Dynamic settings schema fetched by desktop hosts rather than hardcoding native settings UIs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostSettingsSchema {
    /// Monotonic schema version.
    pub version: u32,
    /// Ordered setting control definitions.
    pub controls: Vec<SettingControlDescriptor>,
}

/// Returns the default dynamic settings schema advertised by `open-skydive`.
pub fn default_host_settings_schema() -> HostSettingsSchema {
    HostSettingsSchema {
        version: 1,
        controls: vec![
            SettingControlDescriptor {
                key: "cursor_speed".to_owned(),
                label: "Virtual Cursor Speed".to_owned(),
                description: "Controls virtual cursor animation cadence without slowing model inference.".to_owned(),
                control: SettingControlKind::Select {
                    value: "balanced".to_owned(),
                    options: vec![
                        "deliberate".to_owned(),
                        "balanced".to_owned(),
                        "fast".to_owned(),
                    ],
                },
            },
            SettingControlDescriptor {
                key: "click_pacing_enabled".to_owned(),
                label: "Pre-Click Pacing Guard".to_owned(),
                description: "Show a short cancellable countdown ring before medium-risk clicks.".to_owned(),
                control: SettingControlKind::Toggle { value: true },
            },
            SettingControlDescriptor {
                key: "click_pacing_ms".to_owned(),
                label: "Click Pacing Duration (ms)".to_owned(),
                description: "Countdown window before committing medium-risk clicks.".to_owned(),
                control: SettingControlKind::Slider {
                    value: 800.0,
                    min: 200.0,
                    max: 2500.0,
                    step: 100.0,
                },
            },
            SettingControlDescriptor {
                key: "multi_display_composition".to_owned(),
                label: "Multi-Display Side Strip".to_owned(),
                description: "Compose secondary monitors as side thumbnails alongside the active display.".to_owned(),
                control: SettingControlKind::Toggle { value: true },
            },
            SettingControlDescriptor {
                key: "background_first_dispatch".to_owned(),
                label: "Background-First Semantic Dispatch".to_owned(),
                description: "Prefer UIA/AX semantic invoke and value writes when supported by the target control.".to_owned(),
                control: SettingControlKind::Toggle { value: false },
            },
        ],
    }
}

/// Outcome returned for an idle-safe atomic upgrade request (`host.update_if_idle`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum UpgradeOutcome {
    /// Daemon is idle and latched for atomic binary swap.
    ReadyToSwap,
    /// Active tasks are still running; upgrade deferred until session drains.
    DeferredBusy {
        /// Number of currently running tasks preventing immediate swap.
        active_tasks: u32,
    },
    /// Upgrade request rejected (invalid staging path or already upgrading).
    Rejected {
        /// Human-readable rejection reason.
        reason: String,
    },
}

/// RPC requests initiated between `open-skydive` and a managing host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", content = "params")]
pub enum HostRpcRequest {
    /// Requests a fresh validity-checked Copilot token lease for the next `/responses` call.
    #[serde(rename = "host.get_auth")]
    GetAuth {
        /// Active session identifier.
        session_id: String,
    },
    /// Delegates a `Guardian` `confirm_required` prompt to the host's native approval UI.
    #[serde(rename = "host.request_approval")]
    RequestApproval {
        /// Unique Guardian check identifier.
        check_id: String,
        /// Active session identifier.
        session_id: String,
        /// Short description of the pending action.
        action_summary: String,
        /// Target application name, if known.
        #[serde(skip_serializing_if = "Option::is_none")]
        target_app: Option<String>,
        /// Target coordinate on screen, if applicable.
        #[serde(skip_serializing_if = "Option::is_none")]
        target_point: Option<Point>,
        /// Guardian policy explanation.
        explanation: String,
    },
    /// Fetches dynamic setting descriptors for host-side settings UI rendering.
    #[serde(rename = "host.get_settings_schema")]
    GetSettingsSchema,
    /// Applies validated setting key/value updates back to the native process.
    #[serde(rename = "host.update_settings")]
    UpdateSettings {
        /// Map of setting key -> updated JSON value.
        updates: serde_json::Map<String, serde_json::Value>,
    },
    /// Requests an idle-safe atomic daemon/overlay upgrade (`update-if-idle`).
    #[serde(rename = "host.update_if_idle")]
    UpdateIfIdle {
        /// Target version identifier being staged.
        target_version: String,
        /// Verified staging bundle/executable path.
        staging_path: String,
    },
}

/// Responses returned to `HostRpcRequest`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum HostRpcResponse {
    /// Auth lease response for `host.get_auth`.
    #[serde(rename = "auth")]
    Auth(HostAuthLease),
    /// Approval decision response for `host.request_approval`.
    #[serde(rename = "approval")]
    Approval {
        /// Matching Guardian check identifier.
        check_id: String,
        /// Whether the host user approved the action.
        approved: bool,
        /// Scope of the approval.
        scope: ApprovalScope,
    },
    /// Dynamic settings schema response for `host.get_settings_schema`.
    #[serde(rename = "settings_schema")]
    SettingsSchema(HostSettingsSchema),
    /// Confirmation of applied setting keys for `host.update_settings`.
    #[serde(rename = "settings_updated")]
    SettingsUpdated {
        /// Setting keys accepted and persisted.
        applied_keys: Vec<String>,
    },
    /// Outcome of an `host.update_if_idle` upgrade probe.
    #[serde(rename = "upgrade_status")]
    UpgradeStatus {
        /// Whether the daemon can swap immediately or must wait for active tasks.
        outcome: UpgradeOutcome,
    },
    /// RPC error response.
    #[serde(rename = "error")]
    Error {
        /// Machine-readable error code.
        code: String,
        /// Human-readable error message.
        message: String,
    },
}

/// One-way notifications exchanged over the Host RPC channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", content = "params")]
pub enum HostRpcNotification {
    /// Host -> `open-skydive`: immediately revokes a profile generation and aborts in-flight work.
    #[serde(rename = "host.revoke_generation")]
    RevokeGeneration {
        /// Revoked profile generation (all sessions with `<=` this generation must abort).
        profile_generation: u64,
        /// Reason for revocation (e.g. `profile_switch`, `sign_out`, `project_deleted`).
        reason: String,
    },
    /// `open-skydive` -> Host: bounded settled observation thumbnail (`<= 480x300`, max 2 fps).
    #[serde(rename = "host.activity_frame")]
    ActivityFrame {
        /// Active session identifier.
        session_id: String,
        /// Capture timestamp in milliseconds.
        capture_ntp_ms: u64,
        /// Thumbnail width (`<= 480`).
        width: u16,
        /// Thumbnail height (`<= 300`).
        height: u16,
        /// Base64-encoded WebP thumbnail for host `PiP` preview.
        webp_base64: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_auth_lease_debug_redacts_token() {
        let lease = HostAuthLease {
            bearer_token: "ghu_super_secret_token_12345".to_owned(),
            profile_generation: 7,
            expires_at_unix_ms: 1_900_000_000_000,
            endpoint: None,
        };
        let debug_str = format!("{lease:?}");
        assert!(!debug_str.contains("ghu_super_secret_token_12345"));
        assert!(debug_str.contains("[REDACTED]"));
    }
}
