//! One-command CLI for live testing `open-skydive`:
//! - `skydive-cli login [--client-id <id>]` (GitHub OAuth Device Code -> Copilot session token)
//! - `skydive-cli inspect` (live multi-DPI topology + desktop WebP capture + frontmost inspect)
//! - `skydive-cli run "<goal>" [--dry-run] [--max-steps 30]` (live multi-step desktop execution)

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use skydive_copilot::{
    CopilotResponsesClient, DevicePollStatus, GitHubDeviceAuthClient, StaticTokenProvider,
};
use skydive_mcp::{ComputerTaskArgs, McpBackend as _, SidecarMcpBackend};
use skydive_platform::{
    AccessibilityProvider, CoordinateMapper, InputInjector, ScreenCaptureProvider,
    SettlementDetector, SyntheticEventTag, build_screen_frame_payload,
};
use skydive_proto::{CursorSpeed, ExecutionMode, HostAuthLease};
use skydive_server::{CopilotTurnRunner, ScriptedTurnRunner, TurnRunner};

const DEFAULT_OAUTH_CLIENT_ID: &str = "Iv1.b507a08c87ecfe98";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        print_usage();
        return Ok(());
    }

    let sub = args.remove(0);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    match sub.as_str() {
        "login" => rt.block_on(cmd_login(&args)),
        "inspect" => cmd_inspect(),
        "doctor" => cmd_doctor(&args),
        "notes" => cmd_notes(&args),
        "run" => cmd_run(rt.handle(), &args),
        _ => {
            print_usage();
            Ok(())
        }
    }
}

fn print_usage() {
    println!("open-skydive live test CLI");
    println!("Usage:");
    println!("  skydive-cli login [--client-id <id>]");
    println!("  skydive-cli inspect");
    println!("  skydive-cli doctor [--write-readiness <path>]");
    println!("  skydive-cli notes [list | add <app> <note> | remove <app>]");
    println!("  skydive-cli run \"<goal>\" [--dry-run] [--max-steps <n>]");
}

#[allow(clippy::too_many_lines)]
fn cmd_doctor(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut readiness_out: Option<std::path::PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--write-readiness" && i + 1 < args.len() {
            readiness_out = Some(std::path::PathBuf::from(&args[i + 1]));
            i += 2;
        } else {
            i += 1;
        }
    }

    let mut problems = Vec::new();
    let (display_count, screen_ok, a11y_ok) = {
        #[cfg(target_os = "windows")]
        {
            use skydive_platform::DisplayTopologyProvider as _;
            skydive_platform::windows::enable_per_monitor_dpi_v2();
            let displays = skydive_platform::windows_capture::Win32DisplayTopology::new()
                .displays()
                .unwrap_or_default();
            let cap_ok = skydive_platform::windows_capture::Win32DesktopCapture::new()
                .capture_display(0)
                .is_ok();
            let a11y_ok =
                skydive_platform::windows_accessibility::Win32AccessibilityProvider::new()
                    .inspect_frontmost()
                    .is_ok();
            if !cap_ok {
                problems.push("Windows desktop capture failed on display 0".to_owned());
            }
            if !a11y_ok {
                problems.push("Windows UIAutomation inspect_frontmost failed".to_owned());
            }
            (displays.len(), cap_ok, a11y_ok)
        }
        #[cfg(target_os = "macos")]
        {
            use skydive_platform::DisplayTopologyProvider as _;
            let displays = skydive_platform::macos_capture::MacOsDisplayTopology::new()
                .displays()
                .unwrap_or_default();
            let tcc = skydive_platform::macos::check_tcc_permissions();
            if !tcc.screen_recording {
                problems.push(
                    "macOS Screen Recording not granted (System Settings -> Privacy & Security -> Screen & System Audio Recording)"
                        .to_owned(),
                );
            }
            if !tcc.accessibility {
                problems.push(
                    "macOS Accessibility not granted (System Settings -> Privacy & Security -> Accessibility)"
                        .to_owned(),
                );
            }
            (displays.len(), tcc.screen_recording, tcc.accessibility)
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            (0usize, false, false)
        }
    };

    let mut configured_key_envs = Vec::new();
    for preset in skydive_copilot::all_provider_presets() {
        if !preset.api_key_env.is_empty()
            && std::env::var(preset.api_key_env).is_ok_and(|v| !v.trim().is_empty())
            && !configured_key_envs.iter().any(|k| k == preset.api_key_env)
        {
            configured_key_envs.push(preset.api_key_env.to_owned());
        }
    }
    let selected_model = std::env::var("SKYDIVE_MODEL")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| format!("copilot:{}", skydive_copilot::DEFAULT_COPILOT_MODEL));
    if let Ok(spec) = skydive_copilot::ProviderSpec::parse(&selected_model) {
        if !spec.supports_vision() {
            problems.push(format!(
                "Selected model `{selected_model}` does not support vision image input"
            ));
        }
        if !spec.preset.api_key_env.is_empty()
            && !configured_key_envs
                .iter()
                .any(|k| k == spec.preset.api_key_env)
        {
            problems.push(format!(
                "Environment variable `{}` is not set for `{selected_model}`",
                spec.preset.api_key_env
            ));
        }
    }

    let report = skydive_platform::ReadinessReport {
        os: std::env::consts::OS.to_owned(),
        display_count,
        screen_recording_ok: screen_ok,
        accessibility_ok: a11y_ok,
        configured_key_envs,
        selected_model,
        problems,
    };

    if let Some(path) = readiness_out {
        report.write_to(&path)?;
    }
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

fn cmd_notes(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let path = skydive_platform::AppNotesStore::default_path();
    let mut store = skydive_platform::AppNotesStore::load_from(&path)?;
    match args.first().map(String::as_str) {
        Some("add") if args.len() >= 3 => {
            let app = &args[1];
            let note = args[2..].join(" ");
            store
                .add_note(app, &note)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
            store.save_to(&path)?;
            println!("Saved note for `{app}` in {}", path.display());
        }
        Some("remove") if args.len() >= 2 => {
            let removed = store.remove_app(&args[1]);
            store.save_to(&path)?;
            println!("Removed notes for `{}`: {removed}", args[1]);
        }
        _ => {
            println!("{}", serde_json::to_string_pretty(&store)?);
        }
    }
    Ok(())
}

async fn cmd_login(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut client_id = DEFAULT_OAUTH_CLIENT_ID.to_owned();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--client-id" && i + 1 < args.len() {
            client_id.clone_from(&args[i + 1]);
            i += 2;
        } else {
            i += 1;
        }
    }

    let auth = GitHubDeviceAuthClient::new()?;
    let prompt = auth.request_device_code(&client_id).await?;
    println!(
        "Open {} and enter code: {}",
        prompt.verification_uri, prompt.user_code
    );

    let mut poll_secs = prompt.interval.max(5);
    loop {
        tokio::time::sleep(Duration::from_secs(poll_secs)).await;
        match auth
            .poll_oauth_token(&client_id, &prompt.device_code)
            .await?
        {
            DevicePollStatus::AuthorizationPending => {}
            DevicePollStatus::SlowDown => {
                poll_secs += 5;
            }
            DevicePollStatus::Authorized(oauth_token) => {
                let lease = auth.exchange_copilot_token(&oauth_token, 1).await?;
                println!("Authorized! Set in your current shell (not saved to disk):");
                #[cfg(target_os = "windows")]
                {
                    println!("  $env:SKYDIVE_COPILOT_TOKEN = \"{}\"", lease.bearer_token);
                    if let Some(ep) = lease.endpoint {
                        println!("  $env:SKYDIVE_COPILOT_ENDPOINT = \"{ep}\"");
                    }
                }
                #[cfg(not(target_os = "windows"))]
                {
                    println!("  export SKYDIVE_COPILOT_TOKEN=\"{}\"", lease.bearer_token);
                    if let Some(ep) = lease.endpoint {
                        println!("  export SKYDIVE_COPILOT_ENDPOINT=\"{ep}\"");
                    }
                }
                return Ok(());
            }
        }
    }
}

fn cmd_inspect() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "windows")]
    {
        use skydive_platform::DisplayTopologyProvider as _;

        skydive_platform::windows::enable_per_monitor_dpi_v2();
        let displays = skydive_platform::windows_capture::Win32DisplayTopology::new().displays()?;
        println!("Displays ({}):", displays.len());
        for d in &displays {
            println!(
                "  [{}] {}x{} @ ({},{}) scale={:.2} primary={}",
                d.id,
                d.logical_width,
                d.logical_height,
                d.origin_x,
                d.origin_y,
                d.scale_factor,
                d.is_primary
            );
        }

        let cap = skydive_platform::windows_capture::Win32DesktopCapture::new();
        match cap.capture_display(0) {
            Ok(raw) => {
                let mut det = SettlementDetector::default();
                let (payload, _) = build_screen_frame_payload(&raw, &mut det, 1440)?;
                println!(
                    "Captured display 0: {}x{} -> WebP {} bytes",
                    payload.width,
                    payload.height,
                    payload.webp_bytes.len()
                );
            }
            Err(err) => println!("Capture skipped/unavailable: {err}"),
        }

        let a11y = skydive_platform::windows_accessibility::Win32AccessibilityProvider::new();
        let snap = a11y.inspect_frontmost()?;
        println!(
            "Frontmost app: `{}` ({}x{}), interactive child nodes: {}",
            snap.frontmost_app,
            snap.window_bounds.width,
            snap.window_bounds.height,
            snap.interactive_nodes.len()
        );
    }
    #[cfg(target_os = "macos")]
    {
        use skydive_platform::DisplayTopologyProvider as _;

        let tcc = skydive_platform::macos::check_tcc_permissions();
        println!(
            "macOS TCC permissions: screen_recording={}, accessibility={}",
            tcc.screen_recording, tcc.accessibility
        );

        let displays = skydive_platform::macos_capture::MacOsDisplayTopology::new().displays()?;
        println!("Displays ({}):", displays.len());
        for d in &displays {
            println!(
                "  [{}] {}x{} @ ({},{}) scale={:.2} primary={}",
                d.id,
                d.logical_width,
                d.logical_height,
                d.origin_x,
                d.origin_y,
                d.scale_factor,
                d.is_primary
            );
        }

        let cap = skydive_platform::macos_capture::MacOsDesktopCapture::new();
        match cap.capture_display(0) {
            Ok(raw) => {
                let mut det = SettlementDetector::default();
                let (payload, _) = build_screen_frame_payload(&raw, &mut det, 1440)?;
                println!(
                    "Captured display 0: {}x{} -> WebP {} bytes",
                    payload.width,
                    payload.height,
                    payload.webp_bytes.len()
                );
            }
            Err(err) => println!("Capture skipped/unavailable: {err}"),
        }

        let a11y = skydive_platform::macos_accessibility::MacOsAccessibilityProvider::new();
        match a11y.inspect_frontmost() {
            Ok(snap) => println!(
                "Frontmost app: `{}` ({}x{}), interactive child nodes: {}",
                snap.frontmost_app,
                snap.window_bounds.width,
                snap.window_bounds.height,
                snap.interactive_nodes.len()
            ),
            Err(err) => println!("Accessibility skipped/unavailable: {err}"),
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        println!("Live inspect is currently wired for Windows and macOS hosts.");
    }
    Ok(())
}

fn cmd_run(rt: &tokio::runtime::Handle, args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut goal = String::new();
    let mut dry_run = false;
    let mut max_steps = 30u32;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dry-run" => {
                dry_run = true;
                i += 1;
            }
            "--max-steps" if i + 1 < args.len() => {
                max_steps = args[i + 1].parse().unwrap_or(30);
                i += 2;
            }
            other => {
                if !goal.is_empty() {
                    goal.push(' ');
                }
                goal.push_str(other);
                i += 1;
            }
        }
    }

    if goal.is_empty() {
        return Err("missing goal string (e.g. `skydive-cli run \"Open Calculator\"`)".into());
    }

    let runner: Arc<dyn TurnRunner> = if let Ok(token) = std::env::var("SKYDIVE_COPILOT_TOKEN") {
        let provider = Arc::new(StaticTokenProvider::from_lease(HostAuthLease {
            bearer_token: token,
            profile_generation: 1,
            expires_at_unix_ms: u64::MAX,
            endpoint: std::env::var("SKYDIVE_COPILOT_ENDPOINT").ok(),
        }));
        let client = CopilotResponsesClient::new(provider)?;
        Arc::new(CopilotTurnRunner::new(client))
    } else {
        println!("SKYDIVE_COPILOT_TOKEN not set; running offline scripted dry runner.");
        Arc::new(ScriptedTurnRunner::default())
    };

    let tag = SyntheticEventTag::for_current_process();
    let (capture, accessibility, injector, mapper) = build_native_providers(tag, dry_run);
    let mut backend =
        SidecarMcpBackend::spawn(rt.clone(), "cli-live-1", runner, capture, accessibility);
    if let (Some(inj), Some(map)) = (injector, mapper) {
        backend = backend.with_live_executor(inj, map);
    }
    let _yield_monitor = start_yield_monitor(tag, backend.human_interrupt_flag(), dry_run);

    println!("Running goal (move mouse/press key to pause, double-Esc to stop): {goal}");
    let result = backend.run_task(ComputerTaskArgs {
        goal,
        mode: ExecutionMode::Act,
        speed: CursorSpeed::Balanced,
        target_app: None,
        max_steps,
    });
    println!("{}", serde_json::to_string_pretty(&result)?);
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
    let capture: Arc<dyn ScreenCaptureProvider> =
        Arc::new(skydive_platform::windows_capture::Win32DesktopCapture::new());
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

    let capture: Arc<dyn ScreenCaptureProvider> =
        Arc::new(skydive_platform::macos_capture::MacOsDesktopCapture::new());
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

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn build_native_providers(_tag: SyntheticEventTag, _dry_run: bool) -> NativeProviders {
    (None, None, None, None)
}

#[cfg(target_os = "windows")]
fn start_yield_monitor(
    tag: SyntheticEventTag,
    flag: Arc<std::sync::atomic::AtomicBool>,
    dry_run: bool,
) -> Option<skydive_platform::windows_hook::Win32PhysicalInputMonitor> {
    if dry_run {
        return None;
    }
    skydive_platform::windows_hook::Win32PhysicalInputMonitor::start(tag, move |_action| {
        flag.store(true, Ordering::Release);
    })
    .ok()
}

#[cfg(target_os = "macos")]
fn start_yield_monitor(
    tag: SyntheticEventTag,
    flag: Arc<std::sync::atomic::AtomicBool>,
    dry_run: bool,
) -> Option<skydive_platform::macos_hook::MacOsPhysicalInputMonitor> {
    if dry_run {
        return None;
    }
    skydive_platform::macos_hook::MacOsPhysicalInputMonitor::start(tag, move |_action| {
        flag.store(true, Ordering::Release);
    })
    .ok()
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn start_yield_monitor(
    _tag: SyntheticEventTag,
    _flag: Arc<std::sync::atomic::AtomicBool>,
    _dry_run: bool,
) -> Option<()> {
    None
}
