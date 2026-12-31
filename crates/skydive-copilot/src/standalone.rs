//! Interactive standalone clients only. Host-delegated, MCP and server
//! sessions must not inherit the local desktop user's saved authorization.

use std::env::{self, VarError};
use std::sync::Arc;

use skydive_proto::HostAuthLease;

use crate::{AuthError, StaticTokenProvider, TokenProvider};

fn explicit_lease(
    token: Result<String, VarError>,
    endpoint: Result<String, VarError>,
) -> Result<Option<HostAuthLease>, AuthError> {
    let token = match token {
        Ok(token) if !token.trim().is_empty() => token,
        Err(VarError::NotPresent) if matches!(endpoint, Err(VarError::NotPresent)) => {
            return Ok(None);
        }
        Err(VarError::NotPresent) => {
            return Err(AuthError::AcquisitionFailed(
                "SKYDIVE_COPILOT_ENDPOINT requires an explicit SKYDIVE_COPILOT_TOKEN".into(),
            ));
        }
        _ => {
            return Err(AuthError::AcquisitionFailed(
                "Invalid SKYDIVE_COPILOT_TOKEN".into(),
            ));
        }
    };
    let endpoint = match endpoint {
        Ok(value) if !value.trim().is_empty() => Some(value),
        Err(VarError::NotPresent) => None,
        _ => {
            return Err(AuthError::AcquisitionFailed(
                "Invalid SKYDIVE_COPILOT_ENDPOINT".into(),
            ));
        }
    };
    Ok(Some(HostAuthLease {
        bearer_token: token,
        profile_generation: 1,
        expires_at_unix_ms: u64::MAX,
        endpoint,
    }))
}

/// Resolve credentials before starting capture or timing an evaluation.
pub async fn provider() -> Result<Arc<dyn TokenProvider>, AuthError> {
    if let Some(lease) = explicit_lease(
        env::var("SKYDIVE_COPILOT_TOKEN"),
        env::var("SKYDIVE_COPILOT_ENDPOINT"),
    )? {
        return Ok(Arc::new(StaticTokenProvider::from_lease(lease)));
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    return saved_provider().await;
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    Err(AuthError::NotSignedIn)
}

#[cfg(target_os = "macos")]
pub use native::check_keychain_access;
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub use native::{forget, has_login, remember, saved_provider};

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod native {
    use keyring::{Entry, Error};
    #[cfg(target_os = "macos")]
    use security_framework::os::macos::keychain::SecKeychain;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{Arc, AuthError, TokenProvider};
    use crate::{GitHubDeviceAuthClient, HostRpcTokenProvider};

    const SERVICE: &str = "dev.open-skydive.copilot";
    const ACCOUNT: &str = "github.com";

    fn unavailable() -> AuthError {
        #[cfg(target_os = "macos")]
        if matches!(SecKeychain::user_interaction_allowed(), Ok(false)) {
            return AuthError::AcquisitionFailed(
                "Saved login unavailable without Keychain interaction. Check that the login keychain is unlocked. For a new lab build, run `skydive-lab authorize-keychain` with the same executable.".into(),
            );
        }
        AuthError::AcquisitionFailed(
            "Cannot access the open-skydive login. Check the OS credential store and permissions."
                .into(),
        )
    }

    fn store_error(error: &Error) -> AuthError {
        match error {
            Error::NoEntry => AuthError::NotSignedIn,
            // Native errors may carry credential bytes. Never format them in logs.
            _ => unavailable(),
        }
    }

    async fn access<T: Send + 'static>(
        operation: impl FnOnce(Entry) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, AuthError> {
        tokio::task::spawn_blocking(move || {
            Entry::new(SERVICE, ACCOUNT)
                .and_then(operation)
                .map_err(|err| store_error(&err))
        })
        .await
        .map_err(|_| AuthError::AcquisitionFailed("Credential store worker failed".into()))?
    }

    /// Only probe metadata. Reading the password here would ask the user
    /// to authorize every newly built diagnostic executable.
    #[cfg(target_os = "macos")]
    pub async fn has_login() -> Result<bool, AuthError> {
        use security_framework::item::{ItemClass, ItemSearchOptions};
        use security_framework::os::macos::keychain::SecPreferencesDomain;
        use security_framework_sys::base::errSecItemNotFound;

        tokio::task::spawn_blocking(|| {
            let keychain = SecKeychain::default_for_domain(SecPreferencesDomain::User)
                .map_err(|_| unavailable())?;
            let result = ItemSearchOptions::new()
                .keychains(&[keychain])
                .class(ItemClass::generic_password())
                .service(SERVICE)
                .account(ACCOUNT)
                .load_attributes(true)
                .skip_authenticated_items(true)
                .search();
            match result {
                Ok(items) => Ok(!items.is_empty()),
                Err(err) if err.code() == errSecItemNotFound => Ok(false),
                Err(_) => Err(unavailable()),
            }
        })
        .await
        .map_err(|_| AuthError::AcquisitionFailed("Credential store worker failed".into()))?
    }

    /// Exercise the same Keychain permission as a live run without exporting
    /// the grant, requesting a lease, or starting device login.
    #[cfg(target_os = "macos")]
    pub async fn check_keychain_access() -> Result<(), AuthError> {
        access(|entry| entry.get_password().map(drop)).await
    }

    #[cfg(target_os = "windows")]
    pub async fn has_login() -> Result<bool, AuthError> {
        match access(|entry| entry.get_password().map(drop)).await {
            Ok(()) => Ok(true),
            Err(AuthError::NotSignedIn) => Ok(false),
            Err(err) => Err(err),
        }
    }

    /// Save only an approved device grant, never the short-lived API lease.
    pub async fn remember(oauth: String) -> Result<(), AuthError> {
        GitHubDeviceAuthClient::new()?
            .exchange_copilot_token(&oauth, 1)
            .await?;
        access(move |entry| entry.set_password(&oauth)).await
    }

    pub async fn forget() -> Result<(), AuthError> {
        access(|entry| entry.delete_credential()).await
    }

    /// Re-open the OS entry only for a lease refresh, not every model turn.
    pub async fn saved_provider() -> Result<Arc<dyn TokenProvider>, AuthError> {
        let auth = GitHubDeviceAuthClient::new()?;
        // A WebSocket is authenticated at connect time. A refreshed lease must
        // not continue using a socket opened under the previous authorization.
        let generation = AtomicU64::new(1);
        let provider = Arc::new(HostRpcTokenProvider::new(Arc::new(move || {
            let auth = auth.clone();
            let generation = generation.fetch_add(1, Ordering::Relaxed);
            Box::pin(async move {
                let oauth = access(|entry| entry.get_password()).await?;
                auth.exchange_copilot_token(&oauth, generation).await
            })
        })));
        provider.acquire_for_request().await?;
        Ok(provider)
    }

    #[test]
    fn only_an_absent_entry_allows_a_new_device_login() {
        assert!(matches!(
            store_error(&Error::NoEntry),
            AuthError::NotSignedIn
        ));
        let corrupt = Error::BadEncoding(b"sensitive input".to_vec());
        let err = store_error(&corrupt);
        assert!(matches!(err, AuthError::AcquisitionFailed(_)));
        assert!(!format!("{err:?}").contains("sensitive input"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_overrides_cannot_receive_a_saved_credential() {
        let custom = "http://127.0.0.1:1234".to_owned();
        assert!(explicit_lease(Err(VarError::NotPresent), Ok(custom.clone())).is_err());
        assert!(explicit_lease(Ok(" ".into()), Err(VarError::NotPresent)).is_err());
        let lease = explicit_lease(Ok("test".into()), Ok(custom.clone()))
            .unwrap()
            .unwrap();
        assert_eq!(lease.endpoint, Some(custom));
        assert_eq!(lease.bearer_token, "test");
        assert!(
            explicit_lease(Err(VarError::NotPresent), Err(VarError::NotPresent))
                .unwrap()
                .is_none()
        );
    }
}
