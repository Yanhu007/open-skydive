//! GitHub OAuth Device Code standalone authentication, proactive Copilot token refresh,
//! and Host-delegated per-request [`TokenProvider`].

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::header::{ACCEPT, AUTHORIZATION, USER_AGENT};
use serde::{Deserialize, Serialize};
use skydive_proto::HostAuthLease;
use tokio::sync::Mutex;

use crate::auth::{
    AuthError, AuthFuture, CopilotAuthToken, DEFAULT_COPILOT_API_BASE, TokenProvider,
};

/// Refresh margin ahead of token expiration (60 seconds).
pub const TOKEN_REFRESH_LEAD_MS: u64 = 60_000;

/// Public OAuth application identifier shared by standalone device-login clients.
pub const DEFAULT_OAUTH_CLIENT_ID: &str = "Iv1.b507a08c87ecfe98";

/// Device Code prompt returned by GitHub OAuth `POST /login/device/code`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceCodePrompt {
    /// Opaque device verification code used for polling.
    pub device_code: String,
    /// Short human-readable code displayed to the user.
    pub user_code: String,
    /// Verification URL the user opens in their browser.
    pub verification_uri: String,
    /// Lifetime of `device_code` in seconds.
    pub expires_in: u64,
    /// Minimum polling interval in seconds.
    pub interval: u64,
}

/// Polling state returned by GitHub OAuth `POST /login/oauth/access_token`.
#[derive(Clone, PartialEq, Eq)]
pub enum DevicePollStatus {
    /// User has not completed authorization yet.
    AuthorizationPending,
    /// Server requested increasing the polling interval.
    SlowDown,
    /// Authorization succeeded with a GitHub OAuth token.
    Authorized(String),
}

impl fmt::Debug for DevicePollStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AuthorizationPending => write!(f, "AuthorizationPending"),
            Self::SlowDown => write!(f, "SlowDown"),
            Self::Authorized(_) => write!(f, "Authorized([REDACTED])"),
        }
    }
}

/// Client for standalone GitHub OAuth Device Code login and Copilot session token exchange.
#[derive(Debug, Clone)]
pub struct GitHubDeviceAuthClient {
    http: reqwest::Client,
    github_base: String,
    api_base: String,
}

impl GitHubDeviceAuthClient {
    /// Creates a client targeting `https://github.com` and `https://api.github.com`.
    pub fn new() -> Result<Self, AuthError> {
        Self::with_bases("https://github.com", "https://api.github.com")
    }

    /// Creates a client with custom base URLs (for enterprise endpoints or tests).
    pub fn with_bases(
        github_base: impl Into<String>,
        api_base: impl Into<String>,
    ) -> Result<Self, AuthError> {
        let http = reqwest::Client::builder()
            .build()
            .map_err(|e| AuthError::AcquisitionFailed(e.to_string()))?;
        Ok(Self {
            http,
            github_base: github_base.into(),
            api_base: api_base.into(),
        })
    }

    /// Initiates GitHub OAuth Device Code flow.
    pub async fn request_device_code(
        &self,
        client_id: &str,
    ) -> Result<DeviceCodePrompt, AuthError> {
        let url = format!(
            "{}/login/device/code",
            self.github_base.trim_end_matches('/')
        );
        let resp = self
            .http
            .post(&url)
            .header(ACCEPT, "application/json")
            .header(USER_AGENT, "open-skydive")
            .form(&[("client_id", client_id), ("scope", "read:user")])
            .send()
            .await
            .map_err(|e| AuthError::AcquisitionFailed(e.to_string()))?;

        if !resp.status().is_success() {
            return Err(AuthError::AcquisitionFailed(format!(
                "device code request returned HTTP {}",
                resp.status().as_u16()
            )));
        }
        resp.json::<DeviceCodePrompt>()
            .await
            .map_err(|e| AuthError::AcquisitionFailed(e.to_string()))
    }

    /// Performs one poll against `POST /login/oauth/access_token`.
    pub async fn poll_oauth_token(
        &self,
        client_id: &str,
        device_code: &str,
    ) -> Result<DevicePollStatus, AuthError> {
        let url = format!(
            "{}/login/oauth/access_token",
            self.github_base.trim_end_matches('/')
        );
        let resp = self
            .http
            .post(&url)
            .header(ACCEPT, "application/json")
            .header(USER_AGENT, "open-skydive")
            .form(&[
                ("client_id", client_id),
                ("device_code", device_code),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ])
            .send()
            .await
            .map_err(|e| AuthError::AcquisitionFailed(e.to_string()))?;

        let body: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| AuthError::AcquisitionFailed(e.to_string()))?;

        if let Some(tok) = body.get("access_token").and_then(serde_json::Value::as_str) {
            return Ok(DevicePollStatus::Authorized(tok.to_owned()));
        }
        match body.get("error").and_then(serde_json::Value::as_str) {
            Some("authorization_pending") => Ok(DevicePollStatus::AuthorizationPending),
            Some("slow_down") => Ok(DevicePollStatus::SlowDown),
            Some(other) => Err(AuthError::AcquisitionFailed(format!(
                "OAuth device poll error: {other}"
            ))),
            None => Err(AuthError::AcquisitionFailed(
                "unexpected OAuth device poll response".to_owned(),
            )),
        }
    }

    /// Exchanges a GitHub OAuth token for a short-lived Copilot session token lease.
    pub async fn exchange_copilot_token(
        &self,
        github_oauth_token: &str,
        profile_generation: u64,
    ) -> Result<HostAuthLease, AuthError> {
        let url = format!(
            "{}/copilot_internal/v2/token",
            self.api_base.trim_end_matches('/')
        );
        let resp = self
            .http
            .get(&url)
            .timeout(std::time::Duration::from_secs(30))
            .header(ACCEPT, "application/json")
            .header(USER_AGENT, "open-skydive")
            .header(AUTHORIZATION, format!("token {github_oauth_token}"))
            .send()
            .await
            .map_err(|e| AuthError::AcquisitionFailed(e.to_string()))?;

        if !resp.status().is_success() {
            return Err(AuthError::AcquisitionFailed(format!(
                "Copilot token exchange returned HTTP {}",
                resp.status().as_u16()
            )));
        }

        let body: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| AuthError::AcquisitionFailed(e.to_string()))?;

        let token = body
            .get("token")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                AuthError::AcquisitionFailed(
                    "missing `token` in Copilot exchange response".to_owned(),
                )
            })?
            .to_owned();
        let expires_at_sec = body
            .get("expires_at")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let expires_at_unix_ms = expires_at_sec.saturating_mul(1_000);
        if expires_at_unix_ms <= current_unix_ms() {
            return Err(AuthError::Expired);
        }
        let endpoint = body
            .get("endpoints")
            .and_then(|e| e.get("api"))
            .and_then(serde_json::Value::as_str)
            .map(ToOwned::to_owned)
            .or_else(|| Some(DEFAULT_COPILOT_API_BASE.to_owned()));

        Ok(HostAuthLease {
            bearer_token: token,
            profile_generation,
            expires_at_unix_ms,
            endpoint,
        })
    }
}

/// Async callback signature for Host-delegated per-request auth (`host.get_auth`).
pub type HostLeaseFetcher = Arc<
    dyn Fn() -> Pin<Box<dyn Future<Output = Result<HostAuthLease, AuthError>> + Send>>
        + Send
        + Sync,
>;

/// Per-request [`TokenProvider`] backed by a Host RPC callback.
///
/// Caches the short-lived lease strictly in memory, refreshes proactively `60 s` before expiry,
/// and honors `revoke_generation` immediately.
pub struct HostRpcTokenProvider {
    fetcher: HostLeaseFetcher,
    cached: Mutex<Option<HostAuthLease>>,
    revoked_through: AtomicU64,
}

impl fmt::Debug for HostRpcTokenProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostRpcTokenProvider")
            .field(
                "revoked_through",
                &self.revoked_through.load(Ordering::Relaxed),
            )
            .finish_non_exhaustive()
    }
}

impl HostRpcTokenProvider {
    /// Creates a new Host-delegated token provider using `fetcher`.
    pub fn new(fetcher: HostLeaseFetcher) -> Self {
        Self {
            fetcher,
            cached: Mutex::new(None),
            revoked_through: AtomicU64::new(0),
        }
    }
}

impl TokenProvider for HostRpcTokenProvider {
    fn acquire_for_request(&self) -> AuthFuture<'_> {
        Box::pin(async move {
            // A prewarm and an inference can arrive together at expiry. Only
            // one of them should reopen the credential store or call the host.
            let mut cached = self.cached.lock().await;
            let now_ms = current_unix_ms();
            let revoked = self.revoked_through.load(Ordering::Acquire);

            if let Some(lease) = cached.as_ref()
                && (revoked == 0 || lease.profile_generation > revoked)
                && lease.expires_at_unix_ms > now_ms.saturating_add(TOKEN_REFRESH_LEAD_MS)
            {
                return Ok(CopilotAuthToken::new(
                    lease.bearer_token.clone(),
                    lease.profile_generation,
                    lease.endpoint.clone(),
                ));
            }

            let fresh = (self.fetcher)().await?;
            let revoked_after = self.revoked_through.load(Ordering::Acquire);
            if revoked_after > 0 && fresh.profile_generation <= revoked_after {
                return Err(AuthError::Revoked(revoked_after));
            }
            if fresh.expires_at_unix_ms <= current_unix_ms() {
                return Err(AuthError::Expired);
            }

            let token = CopilotAuthToken::new(
                fresh.bearer_token.clone(),
                fresh.profile_generation,
                fresh.endpoint.clone(),
            );
            *cached = Some(fresh);
            Ok(token)
        })
    }

    fn revoke_generation(&self, generation: u64) {
        self.revoked_through.fetch_max(generation, Ordering::AcqRel);
        if let Ok(mut guard) = self.cached.try_lock() {
            *guard = None;
        }
    }
}

fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
