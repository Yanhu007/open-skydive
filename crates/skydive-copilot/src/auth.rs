//! Request-scoped GitHub Copilot authentication providers with strict credential hygiene.
//!
//! Raw bearer tokens are never logged or written to plaintext files.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use skydive_proto::HostAuthLease;
use thiserror::Error;

/// Default GitHub Copilot API base URL.
pub const DEFAULT_COPILOT_API_BASE: &str = "https://api.githubcopilot.com";

/// Default model identifier (`gpt-6.1-terra`, purpose-built for visual grounding and Computer Use).
pub const DEFAULT_COPILOT_MODEL: &str = "gpt-6.1-terra";

/// Authentication errors returned by [`TokenProvider`] implementations.
#[derive(Debug, Error)]
pub enum AuthError {
    /// No explicit token or saved standalone login is available.
    #[error("Sign in with `skydive-cli login` on macOS or Windows, or set SKYDIVE_COPILOT_TOKEN")]
    NotSignedIn,
    /// Host revoked the active profile generation.
    #[error("Copilot credentials revoked at profile generation {0}")]
    Revoked(u64),
    /// Token has expired and could not be refreshed.
    #[error("Copilot token expired")]
    Expired,
    /// Upstream OAuth or Host RPC credential acquisition failed.
    #[error("failed to acquire Copilot token: {0}")]
    AcquisitionFailed(String),
}

/// Request-scoped Copilot bearer token with redacted `Debug` output.
#[derive(Clone)]
pub struct CopilotAuthToken {
    bearer_token: String,
    profile_generation: u64,
    endpoint: String,
}

impl CopilotAuthToken {
    /// Creates a new request-scoped token.
    pub fn new(
        bearer_token: impl Into<String>,
        profile_generation: u64,
        endpoint: Option<String>,
    ) -> Self {
        Self {
            bearer_token: bearer_token.into(),
            profile_generation,
            endpoint: endpoint.unwrap_or_else(|| DEFAULT_COPILOT_API_BASE.to_owned()),
        }
    }

    /// Returns the raw bearer token strictly for setting the HTTP `Authorization` header.
    pub fn bearer_secret(&self) -> &str {
        &self.bearer_token
    }

    /// Returns the host profile generation associated with this token.
    pub const fn profile_generation(&self) -> u64 {
        self.profile_generation
    }

    /// Returns the Copilot API base URL.
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }
}

impl fmt::Debug for CopilotAuthToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CopilotAuthToken")
            .field("bearer_token", &"[REDACTED]")
            .field("profile_generation", &self.profile_generation)
            .field("endpoint", &self.endpoint)
            .finish()
    }
}

/// Boxed future type for async [`TokenProvider::acquire_for_request`].
pub type AuthFuture<'a> =
    Pin<Box<dyn Future<Output = Result<CopilotAuthToken, AuthError>> + Send + 'a>>;

/// Provides validity-checked per-request GitHub Copilot credentials.
pub trait TokenProvider: Send + Sync + fmt::Debug {
    /// Acquires a fresh bearer token for a single `/responses` request.
    fn acquire_for_request(&self) -> AuthFuture<'_>;

    /// Immediately revokes all credentials at or below `generation`.
    fn revoke_generation(&self, generation: u64);
}

/// In-memory static token provider (useful for standalone mode and tests).
#[derive(Clone)]
pub struct StaticTokenProvider {
    token: Arc<std::sync::RwLock<CopilotAuthToken>>,
    revoked_through: Arc<AtomicU64>,
}

impl fmt::Debug for StaticTokenProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let token = self
            .token
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        f.debug_struct("StaticTokenProvider")
            .field("token", &token)
            .field(
                "revoked_through",
                &self.revoked_through.load(Ordering::Relaxed),
            )
            .finish()
    }
}

impl StaticTokenProvider {
    /// Creates a provider from a `HostAuthLease`.
    pub fn from_lease(lease: HostAuthLease) -> Self {
        Self {
            token: Arc::new(std::sync::RwLock::new(CopilotAuthToken::new(
                lease.bearer_token,
                lease.profile_generation,
                lease.endpoint,
            ))),
            revoked_through: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Replaces the in-memory bearer token lease for subsequent `/responses` requests.
    pub fn update_lease(&self, lease: HostAuthLease) {
        let mut guard = self
            .token
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard =
            CopilotAuthToken::new(lease.bearer_token, lease.profile_generation, lease.endpoint);
    }
}

impl TokenProvider for StaticTokenProvider {
    fn acquire_for_request(&self) -> AuthFuture<'_> {
        let revoked = self.revoked_through.load(Ordering::Acquire);
        let token = self
            .token
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        Box::pin(async move {
            if token.profile_generation() <= revoked && revoked > 0 {
                return Err(AuthError::Revoked(revoked));
            }
            Ok(token)
        })
    }

    fn revoke_generation(&self, generation: u64) {
        self.revoked_through.fetch_max(generation, Ordering::AcqRel);
    }
}
