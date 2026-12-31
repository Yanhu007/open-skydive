//! Tauri v2 desktop shell bootstrap enforcing OS-level zero self-occlusion, non-activating HUD
//! focus hygiene, click-through overlay styles, and Sidecar session control.

pub mod controller;

pub use controller::{
    DesktopCommandHandle, DesktopGoal, DesktopSessionController, DesktopTasks, DesktopUiEvent,
};

/// Applies OS-level screen-capture exclusion to a native window handle so `gpt-6.1-terra`
/// never ingests its own HUD pill, bounding boxes, labels, or ink strokes.
#[cfg(target_os = "windows")]
pub fn enforce_zero_self_occlusion(hwnd: isize) -> Result<(), skydive_platform::PlatformError> {
    skydive_platform::windows::enable_per_monitor_dpi_v2();
    skydive_platform::windows::exclude_hwnd_from_capture(hwnd)
}

/// Applies non-activating topmost HUD styles and capture exclusion on Windows.
#[cfg(target_os = "windows")]
pub fn configure_hud_window(hwnd: isize) -> Result<(), skydive_platform::PlatformError> {
    skydive_platform::windows::enable_per_monitor_dpi_v2();
    skydive_platform::windows::apply_non_activating_hud_styles(hwnd)
}

/// Applies full-screen click-through overlay styles and capture exclusion on Windows.
#[cfg(target_os = "windows")]
pub fn configure_overlay_window(hwnd: isize) -> Result<(), skydive_platform::PlatformError> {
    skydive_platform::windows::enable_per_monitor_dpi_v2();
    skydive_platform::windows::apply_click_through_overlay_styles(hwnd)
}

/// Applies OS-level screen-capture exclusion on macOS (`NSWindowSharingNone` + `CGWindowID`
/// registration).
#[cfg(target_os = "macos")]
pub fn enforce_zero_self_occlusion(
    ns_window_ptr: isize,
) -> Result<(), skydive_platform::PlatformError> {
    skydive_platform::macos::exclude_ns_window_from_capture(ns_window_ptr)
}

/// Applies floating topmost HUD styles and capture exclusion on macOS.
#[cfg(target_os = "macos")]
pub fn configure_hud_window(ns_window_ptr: isize) -> Result<(), skydive_platform::PlatformError> {
    skydive_platform::macos::apply_non_activating_hud_window(ns_window_ptr)
}

/// Applies full-screen click-through overlay styles and capture exclusion on macOS.
#[cfg(target_os = "macos")]
pub fn configure_overlay_window(
    ns_window_ptr: isize,
) -> Result<(), skydive_platform::PlatformError> {
    skydive_platform::macos::apply_click_through_overlay_window(ns_window_ptr)
}

/// Applies OS-level screen-capture exclusion on other targets.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn enforce_zero_self_occlusion(
    _window_id: isize,
) -> Result<(), skydive_platform::PlatformError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use skydive_platform::YieldAction;
    use skydive_proto::{CommandBody, CursorSpeed, ExecutionMode, Point, Rect};
    use skydive_server::ScriptedTurnRunner;

    use super::*;

    #[tokio::test]
    async fn speech_holds_immediately_but_never_resumes_after_manual_takeover() {
        use skydive_proto::ClientEvent;
        let (tasks, mut jobs) = DesktopTasks::new(None);
        tasks.submit("Highlight the label".into(), None).unwrap();
        let job = jobs.recv().await.unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        job.lease.connect(tx);
        let noise = tasks.speech_onset(13).unwrap().unwrap();
        assert_eq!(
            rx.recv().await,
            Some(ClientEvent::VoiceBargeIn {
                speech_start_ntp_ms: 13
            })
        );
        tasks.finish_speech(noise, None).unwrap();
        assert_eq!(rx.recv().await, Some(ClientEvent::SessionResume));
        let interrupted = tasks.speech_onset(20).unwrap().unwrap();
        let _ = rx.recv().await;
        tasks.yield_to_human(YieldAction::AbortDoubleEsc);
        assert_eq!(rx.recv().await, Some(ClientEvent::SessionStop));
        drop(job);
        tasks
            .finish_speech(interrupted, Some(("Press Return".into(), 1000)))
            .unwrap();
        assert!(jobs.try_recv().is_err());
    }

    #[tokio::test]
    async fn stopping_the_mic_mid_correction_leaves_a_resumable_hold() {
        use skydive_proto::ClientEvent;
        let (tasks, mut jobs) = DesktopTasks::new(None);
        let id = tasks.submit("Review the sheet".into(), None).unwrap();
        let job = jobs.recv().await.unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        job.lease.connect(tx);
        let pending = tasks.speech_onset(20).unwrap().unwrap();
        assert!(matches!(
            rx.recv().await,
            Some(ClientEvent::VoiceBargeIn { .. })
        ));
        assert!(tasks.pause("expired").is_err());
        assert!(tasks.stop(Some("expired")).is_err());
        assert!(tasks.speech_is_current(&pending));
        assert_eq!(
            tasks.end_listening(),
            Some(DesktopUiEvent::HumanYield { aborted: false })
        );
        assert_eq!(rx.recv().await, Some(ClientEvent::SessionPause));
        tasks
            .finish_speech(pending, Some(("Stale".into(), 100)))
            .unwrap();
        tasks.resume(&id).unwrap();
        assert_eq!(rx.recv().await, Some(ClientEvent::SessionResume));
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn double_escape_during_initial_capture_precedes_any_host_control() {
        let (tasks, mut jobs) = DesktopTasks::new(None);
        let id = tasks.submit("Review documents".into(), None).unwrap();
        let job = jobs.recv().await.unwrap();
        tasks.yield_to_human(YieldAction::PauseForHuman);
        tasks.yield_to_human(YieldAction::AbortDoubleEsc);
        tasks.yield_to_human(YieldAction::PauseForHuman);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        job.lease.connect(tx);
        assert_eq!(
            rx.recv().await,
            Some(skydive_proto::ClientEvent::SessionStop)
        );
        assert!(tasks.submit("Late steer".into(), Some(&id)).is_err());
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn live_approval_holds_the_batch_and_rejects_stale_decisions() {
        use skydive_proto::{ApprovalScope, ClientEvent, ServerEvent};
        use std::time::Duration;
        let (tasks, mut jobs) = DesktopTasks::new(None);
        let id = tasks.submit("Review the form".into(), None).unwrap();
        let job = jobs.recv().await.unwrap();
        let runner = Arc::new(ScriptedTurnRunner::new(vec![vec![
            CommandBody::Confirm {
                reason: "Continue?".into(),
            },
            CommandBody::Press {
                key: "Enter".into(),
            },
        ]]));
        let controller = DesktopSessionController::spawn_sidecar(&id, runner).await;
        controller
            .submit_instruction(job.text, ExecutionMode::Act, false)
            .await
            .unwrap();
        let mut client = controller.into_transport();
        job.lease.connect(client.control_sender());
        tokio::time::timeout(Duration::from_secs(2), async {
            let check = loop {
                let event = client.recv_event().await.unwrap();
                if let Some(DesktopUiEvent::GuardianPrompt {
                    check_id,
                    once_only,
                    ..
                }) = tasks.on_control(&id, &event)
                {
                    assert!(!once_only);
                    break check_id;
                }
            };
            assert!(tasks.resume(&id).is_err());
            assert!(
                tasks
                    .decide(&id, "old".into(), true, ApprovalScope::Once)
                    .is_err()
            );
            assert!(tasks.yield_to_human(YieldAction::PauseForHuman).is_none());
            tasks
                .decide(&id, check.clone(), true, ApprovalScope::Once)
                .unwrap();
            assert!(tasks.decide(&id, check, true, ApprovalScope::Once).is_err());
            assert!(matches!(client.recv_event().await,
                Some(ServerEvent::ComputerCommands { updates, .. })
                    if matches!(updates[0].command, Some(CommandBody::Confirm { .. }))));
            assert!(matches!(
                client.recv_event().await,
                Some(ServerEvent::TelemetryFrame { .. })
            ));
            tasks.send(&id, ClientEvent::SessionStop).unwrap();
            assert!(matches!(
                client.recv_event().await,
                Some(ServerEvent::SessionClosed { .. })
            ));
        })
        .await
        .expect("the held batch must resume without a second receiver");
    }

    #[tokio::test]
    async fn hud_steers_the_active_task_and_double_escape_invalidates_its_handle() {
        use skydive_proto::ClientEvent;
        let (tasks, mut jobs) = DesktopTasks::new(None);
        let id = tasks.submit("Open editor".into(), None).unwrap();
        let job = jobs.recv().await.unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        job.lease.connect(tx);
        assert!(tasks.submit("Second".into(), None).is_err());
        tasks.yield_to_human(YieldAction::PauseForHuman);
        assert_eq!(rx.recv().await, Some(ClientEvent::SessionPause));
        tasks.submit("Use Notes".into(), Some(&id)).unwrap();
        assert!(
            matches!(rx.recv().await, Some(ClientEvent::InputTextAppend {
            text, steer: true, submission_id, ..
        }) if text == "Use Notes" && submission_id == id)
        );
        assert_eq!(rx.recv().await, Some(ClientEvent::SessionResume));
        tasks.yield_to_human(YieldAction::AbortDoubleEsc);
        assert_eq!(rx.recv().await, Some(ClientEvent::SessionStop));
        drop(job);
        let next = tasks.submit("New task".into(), None).unwrap();
        assert_ne!(next, id);
        assert!(tasks.submit("Late correction".into(), Some(&id)).is_err());
    }

    #[tokio::test]
    async fn desktop_controller_translates_streamed_commands_and_human_yield() {
        let runner = Arc::new(ScriptedTurnRunner::new(vec![vec![
            CommandBody::Label {
                title: "Highlighting chart".to_owned(),
                at: None,
            },
            CommandBody::Move {
                point: Point::new(400.0, 300.0),
            },
            CommandBody::Box {
                rect: Rect::new(100.0, 100.0, 500.0, 400.0),
                color: Some("#22D3EE".to_owned()),
            },
        ]]));

        let mut ctrl = DesktopSessionController::spawn_sidecar("desktop-1", runner).await;
        let sender = ctrl.command_handle();
        sender.set_cursor_speed(CursorSpeed::Fast);
        sender
            .submit_instruction("Highlight chart".to_owned(), ExecutionMode::Guide, false)
            .await
            .unwrap();

        let mut ui_events = Vec::new();
        for _ in 0..5 {
            if let Some(batch) = ctrl.poll_ui_events().await {
                ui_events.extend(batch);
            }
        }

        assert!(ui_events.iter().any(|e| matches!(
            e,
            DesktopUiEvent::StatusLabel { title } if title == "Highlighting chart"
        )));
        assert!(ui_events.iter().any(|e| matches!(
            e,
            DesktopUiEvent::MoveCursor {
                speed: CursorSpeed::Fast,
                ..
            }
        )));
        assert!(
            ui_events
                .iter()
                .any(|e| matches!(e, DesktopUiEvent::OverlayAnnotation { .. }))
        );

        let yield_ev = ctrl
            .handle_yield_action(YieldAction::AbortDoubleEsc)
            .await
            .unwrap();
        assert_eq!(yield_ev, Some(DesktopUiEvent::HumanYield { aborted: true }));
    }
}
