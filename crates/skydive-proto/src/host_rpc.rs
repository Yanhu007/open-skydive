//! Bidirectional Host RPC schemas for deep integration with hosts such as PM Studio.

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

/// RPC requests initiated by `open-skydive` toward a managing host (e.g., PM Studio).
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
}

/// Responses returned by the host to `HostRpcRequest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
