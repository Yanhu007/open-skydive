//! Runnable Tauri v2 dual-window desktop shell for `open-skydive`.
//!
//! Launches the non-activating top floating HUD pill (`hud`) and full-screen 60/120 fps
//! click-through GPU annotation overlay (`overlay`), enforcing OS-level zero self-occlusion
//! (`WDA_EXCLUDEFROMCAPTURE` on Windows) and `< 5 ms` physical human input priority.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod microphone;

use std::sync::Arc;
use std::time::{Duration, Instant};

use microphone::Microphone;
use skydive_copilot::{CopilotResponsesClient, StaticTokenProvider};
use skydive_desktop::{DesktopSessionController, DesktopTasks, DesktopUiEvent};
use skydive_platform::{
    AccessibilityProvider, ClientExecutor, CoordinateMapper, ExecutorConfig, ExecutorEvent,
    InputInjector, ScreenCaptureProvider, SessionRecorder, SessionTraceLogger, SyntheticEventTag,
    TraceRecord, current_unix_ms, sanitize_command_for_log,
};
use skydive_proto::{ApprovalScope, CursorSpeed, ExecutionMode, HostAuthLease};
use skydive_server::{CopilotTurnRunner, TurnRunner};
use tauri::{Emitter as _, Manager as _, State};
#[cfg(target_os = "macos")]
use tauri::{LogicalPosition, LogicalSize};
#[cfg(target_os = "windows")]
use tauri::{PhysicalPosition, PhysicalSize};
use tauri_plugin_global_shortcut::{GlobalShortcutExt as _, ShortcutState};

const UI_EVENT_NAME: &str = "skydive-ui-event";

#[tauri::command]
async fn toggle_voice(app: tauri::AppHandle) -> Result<(), String> {
    app.state::<Microphone>().toggle(&app)
}

#[tauri::command]
async fn submit_instruction(
    state: State<'_, DesktopTasks>,
    text: String,
    task_id: Option<String>,
    speed: Option<String>,
) -> Result<String, String> {
    if let Some(s) = speed {
        state.set_speed(parse_speed(&s));
    }
    state.submit(text, task_id.as_deref())
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)]
fn set_cursor_speed(state: State<'_, DesktopTasks>, speed: String) {
    state.set_speed(parse_speed(&speed));
}

#[tauri::command]
async fn pause_session(state: State<'_, DesktopTasks>, task_id: String) -> Result<(), String> {
    state.pause(&task_id)
}

#[tauri::command]
async fn resume_session(state: State<'_, DesktopTasks>, task_id: String) -> Result<(), String> {
    state.resume(&task_id)
}

#[tauri::command]
async fn stop_session(
    state: State<'_, DesktopTasks>,
    mic: State<'_, Microphone>,
    task_id: Option<String>,
) -> Result<(), String> {
    state.stop(task_id.as_deref())?;
    mic.stop();
    Ok(())
}

#[tauri::command]
async fn clear_annotations(app: tauri::AppHandle) -> Result<(), String> {
    app.emit(UI_EVENT_NAME, DesktopUiEvent::ClearOverlay)
        .map_err(|err| err.to_string())
}

#[tauri::command]
async fn approve_safety_check(
    app: tauri::AppHandle,
    state: State<'_, DesktopTasks>,
    task_id: String,
    check_id: String,
    approved: bool,
    scope: String,
) -> Result<(), String> {
    let parsed_scope = if scope.eq_ignore_ascii_case("session") {
        ApprovalScope::Session
    } else {
        ApprovalScope::Once
    };
    state.decide(&task_id, check_id, approved, parsed_scope)?;
    app.emit(UI_EVENT_NAME, DesktopUiEvent::GuardianDismissed)
        .map_err(|err| err.to_string())
}

fn parse_speed(s: &str) -> CursorSpeed {
    match s.to_ascii_lowercase().as_str() {
        "deliberate" => CursorSpeed::Deliberate,
        "fast" => CursorSpeed::Fast,
        _ => CursorSpeed::Balanced,
    }
}

fn build_client() -> Result<CopilotResponsesClient, String> {
    let token = std::env::var("SKYDIVE_COPILOT_TOKEN")
        .ok()
        .filter(|t| !t.trim().is_empty())
        .ok_or("Configure SKYDIVE_COPILOT_TOKEN to run desktop tasks")?;
    let provider = Arc::new(StaticTokenProvider::from_lease(HostAuthLease {
        bearer_token: token,
        profile_generation: 1,
        expires_at_unix_ms: u64::MAX,
        endpoint: std::env::var("SKYDIVE_COPILOT_ENDPOINT").ok(),
    }));
    CopilotResponsesClient::new(provider).map_err(|err| err.to_string())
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

    let client = if opts.overlay_daemon {
        Err("Overlay daemon is display only".to_owned())
    } else {
        build_client()
    };
    let _keepalive = client.as_ref().ok().and_then(|client| {
        let _enter = rt.enter();
        client.spawn_ws_keepalive()
    });
    let microphone = Microphone::new(rt.handle().clone(), client.as_ref().ok().cloned());
    let runner: Result<Arc<dyn TurnRunner>, String> =
        client.map(|c| Arc::new(CopilotTurnRunner::new(c)) as Arc<dyn TurnRunner>);
    if let Err(error) = &runner
        && opts.goal.is_some()
    {
        eprintln!("{error}");
        std::process::exit(1);
    }
    let (tasks, mut jobs) = DesktopTasks::new(runner.as_ref().err().cloned());
    let tag = SyntheticEventTag::for_current_process();
    let input_tasks = tasks.clone();

    tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .manage(tasks.clone())
        .manage(microphone)
        .invoke_handler(tauri::generate_handler![
            toggle_voice,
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
                if std::env::var_os("SKYDIVE_STT_ENDPOINT").is_some()
                    && let Err(err) =
                        app.global_shortcut()
                            .on_shortcut("CommandOrControl+D", |app, _, event| {
                                if event.state == ShortcutState::Pressed
                                    && let Err(message) = app.state::<Microphone>().toggle(app)
                                {
                                    let _ = app.emit(
                                        UI_EVENT_NAME,
                                        DesktopUiEvent::VoiceError { message },
                                    );
                                }
                            })
                {
                    eprintln!("Voice shortcut unavailable: {err}");
                }
                let shortcut = if cfg!(target_os = "macos") {
                    "Alt+Space"
                } else {
                    "Ctrl+Space"
                };
                if let Err(err) = app
                    .global_shortcut()
                    .on_shortcut(shortcut, |app, _, event| {
                        if event.state == ShortcutState::Pressed
                            && let Some(hud) = app.get_webview_window("hud")
                        {
                            if hud.is_visible().unwrap_or(false) {
                                let _ = hud.hide();
                            } else {
                                let _ = hud.show();
                            }
                        }
                    })
                {
                    eprintln!("HUD shortcut unavailable: {err}");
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
                    skydive_desktop::configure_overlay_window(overlay.hwnd()?.0 as isize)?;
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
                    skydive_desktop::configure_hud_window(hud.hwnd()?.0 as isize)?;
                }
                skydive_platform::windows::restore_foreground_hwnd(prior_foreground_hwnd);

                if !opts.overlay_daemon {
                    let app_handle_yield = app.handle().clone();
                    if let Ok(monitor) =
                        skydive_platform::windows_hook::Win32PhysicalInputMonitor::start(
                            tag,
                            move |action| {
                                if action == skydive_platform::YieldAction::AbortDoubleEsc {
                                    app_handle_yield.state::<Microphone>().stop();
                                }
                                if let Some(event) = input_tasks.yield_to_human(action) {
                                    let _ = app_handle_yield.emit(UI_EVENT_NAME, event);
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
                    skydive_desktop::configure_hud_window(hud.ns_window()? as isize)?;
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
                    skydive_desktop::configure_overlay_window(overlay.ns_window()? as isize)?;
                }

                let app_handle_yield = app.handle().clone();
                if let Ok(monitor) = skydive_platform::macos_hook::MacOsPhysicalInputMonitor::start(
                    tag,
                    move |action| {
                        if action == skydive_platform::YieldAction::AbortDoubleEsc {
                            app_handle_yield.state::<Microphone>().stop();
                        }
                        if let Some(event) = input_tasks.yield_to_human(action) {
                            let _ = app_handle_yield.emit(UI_EVENT_NAME, event);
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

            if let Ok(runner) = runner {
                let app_handle = app.handle().clone();
                let max_steps = opts.max_steps;
                let exit_on_done = opts.exit_on_done;
                let record_video = opts.record_video;
                rt.spawn(async move {
                    if let Some(goal) = opts.goal {
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        if let Err(err) = tasks.submit(goal, None) {
                            eprintln!("Desktop submission failed: {err}");
                            if exit_on_done {
                                std::process::exit(1);
                            }
                        }
                    }
                    while let Some(job) = jobs.recv().await {
                        let goal = job.text;
                        let task_id = job.lease.id().to_owned();
                        let mut client_transport = DesktopSessionController::spawn_sidecar(
                            task_id.clone(),
                            runner.clone(),
                        )
                        .await
                        .into_transport();
                        let _ = app_handle.emit(
                            UI_EVENT_NAME,
                            DesktopUiEvent::StatusLabel {
                                title: "Starting task...".into(),
                            },
                        );
                        let _ = app_handle.emit(
                            UI_EVENT_NAME,
                            DesktopUiEvent::MoveCursor {
                                point: skydive_proto::Point::new(500.0, 500.0),
                                speed: tasks.speed(),
                            },
                        );

                        let started = Instant::now();
                        if let Some((capture, a11y, injector, mapper)) =
                            build_native_executor_deps(tag)
                        {
                            let trace_logger =
                                SessionTraceLogger::create_default("skydive-desktop")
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
                            let rec_overlay =
                                recorder.as_ref().map(SessionRecorder::overlay_handle);
                            if let Some(ov) = &rec_overlay {
                                ov.set_cursor(skydive_proto::Point::new(500.0, 500.0));
                                ov.set_action(format!("Goal: {}", skydive_platform::redact_secrets(&goal)));
                            }

                            let overlay_app = app_handle.clone();
                            let controls = tasks.clone();
                            let control_id = task_id.clone();
                            let control_app = app_handle.clone();
                            let cursor = tasks.clone();
                            let pacing_app = app_handle.clone();
                            let ui_logger = trace_logger.clone();
                            let mut executor = ClientExecutor::new(
                                ExecutorConfig::default(),
                                mapper,
                                injector,
                                Some(a11y),
                                Some(capture),
                            )
                            .with_human_interrupt_flag(tasks.interrupt_flag())
                            .with_speech_clock(tasks.speech_clock())
                            .with_speech_onset(job.onset)
                            .with_interactive_controls(Arc::new(move |event| {
                                if let ExecutorEvent::Received(event) = event
                                    && let Some(update) = controls.on_control(&control_id, event)
                                    && let Err(err) = control_app.emit(UI_EVENT_NAME, update)
                                {
                                    tracing::error!(%err, "HUD control notification failed");
                                    if let Err(err) = controls.stop(Some(&control_id)) {
                                        tracing::error!(%err, "failed to stop disconnected HUD task");
                                    }
                                }
                            }))
                            .with_click_pacing_observer(Arc::new(
                                move |point, label, duration_ms| {
                                    let _ = pacing_app.emit(
                                        UI_EVENT_NAME,
                                        DesktopUiEvent::ClickPacing {
                                            point,
                                            label: label.to_owned(),
                                            duration_ms,
                                        },
                                    );
                                },
                            ))
                            .with_command_observer(Arc::new(move |cmd| {
                                use skydive_proto::CommandBody;
                                let sanitized = sanitize_command_for_log(cmd, false);
                                if let Some(ov) = &rec_overlay {
                                    ov.set_action(sanitized);
                                }
                                match cmd {
                                    CommandBody::Move { point } | CommandBody::Drag { to: point, .. } => {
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
                                                speed: cursor.speed(),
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
                                                speed: cursor.speed(),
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
                                .run_goal_with_start(
                                    &mut client_transport,
                                    &goal,
                                    ExecutionMode::Act,
                                    max_steps,
                                    |sender| {
                                        job.lease.connect(sender);
                                        if tasks.active_id().is_none() {
                                            return;
                                        }
                                        let _ = app_handle.emit(
                                            UI_EVENT_NAME,
                                            DesktopUiEvent::TaskStarted {
                                                task_id: task_id.clone(),
                                            },
                                        );
                                        if tasks.interrupt_flag().load(std::sync::atomic::Ordering::Acquire) {
                                            let _ = app_handle.emit(
                                                UI_EVENT_NAME, DesktopUiEvent::HumanYield { aborted: false },
                                            );
                                        }
                                    },
                                )
                                .await;
                            drop(job.lease);

                            let replay_html = recorder.map(|r| r.finish().display().to_string());

                            let _ = app_handle.emit(
                                UI_EVENT_NAME,
                                DesktopUiEvent::TaskFinished {
                                    task_id,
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
                        } else {
                            drop(job.lease);
                            let _ = app_handle.emit(
                                UI_EVENT_NAME,
                                DesktopUiEvent::TaskFinished {
                                    task_id,
                                    title: "Desktop capture or input unavailable".into(),
                                },
                            );
                            if exit_on_done {
                                std::process::exit(1);
                            }
                        }
                        drop(client_transport);
                        if exit_on_done {
                            tokio::time::sleep(Duration::from_secs(1)).await;
                            std::process::exit(0);
                        }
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
