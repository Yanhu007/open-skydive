//! Standalone `skydive-server` binary exposing `/healthz` and `/v1/skylink` WebSocket multiplexing.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use skydive_copilot::{
    CopilotResponsesClient, DEFAULT_COPILOT_MODEL, DevicePollStatus, GitHubDeviceAuthClient,
    HostRpcTokenProvider, StaticTokenProvider, TokenProvider, device_auth::DEFAULT_OAUTH_CLIENT_ID,
};
use skydive_proto::{HostAuthLease, ReasoningEffort};
use skydive_server::{
    CopilotTurnRunner, ScriptedTurnRunner, TurnPolicy, TurnRunner, build_router_with_policy,
};

#[cfg(unix)]
mod eval_pool;

fn valid_model(model: &str) -> bool {
    (1..=128).contains(&model.len())
        && model
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

fn setting(name: &str) -> Result<Option<String>, String> {
    match std::env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(format!("Invalid encoding for {name}")),
    }
}

fn effort(name: &str) -> Result<ReasoningEffort, String> {
    match setting(name)?.as_deref() {
        None | Some("low") => Ok(ReasoningEffort::Low),
        Some("medium") => Ok(ReasoningEffort::Medium),
        Some("high") => Ok(ReasoningEffort::High),
        Some(_) => Err(format!("{name} must be low, medium or high")),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().skip(1).any(|arg| arg == "--eval-pool") {
        #[cfg(unix)]
        {
            if std::env::args()
                .skip(1)
                .ne(["--device-login", "--eval-pool"])
            {
                return Err("use --device-login --eval-pool without a TCP binding".into());
            }
            return eval_pool::run().await;
        }
        #[cfg(not(unix))]
        return Err("the evaluation pool requires private Unix sockets".into());
    }
    let bind_addr = parse_bind_addr(std::env::args().skip(1));
    let model = setting("SKYDIVE_MODEL")?.unwrap_or_else(|| DEFAULT_COPILOT_MODEL.to_owned());
    if !valid_model(&model) {
        return Err("SKYDIVE_MODEL must be a bare model identifier".into());
    }
    let policy = TurnPolicy {
        actor_effort: effort("SKYDIVE_ACTOR_EFFORT")?,
        review_effort: effort("SKYDIVE_REVIEW_EFFORT")?,
        check_window: setting("SKYDIVE_CHECK_WINDOW")?
            .map(|s| {
                s.parse()
                    .map_err(|_| "SKYDIVE_CHECK_WINDOW must be a positive step count")
            })
            .transpose()?,
    };
    let runner: Arc<dyn TurnRunner> = if std::env::args().skip(1).any(|arg| arg == "--device-login")
    {
        if !bind_addr.ip().is_loopback() {
            return Err("device login requires a loopback bind address".into());
        }
        let provider = device_login().await?;
        // Do not report readiness until the first live lease is available.
        provider.acquire_for_request().await?;
        Arc::new(CopilotTurnRunner::new(CopilotResponsesClient::new(
            provider,
        )?))
    } else if let Ok(token) = std::env::var("SKYDIVE_COPILOT_TOKEN") {
        let provider = Arc::new(StaticTokenProvider::from_lease(HostAuthLease {
            bearer_token: token,
            profile_generation: 1,
            expires_at_unix_ms: u64::MAX,
            endpoint: std::env::var("SKYDIVE_COPILOT_ENDPOINT").ok(),
        }));
        let client = CopilotResponsesClient::new(provider)?;
        let _keepalive = client.spawn_ws_keepalive();
        Arc::new(CopilotTurnRunner::new(client))
    } else {
        Arc::new(ScriptedTurnRunner::default())
    };

    let app = build_router_with_policy(runner, model, policy);
    let listener = tokio::net::TcpListener::bind(bind_addr).await?;
    tracing::info!(%bind_addr, "skydive-server listening on /v1/skylink");
    axum::serve(listener, app).await?;
    Ok(())
}

async fn device_login() -> Result<Arc<dyn TokenProvider>, Box<dyn std::error::Error>> {
    let auth = GitHubDeviceAuthClient::new()?;
    let prompt = auth.request_device_code(DEFAULT_OAUTH_CLIENT_ID).await?;
    println!(
        "Open {} and enter code: {}",
        prompt.verification_uri, prompt.user_code
    );
    let token = tokio::time::timeout(Duration::from_secs(prompt.expires_in), async {
        let mut interval = prompt.interval.max(5);
        loop {
            tokio::time::sleep(Duration::from_secs(interval)).await;
            match auth
                .poll_oauth_token(DEFAULT_OAUTH_CLIENT_ID, &prompt.device_code)
                .await?
            {
                DevicePollStatus::AuthorizationPending => {}
                DevicePollStatus::SlowDown => interval = interval.saturating_add(5),
                DevicePollStatus::Authorized(token) => {
                    break Ok::<_, skydive_copilot::AuthError>(Arc::new(token));
                }
            }
        }
    })
    .await??;
    Ok(Arc::new(HostRpcTokenProvider::new(Arc::new(move || {
        let auth = auth.clone();
        let token = Arc::clone(&token);
        Box::pin(async move { auth.exchange_copilot_token(&token, 1).await })
    }))))
}

fn parse_bind_addr(mut args: impl Iterator<Item = String>) -> SocketAddr {
    let mut addr_str = "127.0.0.1:19420".to_owned();
    while let Some(arg) = args.next() {
        if arg == "--bind"
            && let Some(val) = args.next()
        {
            addr_str = val;
        }
    }
    addr_str
        .parse()
        .unwrap_or_else(|_| SocketAddr::from(([127, 0, 0, 1], 19420)))
}
