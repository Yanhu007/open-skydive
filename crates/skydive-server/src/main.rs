//! Standalone `skydive-server` binary exposing `/healthz` and `/v1/skylink` WebSocket multiplexing.

use std::net::SocketAddr;
use std::sync::Arc;

use skydive_copilot::{CopilotResponsesClient, StaticTokenProvider};
use skydive_proto::HostAuthLease;
use skydive_server::{CopilotTurnRunner, ScriptedTurnRunner, TurnRunner, build_router};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bind_addr = parse_bind_addr(std::env::args().skip(1));
    let runner: Arc<dyn TurnRunner> = if let Ok(token) = std::env::var("SKYDIVE_COPILOT_TOKEN") {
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

    let app = build_router(runner);
    let listener = tokio::net::TcpListener::bind(bind_addr).await?;
    tracing::info!(%bind_addr, "skydive-server listening on /v1/skylink");
    axum::serve(listener, app).await?;
    Ok(())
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
