//! Standalone `skydive-mcp` binary speaking MCP JSON-RPC 2.0 over `stdio`,
//! wired directly to an embedded local Sidecar `SessionActor`, OS capture/accessibility,
//! magic-tagged `InputInjector`, and `< 5 ms` physical input yield monitor.

use std::io::{self, BufRead as _, Write as _};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use skydive_copilot::{CopilotResponsesClient, StaticTokenProvider};
use skydive_mcp::{JsonRpcRequest, McpDispatcher, SidecarMcpBackend};
use skydive_platform::{
    AccessibilityProvider, CoordinateMapper, InputInjector, ScreenCaptureProvider,
    SyntheticEventTag,
};
use skydive_proto::HostAuthLease;
use skydive_server::{CopilotTurnRunner, ScriptedTurnRunner, TurnRunner};

fn write_rpc(out: &Mutex<io::Stdout>, message: &impl serde::Serialize) -> io::Result<()> {
    let line = serde_json::to_string(message)?;
    let mut out = out
        .lock()
        .map_err(|_| io::Error::other("MCP output lock poisoned"))?;
    writeln!(out, "{line}")?;
    out.flush()
}

fn join_task(task: std::thread::JoinHandle<io::Result<()>>) -> io::Result<()> {
    task.join()
        .map_err(|_| io::Error::other("MCP task worker failed"))?
}

#[allow(clippy::too_many_lines)]
fn main() -> io::Result<()> {
    let dry_run = std::env::args().any(|a| a == "--dry-run");
    let connect_or_spawn = std::env::args().any(|a| a == "--connect-or-spawn-daemon");
    if connect_or_spawn {
        ensure_local_daemon_running("127.0.0.1:19420");
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    let mut token_provider: Option<Arc<StaticTokenProvider>> = None;
    let runner: Arc<dyn TurnRunner> = if let Ok(token) = std::env::var("SKYDIVE_COPILOT_TOKEN") {
        let provider = Arc::new(StaticTokenProvider::from_lease(HostAuthLease {
            bearer_token: token,
            profile_generation: 1,
            expires_at_unix_ms: u64::MAX,
            endpoint: std::env::var("SKYDIVE_COPILOT_ENDPOINT").ok(),
        }));
        token_provider = Some(Arc::clone(&provider));
        match CopilotResponsesClient::new(provider) {
            Ok(client) => {
                let _keepalive = {
                    let _enter = rt.enter();
                    client.spawn_ws_keepalive()
                };
                Arc::new(CopilotTurnRunner::new(client))
            }
            Err(_) => Arc::new(ScriptedTurnRunner::default()),
        }
    } else {
        Arc::new(ScriptedTurnRunner::default())
    };

    let tag = SyntheticEventTag::for_current_process();
    let (capture, accessibility, injector, mapper) = build_native_providers(tag, dry_run);
    let mut backend = SidecarMcpBackend::spawn(
        rt.handle().clone(),
        "mcp-sidecar-1",
        runner,
        capture,
        accessibility,
    );
    if let (Some(inj), Some(map)) = (injector, mapper) {
        backend = backend.with_live_executor(inj, map);
    }

    let stdout = Arc::new(Mutex::new(io::stdout()));
    let stdout_for_pip = Arc::clone(&stdout);
    backend = backend.with_activity_frame_sink(Arc::new(move |notif| {
        if let Ok(line) = serde_json::to_string(&notif)
            && let Ok(mut out) = stdout_for_pip.lock()
        {
            let _ = writeln!(out, "{line}");
            let _ = out.flush();
        }
    }));

    let _yield_monitor = start_yield_monitor(
        tag,
        backend.human_interrupt_flag(),
        backend.task_controls(),
        dry_run,
    );
    let dispatcher = Arc::new(McpDispatcher::new(backend));
    let settings_store = skydive_mcp::HostSettingsStore::new();
    let upgrade_gate = Arc::new(skydive_mcp::IdleUpgradeGate::new());
    let mut task: Option<std::thread::JoinHandle<io::Result<()>>> = None;

    let stdin = io::stdin();

    for line in stdin.lock().lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<JsonRpcRequest>(trimmed) else {
            continue;
        };
        if task
            .as_ref()
            .is_some_and(std::thread::JoinHandle::is_finished)
            && let Some(done) = task.take()
        {
            join_task(done)?;
        }
        if req.method == "host/update_auth" {
            if let Some(provider) = &token_provider
                && let Some(token) = req.params.get("bearer_token").and_then(|v| v.as_str())
            {
                let endpoint = req
                    .params
                    .get("endpoint")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
                let generation = req
                    .params
                    .get("profile_generation")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(1);
                provider.update_lease(HostAuthLease {
                    bearer_token: token.to_owned(),
                    profile_generation: generation,
                    expires_at_unix_ms: u64::MAX,
                    endpoint,
                });
            }
            if let Some(id) = req.id {
                let ack = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "ok": true }
                });
                if let Ok(out_line) = serde_json::to_string(&ack)
                    && let Ok(mut out) = stdout.lock()
                {
                    writeln!(out, "{out_line}")?;
                    out.flush()?;
                }
            }
            continue;
        }
        if req.method == "host/get_settings_schema" {
            if let Some(id) = req.id {
                let resp = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": settings_store.schema(),
                });
                if let Ok(out_line) = serde_json::to_string(&resp)
                    && let Ok(mut out) = stdout.lock()
                {
                    writeln!(out, "{out_line}")?;
                    out.flush()?;
                }
            }
            continue;
        }
        if req.method == "host/update_settings" {
            let outcome = req.params.as_object().map_or_else(
                || Err("params must be a JSON object".to_owned()),
                |map| settings_store.apply_updates(map),
            );
            if let Some(id) = req.id {
                let resp = match outcome {
                    Ok(applied_keys) => serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "applied_keys": applied_keys },
                    }),
                    Err(msg) => serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32602, "message": msg },
                    }),
                };
                if let Ok(out_line) = serde_json::to_string(&resp)
                    && let Ok(mut out) = stdout.lock()
                {
                    writeln!(out, "{out_line}")?;
                    out.flush()?;
                }
            }
            continue;
        }
        if req.method == "host/update_if_idle" {
            let target_version = req
                .params
                .get("target_version")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let staging_path = req
                .params
                .get("staging_path")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let outcome = upgrade_gate.try_begin_upgrade(target_version, staging_path);
            let should_exit = outcome == skydive_proto::UpgradeOutcome::ReadyToSwap;
            if let Some(id) = req.id {
                let resp = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": outcome,
                });
                if let Ok(out_line) = serde_json::to_string(&resp)
                    && let Ok(mut out) = stdout.lock()
                {
                    writeln!(out, "{out_line}")?;
                    out.flush()?;
                }
            }
            if should_exit {
                break;
            }
            continue;
        }
        if !upgrade_gate.enter_task() {
            if let Some(id) = req.id {
                let resp = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32001, "message": "daemon upgrading" },
                });
                if let Ok(out_line) = serde_json::to_string(&resp)
                    && let Ok(mut out) = stdout.lock()
                {
                    writeln!(out, "{out_line}")?;
                    out.flush()?;
                }
            }
            continue;
        }
        if req.is_computer_task() {
            if task.is_some() {
                upgrade_gate.leave_task();
                write_rpc(
                    &stdout,
                    &serde_json::json!({
                        "jsonrpc": "2.0", "id": req.id,
                        "error": { "code": -32001, "message": "another desktop task is already running" }
                    }),
                )?;
                continue;
            }
            let dispatcher = dispatcher.clone();
            let output = stdout.clone();
            let gate = upgrade_gate.clone();
            task = Some(
                std::thread::Builder::new()
                    .name("mcp-task".into())
                    .spawn(move || {
                        let response = dispatcher.handle_with_progress(req, &|notification| {
                            if let Err(err) = write_rpc(&output, &notification) {
                                eprintln!("MCP task notification failed: {err}");
                            }
                        });
                        gate.leave_task();
                        if let Some(response) = response {
                            write_rpc(&output, &response)?;
                        }
                        Ok(())
                    })?,
            );
            continue;
        }
        let maybe_resp = dispatcher.handle(req);
        upgrade_gate.leave_task();
        if let Some(resp) = maybe_resp {
            let out_line = serde_json::to_string(&resp)?;
            if let Ok(mut out) = stdout.lock() {
                writeln!(out, "{out_line}")?;
                out.flush()?;
            }
        }
    }
    if let Some(done) = task {
        join_task(done)?;
    }
    Ok(())
}

type NativeProviders = (
    Option<Arc<dyn ScreenCaptureProvider>>,
    Option<Arc<dyn AccessibilityProvider>>,
    Option<Arc<dyn InputInjector>>,
    Option<CoordinateMapper>,
);

#[cfg(target_os = "windows")]
fn build_native_providers(tag: SyntheticEventTag, dry_run: bool) -> NativeProviders {
    use skydive_platform::DisplayTopologyProvider as _;

    skydive_platform::windows::enable_per_monitor_dpi_v2();
    let raw_capture: Arc<dyn ScreenCaptureProvider> =
        Arc::new(skydive_platform::windows_dxgi::DxgiD3d11Capture::new());
    let capture: Arc<dyn ScreenCaptureProvider> =
        match skydive_platform::PersistentCaptureRing::start(Arc::clone(&raw_capture), 0, 30) {
            Ok(ring) => Arc::new(ring),
            Err(_) => raw_capture,
        };
    let a11y: Arc<dyn AccessibilityProvider> =
        Arc::new(skydive_platform::windows_accessibility::Win32AccessibilityProvider::new());
    if dry_run {
        return (Some(capture), Some(a11y), None, None);
    }
    let displays = skydive_platform::windows_capture::Win32DisplayTopology::new()
        .displays()
        .unwrap_or_default();
    let mapper = CoordinateMapper::new(displays);
    let injector: Arc<dyn InputInjector> =
        Arc::new(skydive_platform::windows::Win32InputInjector::new(tag));
    (Some(capture), Some(a11y), Some(injector), Some(mapper))
}

#[cfg(target_os = "macos")]
fn build_native_providers(tag: SyntheticEventTag, dry_run: bool) -> NativeProviders {
    use skydive_platform::DisplayTopologyProvider as _;

    let raw_capture: Arc<dyn ScreenCaptureProvider> =
        Arc::new(skydive_platform::macos_capture::MacOsDesktopCapture::new());
    let capture: Arc<dyn ScreenCaptureProvider> =
        match skydive_platform::PersistentCaptureRing::start(Arc::clone(&raw_capture), 0, 30) {
            Ok(ring) => Arc::new(ring),
            Err(_) => raw_capture,
        };
    let a11y: Arc<dyn AccessibilityProvider> =
        Arc::new(skydive_platform::macos_accessibility::MacOsAccessibilityProvider::new());
    if dry_run {
        return (Some(capture), Some(a11y), None, None);
    }
    let displays = skydive_platform::macos_capture::MacOsDisplayTopology::new()
        .displays()
        .unwrap_or_default();
    let mapper = CoordinateMapper::new(displays);
    let injector: Arc<dyn InputInjector> =
        Arc::new(skydive_platform::macos::MacOsInputInjector::new(tag));
    (Some(capture), Some(a11y), Some(injector), Some(mapper))
}

fn ensure_local_daemon_running(addr: &str) {
    use std::net::TcpStream;
    use std::time::{Duration, Instant};

    let Ok(sock_addr) = addr.parse() else {
        return;
    };
    if TcpStream::connect_timeout(&sock_addr, Duration::from_millis(120)).is_ok() {
        return;
    }
    let exe_name = if cfg!(target_os = "windows") {
        "skydive-server.exe"
    } else {
        "skydive-server"
    };
    let candidate = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(exe_name)));
    let bin = candidate
        .filter(|p| p.exists())
        .unwrap_or_else(|| std::path::PathBuf::from(exe_name));

    let _ = std::process::Command::new(bin)
        .env("SKYDIVE_BIND", addr)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();

    let deadline = Instant::now() + Duration::from_millis(1_500);
    while Instant::now() < deadline {
        if TcpStream::connect_timeout(&sock_addr, Duration::from_millis(100)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(60));
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn build_native_providers(_tag: SyntheticEventTag, _dry_run: bool) -> NativeProviders {
    (None, None, None, None)
}

#[cfg(target_os = "windows")]
fn start_yield_monitor(
    tag: SyntheticEventTag,
    flag: Arc<std::sync::atomic::AtomicBool>,
    controls: skydive_transport::TaskControls,
    dry_run: bool,
) -> Option<skydive_platform::windows_hook::Win32PhysicalInputMonitor> {
    if dry_run {
        return None;
    }
    skydive_platform::windows_hook::Win32PhysicalInputMonitor::start(tag, move |action| {
        interrupt_task(action, &flag, &controls);
    })
    .ok()
}

#[cfg(target_os = "macos")]
fn start_yield_monitor(
    tag: SyntheticEventTag,
    flag: Arc<std::sync::atomic::AtomicBool>,
    controls: skydive_transport::TaskControls,
    dry_run: bool,
) -> Option<skydive_platform::macos_hook::MacOsPhysicalInputMonitor> {
    if dry_run {
        return None;
    }
    skydive_platform::macos_hook::MacOsPhysicalInputMonitor::start(tag, move |action| {
        interrupt_task(action, &flag, &controls);
    })
    .ok()
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn interrupt_task(
    action: skydive_platform::YieldAction,
    flag: &std::sync::atomic::AtomicBool,
    controls: &skydive_transport::TaskControls,
) {
    if action != skydive_platform::YieldAction::IgnoreSynthetic
        && !flag.swap(true, Ordering::AcqRel)
        && let Some(id) = controls.active_id()
        && let Err(err) = controls.send(&id, skydive_proto::ClientEvent::SessionStop)
    {
        tracing::warn!(%err, "MCP physical interruption was not delivered");
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn start_yield_monitor(
    _tag: SyntheticEventTag,
    _flag: Arc<std::sync::atomic::AtomicBool>,
    _controls: skydive_transport::TaskControls,
    _dry_run: bool,
) -> Option<()> {
    None
}
