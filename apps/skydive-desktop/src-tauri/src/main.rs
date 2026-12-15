//! Runnable Tauri v2 dual-window desktop shell for `open-skydive`.
//!
//! Launches the non-activating top floating HUD pill (`hud`) and full-screen 60/120 fps
//! click-through GPU annotation overlay (`overlay`), enforcing OS-level zero self-occlusion
//! (`WDA_EXCLUDEFROMCAPTURE` on Windows) and `< 5 ms` physical human input priority.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Arc;

use skydive_copilot::{CopilotResponsesClient, StaticTokenProvider};
use skydive_desktop::{DesktopCommandHandle, DesktopSessionController, DesktopUiEvent};
use skydive_platform::{SyntheticEventTag, YieldAction};
use skydive_proto::{ApprovalScope, CursorSpeed, ExecutionMode, HostAuthLease};
use skydive_server::{CopilotTurnRunner, ScriptedTurnRunner, TurnRunner};
use tauri::{Emitter as _, Manager as _, State};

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

fn main() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("failed to start Tokio runtime");

    let runner = build_runner();
    let mut controller = rt.block_on(DesktopSessionController::spawn_sidecar(
        "desktop-sidecar-1",
        runner,
    ));
    let cmd_handle = controller.command_handle();
    let yield_handle = cmd_handle.clone();
    let tag = SyntheticEventTag::for_current_process();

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
            #[cfg(target_os = "windows")]
            {
                if let Some(hud) = app.get_webview_window("hud")
                    && let Ok(hwnd) = hud.hwnd()
                {
                    let _ = skydive_desktop::configure_hud_window(hwnd.0 as isize);
                }
                if let Some(overlay) = app.get_webview_window("overlay") {
                    let _ = overlay.set_ignore_cursor_events(true);
                    if let Ok(hwnd) = overlay.hwnd() {
                        let _ = skydive_desktop::configure_overlay_window(hwnd.0 as isize);
                    }
                }
            }

            let app_handle_events = app.handle().clone();
            rt.spawn(async move {
                while let Some(batch) = controller.poll_ui_events().await {
                    for ev in batch {
                        let _ = app_handle_events.emit(UI_EVENT_NAME, &ev);
                    }
                }
            });

            #[cfg(target_os = "windows")]
            {
                let app_handle_yield = app.handle().clone();
                let rt_handle = rt.handle().clone();
                if let Ok(monitor) =
                    skydive_platform::windows_hook::Win32PhysicalInputMonitor::start(
                        tag,
                        move |action| {
                            let h = yield_handle.clone();
                            let ah = app_handle_yield.clone();
                            rt_handle.spawn(async move {
                                match action {
                                    YieldAction::IgnoreSynthetic => {}
                                    YieldAction::PauseForHuman => {
                                        let _ = h.pause_session().await;
                                        let _ = ah.emit(
                                            UI_EVENT_NAME,
                                            DesktopUiEvent::HumanYield { aborted: false },
                                        );
                                    }
                                    YieldAction::AbortDoubleEsc => {
                                        let _ = h.stop_session().await;
                                        let _ = ah.emit(
                                            UI_EVENT_NAME,
                                            DesktopUiEvent::HumanYield { aborted: true },
                                        );
                                    }
                                }
                            });
                        },
                    )
                {
                    app.manage(monitor);
                }
            }

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running open-skydive desktop shell");
}
