//! Runnable Tauri v2 dual-window desktop shell for `open-skydive`.
//!
//! Launches the non-activating top floating HUD pill (`hud`) and full-screen 60/120 fps
//! click-through GPU annotation overlay (`overlay`), enforcing OS-level zero self-occlusion
//! (`WDA_EXCLUDEFROMCAPTURE` on Windows) and `< 5 ms` physical human input priority.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use skydive_copilot::{CopilotResponsesClient, StaticTokenProvider};
use skydive_desktop::{DesktopCommandHandle, DesktopSessionController, DesktopUiEvent};
use skydive_platform::{
    AccessibilityProvider, ClientExecutor, CoordinateMapper, ExecutorConfig, InputInjector,
    ScreenCaptureProvider, SessionRecorder, SessionTraceLogger, SyntheticEventTag, TraceRecord,
    YieldAction, current_unix_ms, sanitize_command_for_log,
};
use skydive_proto::{ApprovalScope, CursorSpeed, ExecutionMode, HostAuthLease};
use skydive_server::{
    CopilotTurnRunner, ScriptedTurnRunner, SessionActor, SessionConfig, TurnRunner,
};
use skydive_transport::{DEFAULT_CONTROL_CAPACITY, in_memory_pair};
use tauri::{Emitter as _, Manager as _, State};
#[cfg(target_os = "macos")]
use tauri::{LogicalPosition, LogicalSize};
#[cfg(target_os = "windows")]
use tauri::{PhysicalPosition, PhysicalSize};

const UI_EVENT_NAME: &str = "skydive-ui-event";

#[tauri::command]
async fn submit_instruction(
    state: State<'_, DesktopCommandHandle>,
    text: String,
    steer: bool,
    speed: Option<String>,
) -> Result<(), String> {
    if let Some(s) = speed {
        state.set_cursor_speed(parse_speed(&s));
    }
    state
        .submit_instruction(text, ExecutionMode::Act, steer)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)]
fn set_cursor_speed(state: State<'_, DesktopCommandHandle>, speed: String) {
    state.set_cursor_speed(parse_speed(&speed));
}

#[tauri::command]
async fn pause_session(state: State<'_, DesktopCommandHandle>) -> Result<(), String> {
    state.pause_session().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn resume_session(state: State<'_, DesktopCommandHandle>) -> Result<(), String> {
    state.resume_session().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn stop_session(state: State<'_, DesktopCommandHandle>) -> Result<(), String> {
    state.stop_session().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn clear_annotations(state: State<'_, DesktopCommandHandle>) -> Result<(), String> {
    state.clear_annotations().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn approve_safety_check(
    state: State<'_, DesktopCommandHandle>,
    check_id: String,
    approved: bool,
    scope: String,
) -> Result<(), String> {
    let parsed_scope = if scope.eq_ignore_ascii_case("session") {
        ApprovalScope::Session
    } else {
        ApprovalScope::Once
    };
    state
        .approve_safety_check(check_id, approved, parsed_scope)
        .await
        .map_err(|e| e.to_string())
}

fn parse_speed(s: &str) -> CursorSpeed {
    match s.to_ascii_lowercase().as_str() {
        "deliberate" => CursorSpeed::Deliberate,
        "fast" => CursorSpeed::Fast,
        _ => CursorSpeed::Balanced,
    }
}

fn build_runner() -> Arc<dyn TurnRunner> {
    if let Ok(token) = std::env::var("SKYDIVE_COPILOT_TOKEN") {
        let provider = Arc::new(StaticTokenProvider::from_lease(HostAuthLease {
            bearer_token: token,
            profile_generation: 1,
            expires_at_unix_ms: u64::MAX,
            endpoint: std::env::var("SKYDIVE_COPILOT_ENDPOINT").ok(),
        }));
        if let Ok(client) = CopilotResponsesClient::new(provider) {
            return Arc::new(CopilotTurnRunner::new(client));
        }
    }
    Arc::new(ScriptedTurnRunner::default())
}

struct CliOptions {
    goal: Option<String>,
    exit_on_done: bool,
    record_video: bool,
    max_steps: u32,
    overlay_daemon: bool,
    overlay_port: u16,
}

fn parse_cli_options() -> CliOptions {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut goal = None;
    let mut exit_on_done = false;
    let mut record_video = false;
    let mut max_steps = 50u32;
    let mut overlay_daemon = false;
    let mut overlay_port = 19425u16;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--goal" if i + 1 < args.len() => {
                goal = Some(args[i + 1].clone());
                i += 2;
            }
            "--exit-on-done" => {
                exit_on_done = true;
                i += 1;
            }
            "--record-video" => {
                record_video = true;
                i += 1;
            }
            "--max-steps" if i + 1 < args.len() => {
                max_steps = args[i + 1].parse().unwrap_or(50);
                i += 2;
            }
            "--overlay-daemon" => {
                overlay_daemon = true;
                i += 1;
            }
            "--overlay-port" if i + 1 < args.len() => {
                overlay_port = args[i + 1].parse().unwrap_or(19425);
                i += 2;
            }
            _ => i += 1,
        }
    }
    CliOptions {
        goal,
        exit_on_done,
        record_video,
        max_steps,
        overlay_daemon,
        overlay_port,
    }
}

#[allow(clippy::too_many_lines)]
fn main() {
    #[cfg(target_os = "windows")]
    let prior_foreground_hwnd = skydive_platform::windows::capture_foreground_hwnd();

    let opts = parse_cli_options();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("failed to start Tokio runtime");

    let runner = build_runner();
    let (mut client_transport, server_transport) = in_memory_pair(DEFAULT_CONTROL_CAPACITY);
    let actor = SessionActor::new(
        SessionConfig::sidecar("desktop-sidecar-1"),
        server_transport,
        runner,
    );
    rt.spawn(async move {
        let _ = actor.run().await;
    });
    let _ = rt.block_on(client_transport.recv_event());

    let ui_ctrl = rt.block_on(DesktopSessionController::spawn_sidecar(
        "desktop-ui-cmd",
        Arc::new(ScriptedTurnRunner::default()),
    ));
    let cmd_handle = ui_ctrl.command_handle();
    let tag = SyntheticEventTag::for_current_process();
    let human_interrupted = Arc::new(AtomicBool::new(false));
    let human_flag_hook = Arc::clone(&human_interrupted);

    tauri::Builder::default()
        .manage(cmd_handle)
        .invoke_handler(tauri::generate_handler![
            submit_instruction,
            set_cursor_speed,
            pause_session,
            resume_session,
            stop_session,
            clear_annotations,
            approve_safety_check,
        ])
        .setup(move |app| {
            if !opts.overlay_daemon {
                let app_for_hotkey = app.handle().clone();
                if let Ok(guard) = skydive_platform::GlobalHotkeyGuard::register(
                    skydive_platform::GlobalHotkeySpec::default(),
                    move || {
                        if let Some(hud) = app_for_hotkey.get_webview_window("hud") {
                            if hud.is_visible().unwrap_or(false) {
                                let _ = hud.hide();
                            } else {
                                let _ = hud.show();
                            }
                        }
                    },
                ) {
                    app.manage(guard);
                }
                let app_for_voice = app.handle().clone();
                let voice_listening = Arc::new(AtomicBool::new(false));
                if let Ok(voice_guard) = skydive_platform::GlobalHotkeyGuard::register(
                    skydive_platform::GlobalHotkeySpec::voice_toggle(),
                    move || {
                        let next = !voice_listening.load(Ordering::Acquire);
                        voice_listening.store(next, Ordering::Release);
                        let _ = app_for_voice.emit(
                            UI_EVENT_NAME,
                            DesktopUiEvent::VoiceModeToggled { listening: next },
                        );
                    },
                ) {
                    app.manage(voice_guard);
                }
            }
            #[cfg(target_os = "windows")]
            {
                if let Some(overlay) = app.get_webview_window("overlay") {
                    if let Ok(Some(mon)) = overlay.primary_monitor() {
                        let _ = overlay.set_position(PhysicalPosition::new(0, 0));
                        let _ = overlay
                            .set_size(PhysicalSize::new(mon.size().width, mon.size().height));
                    }
                    let _ = overlay.set_ignore_cursor_events(true);
                    if !opts.overlay_daemon {
                        // Must call Tauri `show()` so WebView2's `ICoreWebView2Controller::put_IsVisible(true)` fires.
                        let _ = overlay.show();
                    }
                    if let Ok(hwnd) = overlay.hwnd() {
                        let _ = skydive_desktop::configure_overlay_window(hwnd.0 as isize);
                    }
                }
                if let Some(hud) = app.get_webview_window("hud") {
                    if let Ok(Some(mon)) = hud.primary_monitor() {
                        let scale = mon.scale_factor().max(1.0);
                        let sw = f64::from(mon.size().width);
                        #[allow(clippy::cast_possible_truncation)]
                        let hud_w = (680.0 * scale).round() as i32;
                        #[allow(clippy::cast_possible_truncation)]
                        let x = ((sw as i32 - hud_w) / 2).max(16);
                        #[allow(clippy::cast_possible_truncation)]
                        let y = (6.0 * scale).round() as i32;
                        let _ = hud.set_position(PhysicalPosition::new(x, y));
                    }
                    if !opts.overlay_daemon {
                        // Must call Tauri `show()` so WebView2 actually renders the HUD pill.
                        let _ = hud.show();
                    }
                    if let Ok(hwnd) = hud.hwnd() {
                        let _ = skydive_desktop::configure_hud_window(hwnd.0 as isize);
                    }
                }
                skydive_platform::windows::restore_foreground_hwnd(prior_foreground_hwnd);

                if !opts.overlay_daemon {
                    let app_handle_yield = app.handle().clone();
                    if let Ok(monitor) =
                        skydive_platform::windows_hook::Win32PhysicalInputMonitor::start(
                            tag,
                            move |action| {
                                if action != YieldAction::IgnoreSynthetic {
                                    human_flag_hook.store(true, Ordering::Release);
                                    let _ = app_handle_yield.emit(
                                        UI_EVENT_NAME,
                                        DesktopUiEvent::HumanYield {
                                            aborted: action == YieldAction::AbortDoubleEsc,
                                        },
                                    );
                                }
                            },
                        )
                    {
                        app.manage(monitor);
                    }
                }
            }

            #[cfg(target_os = "macos")]
            {
                skydive_platform::macos::set_accessory_activation_policy();
                if let Some(hud) = app.get_webview_window("hud") {
                    if let Ok(Some(mon)) = hud.primary_monitor() {
                        let scale = mon.scale_factor().max(1.0);
                        let sw = f64::from(mon.size().width) / scale;
                        let x = ((sw - 620.0) / 2.0).max(16.0);
                        // Place cleanly below the macOS menu bar / notch (~38 pt).
                        let _ = hud.set_position(LogicalPosition::new(x, 44.0));
                    }
                    let _ = hud.show();
                    if let Ok(ns_win) = hud.ns_window() {
                        let _ = skydive_desktop::configure_hud_window(ns_win as isize);
                    }
                }
                if let Some(overlay) = app.get_webview_window("overlay") {
                    if let Ok(Some(mon)) = overlay.primary_monitor() {
                        let scale = mon.scale_factor().max(1.0);
                        let sw = f64::from(mon.size().width) / scale;
                        let sh = f64::from(mon.size().height) / scale;
                        let _ = overlay.set_position(LogicalPosition::new(0.0, 0.0));
                        let _ = overlay.set_size(LogicalSize::new(sw, sh));
                    }
                    let _ = overlay.set_ignore_cursor_events(true);
                    let _ = overlay.show();
                    if let Ok(ns_win) = overlay.ns_window() {
                        let _ = skydive_desktop::configure_overlay_window(ns_win as isize);
                    }
                }

                let app_handle_yield = app.handle().clone();
                if let Ok(monitor) = skydive_platform::macos_hook::MacOsPhysicalInputMonitor::start(
                    tag,
                    move |action| {
                        if action != YieldAction::IgnoreSynthetic {
                            human_flag_hook.store(true, Ordering::Release);
                            let _ = app_handle_yield.emit(
                                UI_EVENT_NAME,
                                DesktopUiEvent::HumanYield {
                                    aborted: action == YieldAction::AbortDoubleEsc,
                                },
                            );
                        }
                    },
                ) {
                    app.manage(monitor);
                }
            }

            if opts.overlay_daemon {
                if let Some(hud) = app.get_webview_window("hud") {
                    let _ = hud.hide();
                }
                if let Some(overlay) = app.get_webview_window("overlay") {
                    let _ = overlay.hide();
                }
                let app_handle = app.handle().clone();
                let port = opts.overlay_port;
                std::thread::spawn(move || {
                    run_overlay_udp_daemon(app_handle, port);
                });
            }

            if let Some(goal) = opts.goal {
                let app_handle = app.handle().clone();
                let max_steps = opts.max_steps;
                let exit_on_done = opts.exit_on_done;
                let record_video = opts.record_video;
                rt.spawn(async move {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    let _ = app_handle.emit(
                        UI_EVENT_NAME,
                        DesktopUiEvent::StatusLabel {
                            title: format!("Running: {goal}"),
                        },
                    );
                    let _ = app_handle.emit(
                        UI_EVENT_NAME,
                        DesktopUiEvent::MoveCursor {
                            point: skydive_proto::Point::new(500.0, 500.0),
                            speed: CursorSpeed::Balanced,
                        },
                    );

                    let started = Instant::now();
                    if let Some((capture, a11y, injector, mapper)) = build_native_executor_deps(tag)
                    {
                        let trace_logger = SessionTraceLogger::create_default("skydive-desktop")
                            .ok()
                            .map(Arc::new);
                        let recorder = if record_video {
                            SessionRecorder::start_default(
                                "skydive-desktop",
                                Arc::clone(&capture),
                                0,
                                5,
                            )
                            .ok()
                        } else {
                            None
                        };
                        let rec_overlay = recorder.as_ref().map(SessionRecorder::overlay_handle);
                        if let Some(ov) = &rec_overlay {
                            ov.set_cursor(skydive_proto::Point::new(500.0, 500.0));
                            ov.set_action(format!("Goal: {goal}"));
                        }

                        let overlay_app = app_handle.clone();
                        let ui_logger = trace_logger.clone();
                        let mut executor = ClientExecutor::new(
                            ExecutorConfig::default(),
                            mapper,
                            injector,
                            Some(a11y),
                            Some(capture),
                        )
                        .with_human_interrupt_flag(human_interrupted)
                        .with_command_observer(Arc::new(move |cmd| {
                            use skydive_proto::CommandBody;
                            let sanitized = sanitize_command_for_log(cmd, false);
                            if let Some(ov) = &rec_overlay {
                                ov.set_action(sanitized);
                            }
                            match cmd {
                                CommandBody::Move { point } => {
                                    if let Some(ov) = &rec_overlay {
                                        ov.set_cursor(*point);
                                    }
                                    if let Some(log) = &ui_logger {
                                        log.write_record(TraceRecord {
                                            ts_unix_ms: current_unix_ms(),
                                            session_id: String::new(),
                                            turn: 0,
                                            step: 0,
                                            event: "ui_event".to_owned(),
                                            dsl: Some(format!(
                                                "overlay.move_cursor({},{})",
                                                point.x, point.y
                                            )),
                                            frontmost_app: None,
                                            normalized_point: Some((point.x, point.y)),
                                            mapped_logical: None,
                                            snapped_logical: None,
                                            ok: Some(true),
                                            error: None,
                                            exec_ms: None,
                                            stage_timings: None,
                                        });
                                    }
                                    let _ = overlay_app.emit(
                                        UI_EVENT_NAME,
                                        DesktopUiEvent::MoveCursor {
                                            point: *point,
                                            speed: CursorSpeed::Balanced,
                                        },
                                    );
                                }
                                CommandBody::Click {
                                    point: Some(point), ..
                                } => {
                                    if let Some(ov) = &rec_overlay {
                                        ov.record_click(*point);
                                    }
                                    if let Some(log) = &ui_logger {
                                        log.write_record(TraceRecord {
                                            ts_unix_ms: current_unix_ms(),
                                            session_id: String::new(),
                                            turn: 0,
                                            step: 0,
                                            event: "ui_event".to_owned(),
                                            dsl: Some(format!(
                                                "overlay.click_cursor({},{})",
                                                point.x, point.y
                                            )),
                                            frontmost_app: None,
                                            normalized_point: Some((point.x, point.y)),
                                            mapped_logical: None,
                                            snapped_logical: None,
                                            ok: Some(true),
                                            error: None,
                                            exec_ms: None,
                                            stage_timings: None,
                                        });
                                    }
                                    let _ = overlay_app.emit(
                                        UI_EVENT_NAME,
                                        DesktopUiEvent::MoveCursor {
                                            point: *point,
                                            speed: CursorSpeed::Balanced,
                                        },
                                    );
                                    let _ = overlay_app.emit(
                                        UI_EVENT_NAME,
                                        DesktopUiEvent::OverlayAnnotation {
                                            command: CommandBody::Circle {
                                                center: *point,
                                                radius: 18.0,
                                                color: Some("#22D3EE".to_owned()),
                                            },
                                        },
                                    );
                                }
                                CommandBody::Label { title, at: None } => {
                                    let _ = overlay_app.emit(
                                        UI_EVENT_NAME,
                                        DesktopUiEvent::StatusLabel {
                                            title: title.clone(),
                                        },
                                    );
                                }
                                CommandBody::Clear => {
                                    let _ = overlay_app
                                        .emit(UI_EVENT_NAME, DesktopUiEvent::ClearOverlay);
                                }
                                CommandBody::Box { .. }
                                | CommandBody::Circle { .. }
                                | CommandBody::Line { .. }
                                | CommandBody::Arrow { .. }
                                | CommandBody::Platter { .. }
                                | CommandBody::Ink { .. }
                                | CommandBody::Label { at: Some(_), .. } => {
                                    let _ = overlay_app.emit(
                                        UI_EVENT_NAME,
                                        DesktopUiEvent::OverlayAnnotation {
                                            command: cmd.clone(),
                                        },
                                    );
                                }
                                _ => {}
                            }
                        }));

                        if let Some(logger) = trace_logger {
                            executor = executor.with_trace_logger(logger);
                        }

                        let outcome = executor
                            .run_goal(&mut client_transport, &goal, ExecutionMode::Act, max_steps)
                            .await;

                        let replay_html = recorder.map(|r| r.finish().display().to_string());

                        let _ = app_handle.emit(
                            UI_EVENT_NAME,
                            DesktopUiEvent::StatusLabel {
                                title: format!(
                                    "{:?} ({}ms)",
                                    outcome.status,
                                    started.elapsed().as_millis()
                                ),
                            },
                        );

                        println!(
                            "{}",
                            serde_json::json!({
                                "status": format!("{:?}", outcome.status),
                                "summary": outcome.summary,
                                "steps_executed": outcome.steps_executed,
                                "duration_ms": outcome.duration_ms,
                                "trace_log_path": outcome.trace_log_path,
                                "replay_html": replay_html,
                                "trace": outcome.trace,
                            })
                        );
                    }

                    if exit_on_done {
                        let _ = client_transport
                            .send_event(skydive_proto::ClientEvent::SessionStop)
                            .await;
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        std::process::exit(0);
                    }
                });
            }

            // Keep the Tokio runtime alive for the full lifetime of the Tauri application.
            app.manage(rt);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running open-skydive desktop shell");
}

type DesktopNativeDeps = (
    Arc<dyn ScreenCaptureProvider>,
    Arc<dyn AccessibilityProvider>,
    Arc<dyn InputInjector>,
    CoordinateMapper,
);

#[cfg(target_os = "windows")]
fn build_native_executor_deps(tag: SyntheticEventTag) -> Option<DesktopNativeDeps> {
    use skydive_platform::DisplayTopologyProvider as _;

    skydive_platform::windows::enable_per_monitor_dpi_v2();
    let displays = skydive_platform::windows_capture::Win32DisplayTopology::new()
        .displays()
        .ok()?;
    Some((
        Arc::new(skydive_platform::windows_capture::Win32DesktopCapture::new()),
        Arc::new(skydive_platform::windows_accessibility::Win32AccessibilityProvider::new()),
        Arc::new(skydive_platform::windows::Win32InputInjector::new(tag)),
        CoordinateMapper::new(displays),
    ))
}

#[cfg(target_os = "macos")]
fn build_native_executor_deps(tag: SyntheticEventTag) -> Option<DesktopNativeDeps> {
    use skydive_platform::DisplayTopologyProvider as _;

    let displays = skydive_platform::macos_capture::MacOsDisplayTopology::new()
        .displays()
        .ok()?;
    Some((
        Arc::new(skydive_platform::macos_capture::MacOsDesktopCapture::new()),
        Arc::new(skydive_platform::macos_accessibility::MacOsAccessibilityProvider::new()),
        Arc::new(skydive_platform::macos::MacOsInputInjector::new(tag)),
        CoordinateMapper::new(displays),
    ))
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn build_native_executor_deps(_tag: SyntheticEventTag) -> Option<DesktopNativeDeps> {
    None
}

#[derive(serde::Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum OverlayDaemonPacket {
    Start { goal: String },
    Cmd { command: skydive_proto::CommandBody },
    End,
}

#[allow(clippy::too_many_lines, clippy::needless_pass_by_value)]
fn run_overlay_udp_daemon(app: tauri::AppHandle, port: u16) {
    use skydive_proto::{CommandBody, CursorSpeed};
    let Ok(sock) = std::net::UdpSocket::bind(("127.0.0.1", port)) else {
        return;
    };
    // Poll every 1s so an abruptly terminated host cannot leave the HUD/cursor stuck on screen.
    let _ = sock.set_read_timeout(Some(Duration::from_secs(1)));
    let mut buf = vec![0u8; 65_535].into_boxed_slice();
    let mut visible = false;
    let mut last_packet_at = Instant::now();
    loop {
        let n = match sock.recv_from(&mut buf) {
            Ok((n, _peer)) => n,
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                if visible && last_packet_at.elapsed() >= Duration::from_secs(15) {
                    let _ = app.emit(UI_EVENT_NAME, DesktopUiEvent::ClearOverlay);
                    if let Some(hud) = app.get_webview_window("hud") {
                        let _ = hud.hide();
                    }
                    if let Some(overlay) = app.get_webview_window("overlay") {
                        let _ = overlay.hide();
                    }
                    visible = false;
                }
                continue;
            }
            Err(_) => continue,
        };
        let Ok(pkt) = serde_json::from_slice::<OverlayDaemonPacket>(&buf[..n]) else {
            continue;
        };
        last_packet_at = Instant::now();
        match pkt {
            OverlayDaemonPacket::Start { goal } => {
                if let Some(overlay) = app.get_webview_window("overlay") {
                    let _ = overlay.show();
                }
                if let Some(hud) = app.get_webview_window("hud") {
                    let _ = hud.show();
                }
                visible = true;
                let _ = app.emit(UI_EVENT_NAME, DesktopUiEvent::ClearOverlay);
                let _ = app.emit(
                    UI_EVENT_NAME,
                    DesktopUiEvent::StatusLabel {
                        title: format!(
                            "Open Skydive: {}",
                            goal.chars().take(64).collect::<String>()
                        ),
                    },
                );
            }
            OverlayDaemonPacket::End => {
                let _ = app.emit(UI_EVENT_NAME, DesktopUiEvent::ClearOverlay);
                if let Some(hud) = app.get_webview_window("hud") {
                    let _ = hud.hide();
                }
                if let Some(overlay) = app.get_webview_window("overlay") {
                    let _ = overlay.hide();
                }
                visible = false;
            }
            OverlayDaemonPacket::Cmd { command } => match &command {
                CommandBody::Move { point } => {
                    let _ = app.emit(
                        UI_EVENT_NAME,
                        DesktopUiEvent::MoveCursor {
                            point: *point,
                            speed: CursorSpeed::Balanced,
                        },
                    );
                }
                CommandBody::Click {
                    point: Some(point), ..
                } => {
                    let _ = app.emit(
                        UI_EVENT_NAME,
                        DesktopUiEvent::MoveCursor {
                            point: *point,
                            speed: CursorSpeed::Balanced,
                        },
                    );
                    let _ = app.emit(
                        UI_EVENT_NAME,
                        DesktopUiEvent::OverlayAnnotation {
                            command: CommandBody::Circle {
                                center: *point,
                                radius: 18.0,
                                color: Some("#38BDF8".to_owned()),
                            },
                        },
                    );
                }
                CommandBody::Drag { from, to } => {
                    let _ = app.emit(
                        UI_EVENT_NAME,
                        DesktopUiEvent::MoveCursor {
                            point: *to,
                            speed: CursorSpeed::Balanced,
                        },
                    );
                    let _ = app.emit(
                        UI_EVENT_NAME,
                        DesktopUiEvent::OverlayAnnotation {
                            command: CommandBody::Arrow {
                                from: *from,
                                to: *to,
                                color: Some("#38BDF8".to_owned()),
                            },
                        },
                    );
                }
                CommandBody::Label { title, at: None } => {
                    let _ = app.emit(
                        UI_EVENT_NAME,
                        DesktopUiEvent::StatusLabel {
                            title: title.clone(),
                        },
                    );
                }
                CommandBody::OpenApp { target } => {
                    let _ = app.emit(
                        UI_EVENT_NAME,
                        DesktopUiEvent::StatusLabel {
                            title: format!("Opening {target}..."),
                        },
                    );
                }
                CommandBody::FocusApp { title } => {
                    let _ = app.emit(
                        UI_EVENT_NAME,
                        DesktopUiEvent::StatusLabel {
                            title: format!("Focusing {title}..."),
                        },
                    );
                }
                CommandBody::OpenUri { uri } => {
                    let _ = app.emit(
                        UI_EVENT_NAME,
                        DesktopUiEvent::StatusLabel {
                            title: format!("Opening {uri}..."),
                        },
                    );
                }
                CommandBody::Text { .. } => {
                    let _ = app.emit(
                        UI_EVENT_NAME,
                        DesktopUiEvent::StatusLabel {
                            title: "Typing...".to_owned(),
                        },
                    );
                }
                CommandBody::Clear => {
                    let _ = app.emit(UI_EVENT_NAME, DesktopUiEvent::ClearOverlay);
                }
                CommandBody::Done { summary } => {
                    let _ = app.emit(
                        UI_EVENT_NAME,
                        DesktopUiEvent::StatusLabel {
                            title: summary.clone(),
                        },
                    );
                }
                CommandBody::Box { .. }
                | CommandBody::Circle { .. }
                | CommandBody::Line { .. }
                | CommandBody::Arrow { .. }
                | CommandBody::Platter { .. }
                | CommandBody::Ink { .. }
                | CommandBody::Label { at: Some(_), .. } => {
                    let _ = app.emit(UI_EVENT_NAME, DesktopUiEvent::OverlayAnnotation { command });
                }
                _ => {}
            },
        }
    }
}
