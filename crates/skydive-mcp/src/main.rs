//! Standalone `skydive-mcp` binary speaking MCP JSON-RPC 2.0 over `stdio`,
//! wired directly to an embedded local Sidecar `SessionActor` and OS capture/accessibility backend.

use std::io::{self, BufRead as _, Write as _};
use std::sync::Arc;

use skydive_copilot::{CopilotResponsesClient, StaticTokenProvider};
use skydive_mcp::{JsonRpcRequest, McpDispatcher, SidecarMcpBackend};
use skydive_platform::{AccessibilityProvider, ScreenCaptureProvider};
use skydive_proto::HostAuthLease;
use skydive_server::{CopilotTurnRunner, ScriptedTurnRunner, TurnRunner};

fn main() -> io::Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    let runner: Arc<dyn TurnRunner> = if let Ok(token) = std::env::var("SKYDIVE_COPILOT_TOKEN") {
        let provider = Arc::new(StaticTokenProvider::from_lease(HostAuthLease {
            bearer_token: token,
            profile_generation: 1,
            expires_at_unix_ms: u64::MAX,
            endpoint: std::env::var("SKYDIVE_COPILOT_ENDPOINT").ok(),
        }));
        match CopilotResponsesClient::new(provider) {
            Ok(client) => Arc::new(CopilotTurnRunner::new(client)),
            Err(_) => Arc::new(ScriptedTurnRunner::default()),
        }
    } else {
        Arc::new(ScriptedTurnRunner::default())
    };

    let (capture, accessibility) = build_native_providers();
    let backend = SidecarMcpBackend::spawn(
        rt.handle().clone(),
        "mcp-sidecar-1",
        runner,
        capture,
        accessibility,
    );
    let dispatcher = McpDispatcher::new(backend);

    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();

    for line in stdin.lock().lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<JsonRpcRequest>(trimmed) else {
            continue;
        };
        if let Some(resp) = dispatcher.handle(req) {
            let out = serde_json::to_string(&resp)?;
            writeln!(stdout, "{out}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

type NativeProviders = (
    Option<Arc<dyn ScreenCaptureProvider>>,
    Option<Arc<dyn AccessibilityProvider>>,
);

#[cfg(target_os = "windows")]
fn build_native_providers() -> NativeProviders {
    (
        Some(Arc::new(
            skydive_platform::windows_capture::Win32DesktopCapture::new(),
        )),
        Some(Arc::new(
            skydive_platform::windows_accessibility::Win32AccessibilityProvider::new(),
        )),
    )
}

#[cfg(not(target_os = "windows"))]
fn build_native_providers() -> NativeProviders {
    (None, None)
}
