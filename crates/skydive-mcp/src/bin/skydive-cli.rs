//! One-command CLI for live testing `open-skydive`:
//! - `skydive-cli login [--client-id <id>]` / `logout` (OS-protected standalone login)
//! - `skydive-cli inspect` (live multi-DPI topology + desktop WebP capture + frontmost inspect)
//! - `skydive-cli run "<goal>" [--dry-run] [--max-steps 30]` (live multi-step desktop execution)
//! - `skydive-cli run --button <app> <label> [--repeat-after-ms <n>]`

use std::sync::Arc;
use std::sync::atomic::Ordering;

use skydive_copilot::{AuthError, CopilotResponsesClient, standalone};
use skydive_mcp::{ComputerTaskArgs, McpBackend as _, SidecarMcpBackend};
use skydive_platform::{
    AccessibilityProvider, ButtonSequence, CoordinateMapper, InputInjector, ScreenCaptureProvider,
    SettlementDetector, SyntheticEventTag, build_screen_frame_payload,
};
use skydive_proto::{CursorSpeed, ExecutionMode};
use skydive_server::{CopilotTurnRunner, ScriptedTurnRunner, TurnRunner};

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
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        "login" => rt.block_on(cmd_login(&args)),
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        "logout" => {
            if !args.is_empty() {
                return Err("logout takes no arguments".into());
            }
            match rt.block_on(standalone::forget()) {
                Ok(()) => println!("Removed the saved open-skydive login."),
                Err(AuthError::NotSignedIn) => println!("No saved open-skydive login."),
                Err(err) => return Err(err.into()),
            }
            Ok(())
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        "login" | "logout" => Err("OS login storage requires macOS or Windows. Set SKYDIVE_COPILOT_TOKEN for this platform.".into()),
        "inspect" => cmd_inspect(),
        "doctor" => rt.block_on(cmd_doctor(&args)),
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
    println!("  skydive-cli logout");
    println!("  skydive-cli inspect");
    println!("  skydive-cli doctor [--write-readiness <path>]");
    println!("  skydive-cli notes [list | add <app> <note> | remove <app>]");
    println!("  skydive-cli run \"<goal>\" [--dry-run] [--max-steps <n>]");
    println!("  skydive-cli run --button <app> <label> [--repeat-after-ms <n>] [--max-steps <n>]");
}

#[allow(clippy::too_many_lines)]
async fn cmd_doctor(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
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
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            let saved = spec.preset.kind == skydive_copilot::ProviderKind::Copilot
                && std::env::var_os("SKYDIVE_COPILOT_ENDPOINT").is_none()
                && std::env::var_os("SKYDIVE_COPILOT_TOKEN").is_none()
                && standalone::has_login().await?;
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            let saved = false;
            if !saved {
                problems.push(format!(
                    "Environment variable `{}` is not set for `{selected_model}`",
                    spec.preset.api_key_env
                ));
            }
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

#[cfg(any(target_os = "macos", target_os = "windows"))]
async fn cmd_login(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    use skydive_copilot::{DevicePollStatus, GitHubDeviceAuthClient};
    use std::time::{Duration, Instant};

    let client_id = match args {
        [] => skydive_copilot::device_auth::DEFAULT_OAUTH_CLIENT_ID,
        [flag, id] if flag == "--client-id" && !id.trim().is_empty() => id.as_str(),
        _ => return Err("Usage: skydive-cli login [--client-id <id>]".into()),
    };
    match standalone::saved_provider().await {
        Ok(_) if args.is_empty() => {
            println!("Reused the saved open-skydive login. Copilot access verified.");
            return Ok(());
        }
        Ok(_) => return Err("Run `skydive-cli logout` before changing the OAuth client.".into()),
        Err(AuthError::NotSignedIn) => {}
        Err(err) => return Err(err.into()),
    }

    let auth = GitHubDeviceAuthClient::new()?;
    let prompt = auth.request_device_code(client_id).await?;
    let issued = Instant::now();
    println!("After approval, open-skydive will save this login in your OS credential store.");
    println!(
        "Open {} and enter code: {}",
        prompt.verification_uri, prompt.user_code
    );

    let mut poll_secs = prompt.interval.max(5);
    loop {
        tokio::time::sleep(Duration::from_secs(poll_secs)).await;
        if issued.elapsed().as_secs() >= prompt.expires_in {
            return Err("Device authorization expired. Run `skydive-cli login` again.".into());
        }
        match auth
            .poll_oauth_token(client_id, &prompt.device_code)
            .await?
        {
            DevicePollStatus::AuthorizationPending => {}
            DevicePollStatus::SlowDown => {
                poll_secs += 5;
            }
            DevicePollStatus::Authorized(oauth_token) => {
                standalone::remember(oauth_token).await?;
                println!(
                    "Copilot access verified. Saved login; remove it with `skydive-cli logout`."
                );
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

fn button_request(args: &[String]) -> Result<Option<(ButtonSequence<'_>, u32)>, &'static str> {
    if !args
        .iter()
        .any(|s| matches!(s.split('=').next(), Some("--button" | "--repeat-after-ms")))
    {
        return Ok(None);
    }
    let [flag, app, first, rest @ ..] = args else {
        return Err("Expected --button <app> <label>.");
    };
    if flag != "--button"
        || [app, first]
            .iter()
            .any(|s| s.trim().is_empty() || s.starts_with("--"))
    {
        return Err("Use --button <app> <label> without a free-form goal or --dry-run.");
    }
    let mut then = None;
    let mut max_steps = None;
    for option in rest.chunks(2) {
        let [key, value] = option else {
            return Err("Missing button request option value.");
        };
        match key.as_str() {
            "--repeat-after-ms" if then.is_none() => {
                let ms = value
                    .parse::<u32>()
                    .ok()
                    .filter(|ms| (1..=skydive_proto::dsl::MAX_SLEEP_MS).contains(ms))
                    .ok_or("Expected --repeat-after-ms between 1 and 5000.")?;
                then = Some((first.as_str(), ms));
            }
            "--max-steps" if max_steps.is_none() => {
                max_steps = Some(
                    value
                        .parse::<u32>()
                        .ok()
                        .filter(|n| (1..=200).contains(n))
                        .ok_or("Expected --max-steps between 1 and 200.")?,
                );
            }
            _ => return Err("Unexpected or repeated option in button request."),
        }
    }
    Ok(Some((
        ButtonSequence { app, first, then },
        max_steps.unwrap_or(50),
    )))
}

fn cmd_run(rt: &tokio::runtime::Handle, args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let buttons = button_request(args)?;
    let (goal, dry_run, max_steps) = match buttons {
        Some((_, steps)) => ("Explicit button sequence".to_owned(), false, steps),
        None => text_request(args)?,
    };
    let runner: Arc<dyn TurnRunner> = match rt.block_on(standalone::provider()) {
        Ok(provider) => Arc::new(CopilotTurnRunner::new(CopilotResponsesClient::new(
            provider,
        )?)),
        Err(AuthError::NotSignedIn) if buttons.is_none() => {
            println!("No standalone login; running offline scripted dry runner.");
            Arc::new(ScriptedTurnRunner::default())
        }
        Err(err) => return Err(err.into()),
    };

    let tag = SyntheticEventTag::for_current_process();
    let (capture, accessibility, injector, mapper) = build_native_providers(tag, dry_run);
    let mut backend =
        SidecarMcpBackend::spawn(rt.clone(), "cli-live-1", runner, capture, accessibility);
    if let (Some(inj), Some(map)) = (injector, mapper) {
        backend = backend.with_live_executor(inj, map);
    }
    let yield_monitor = start_yield_monitor(tag, backend.human_interrupt_flag(), dry_run);
    if buttons.is_some() && yield_monitor.is_none() {
        return Err("Button requests require the physical input monitor.".into());
    }

    println!("Running goal (move mouse/press key to pause, double-Esc to stop): {goal}");
    let result = if let Some((request, _)) = buttons {
        backend.run_local_buttons(request, max_steps)
    } else {
        backend.run_task(ComputerTaskArgs {
            goal,
            mode: ExecutionMode::Act,
            speed: CursorSpeed::Balanced,
            target_app: None,
            max_steps,
        })
    };
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}

fn text_request(args: &[String]) -> Result<(String, bool, u32), &'static str> {
    let mut goal = String::new();
    let mut dry_run = false;
    let mut max_steps = 50u32;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dry-run" => {
                dry_run = true;
                i += 1;
            }
            "--max-steps" if i + 1 < args.len() => {
                max_steps = args[i + 1].parse().unwrap_or(50);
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
        return Err("missing goal string (e.g. `skydive-cli run \"Open Calculator\"`)");
    }
    Ok((goal, dry_run, max_steps))
}

#[test]
fn only_explicit_button_arguments_authorize_a_repeat() {
    let args = [
        "--button",
        "Review",
        "Next item",
        "--repeat-after-ms",
        "250",
        "--max-steps",
        "8",
    ]
    .map(String::from);
    let (request, steps) = button_request(&args).unwrap().unwrap();
    assert_eq!((request.then, steps), (Some(("Next item", 250)), 8));
    assert!(button_request(&[request.instruction()]).unwrap().is_none());
    assert!(
        button_request(&args[..3])
            .unwrap()
            .unwrap()
            .0
            .then
            .is_none()
    );
    for bad in [
        "run --button App Next",
        "--button=App Next",
        "Next --repeat-after-ms=200",
        "--button App Next --dry-run",
        "--button App Next --repeat-after-ms 0",
        "--button App Next --repeat-after-ms 5001",
        "--button App Next --repeat-after-ms 5 --repeat-after-ms 6",
        "--repeat-after-ms 200",
        "--button App Next --max-steps",
    ] {
        let args: Vec<_> = bad.split_whitespace().map(str::to_owned).collect();
        assert!(button_request(&args).is_err(), "{bad}");
    }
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
