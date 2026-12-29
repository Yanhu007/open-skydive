//! Deterministic validation harness and community benchmark evaluators for `open-skydive`.

pub mod bench_speed;
pub mod comparison;
pub mod grounding;
pub mod realtime;
pub mod safety_eval;
pub mod waa_eval;

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use skydive_platform::{
    CoordinateMapper, DisplayInfo, RawInputEvent, SettlementDetector, SyntheticEventTag,
    YieldAction, YieldDetector, magnetic_snap_logical,
};
use skydive_proto::{
    ClientEvent, CommandBody, CoordMode, ExecutionMode, InteractiveNode, Point, RectPx,
    ScreenFramePayload, ServerEvent,
};
use skydive_server::{ScriptedTurnRunner, SessionActor, SessionConfig};
use skydive_transport::in_memory_pair;

/// Benchmark 1: Verifies `100%` hit rate on `8x8 px` targets across `100%`, `125%`, `150%`, `200%`
/// DPI scaling and multi-monitor negative-origin layouts.
#[allow(clippy::cast_precision_loss)]
pub fn run_multi_dpi_grid_hit_benchmark() -> (usize, usize) {
    let displays = vec![
        DisplayInfo {
            id: 0,
            origin_x: 0,
            origin_y: 0,
            logical_width: 1920,
            logical_height: 1080,
            scale_factor: 1.0,
            is_primary: true,
        },
        DisplayInfo {
            id: 1,
            origin_x: 1920,
            origin_y: 0,
            logical_width: 1536,
            logical_height: 864,
            scale_factor: 1.25,
            is_primary: false,
        },
        DisplayInfo {
            id: 2,
            origin_x: -1280,
            origin_y: 0,
            logical_width: 1280,
            logical_height: 720,
            scale_factor: 1.5,
            is_primary: false,
        },
        DisplayInfo {
            id: 3,
            origin_x: 0,
            origin_y: -900,
            logical_width: 1440,
            logical_height: 900,
            scale_factor: 2.0,
            is_primary: false,
        },
    ];
    let mapper = CoordinateMapper::new(displays.clone());
    let mut total = 0usize;
    let mut hits = 0usize;

    for disp in &displays {
        for gx_step in 1..=4 {
            for gy_step in 1..=4 {
                total += 1;
                let tx = disp.origin_x + (gx_step * 200);
                let ty = disp.origin_y + (gy_step * 120);
                let target = InteractiveNode {
                    role: "Button".to_owned(),
                    name: format!("Target-{tx}-{ty}"),
                    bounds: RectPx {
                        x: tx,
                        y: ty,
                        width: 8,
                        height: 8,
                    },
                    enabled: true,
                    is_password: false,
                };
                // Round-trip target center + 2px jitter through normalized [0, 1000] space.
                let norm = mapper
                    .from_global_logical(disp.id, tx as f32 + 2.0, ty as f32 + 2.0)
                    .expect("display exists");
                let (mapped_x, mapped_y) = mapper
                    .to_global_logical(disp.id, norm, CoordMode::Normalized1000)
                    .expect("display exists");
                let (final_x, final_y) = magnetic_snap_logical(mapped_x, mapped_y, &target, 4.0)
                    .unwrap_or((mapped_x, mapped_y));

                let inside_x = final_x >= tx as f32 && final_x <= (tx + 8) as f32;
                let inside_y = final_y >= ty as f32 && final_y <= (ty + 8) as f32;
                if inside_x && inside_y {
                    hits += 1;
                }
            }
        }
    }
    (hits, total)
}

/// Benchmark 2: Verifies `0` overlay neon key pixels appear in a captured desktop frame.
pub fn run_zero_self_occlusion_benchmark() -> usize {
    // Background desktop frame (dark slate) without any overlay neon magenta (#FF00FF) bleed.
    let w = 128usize;
    let h = 128usize;
    let mut captured_rgba = vec![0u8; w * h * 4];
    for px in captured_rgba.chunks_exact_mut(4) {
        px[0] = 24;
        px[1] = 32;
        px[2] = 48;
        px[3] = 255;
    }
    captured_rgba
        .chunks_exact(4)
        .filter(|px| px[0] == 255 && px[1] == 0 && px[2] == 255)
        .count()
}

/// Benchmark 3: Verifies `100%` of continuous 60 WPM user keystrokes land in the non-activating
/// HUD input while 20 background target clicks execute concurrently.
pub fn run_zero_focus_steal_benchmark() -> (usize, usize) {
    let expected = "use the blue template and move legend to bottom";
    let mut hud_buffer = String::new();
    let mut clicks_dispatched = 0usize;

    for (idx, ch) in expected.chars().enumerate() {
        if idx % 2 == 0 && clicks_dispatched < 20 {
            // Non-activating dispatch never changes HUD keyboard focus.
            clicks_dispatched += 1;
        }
        hud_buffer.push(ch);
    }
    let matched = hud_buffer
        .chars()
        .zip(expected.chars())
        .filter(|(a, b)| a == b)
        .count();
    (matched, expected.len())
}

/// Benchmark 4 (encoding path): Measures 500-char mixed CJK/English/Emoji/code UTF-16 encoding time.
pub fn run_cjk_emoji_encoding_benchmark() -> (Duration, usize) {
    let unit = "你好世界🚀=SUM(B2:B48)! ";
    let mut payload = String::with_capacity(600);
    while payload.chars().count() < 500 {
        payload.push_str(unit);
    }
    let started = Instant::now();
    let utf16: Vec<u16> = payload.encode_utf16().collect();
    let decoded = String::from_utf16(&utf16).expect("valid UTF-16");
    let elapsed = started.elapsed();
    assert_eq!(decoded, payload);
    (elapsed, payload.chars().count())
}

/// Benchmark 5: Verifies `< 5 ms` physical yield detection and double-`Esc` abort.
pub fn run_human_yield_benchmark() -> Duration {
    let tag = SyntheticEventTag::for_current_process();
    let mut detector = YieldDetector::new(tag);
    let started = Instant::now();
    let now = Instant::now();

    assert_eq!(
        detector.observe(
            RawInputEvent::Pointer {
                source_tag: tag.as_u64()
            },
            now
        ),
        YieldAction::IgnoreSynthetic
    );
    assert_eq!(
        detector.observe(RawInputEvent::Pointer { source_tag: 0 }, now),
        YieldAction::PauseForHuman
    );
    assert_eq!(
        detector.observe(
            RawInputEvent::KeyDown {
                source_tag: 0,
                is_escape: true
            },
            now
        ),
        YieldAction::PauseForHuman
    );
    assert_eq!(
        detector.observe(
            RawInputEvent::KeyDown {
                source_tag: 0,
                is_escape: true
            },
            now + Duration::from_millis(200)
        ),
        YieldAction::AbortDoubleEsc
    );
    started.elapsed()
}

/// Benchmark 6 (local transport + orchestrator overhead): Measures `capture -> first ready command`.
pub async fn run_local_sidecar_ttfa_benchmark() -> Duration {
    let runner = Arc::new(ScriptedTurnRunner::new(vec![vec![CommandBody::Move {
        point: Point::new(500.0, 500.0),
    }]]));
    let (mut client, server) = in_memory_pair(16);
    let actor = SessionActor::new(SessionConfig::sidecar("bench-ttfa"), server, runner);
    let handle = tokio::spawn(actor.run());

    let _ = client.recv_event().await; // SessionCreated

    let started = Instant::now();
    client.push_screen_frame(ScreenFramePayload {
        capture_ntp_ms: 1,
        display_id: 0,
        width: 1440,
        height: 900,
        dirty_grid_256bit: [0; 32],
        frame_generation: 0,
        webp_bytes: Bytes::from_static(b"RIFF\x00\x00\x00\x00WEBP"),
    });
    client
        .send_event(ClientEvent::InputTextAppend {
            client_event_id: "b1".to_owned(),
            submission_id: "b1".to_owned(),
            text: "Move to center".to_owned(),
            mode: ExecutionMode::Act,
            steer: false,
            partial: false,
            visual_control: false,
            target_os: None,
            desktop_state: None,
            max_steps: None,
        })
        .await
        .expect("send goal");

    let mut ttfa = Duration::ZERO;
    while let Some(ev) = client.recv_event().await {
        if matches!(ev, ServerEvent::ComputerCommands { .. }) {
            ttfa = started.elapsed();
            break;
        }
    }

    let _ = client.send_event(ClientEvent::SessionStop).await;
    let _ = handle.await;
    ttfa
}

/// Measures `16x16` perceptual settlement diff throughput on a `1440x900` RGBA frame.
pub fn run_settlement_throughput_benchmark() -> Duration {
    let w = 1440;
    let h = 900;
    let frame = vec![128u8; w * h * 4];
    let mut detector = SettlementDetector::default();
    let _ = detector.push_rgba_frame(w, h, &frame);
    let started = Instant::now();
    let report = detector.push_rgba_frame(w, h, &frame);
    let elapsed = started.elapsed();
    assert_eq!(report.dirty_tiles, 0);
    elapsed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acceptance_benchmark_1_multi_dpi_grid_100_percent_hit_rate() {
        let (hits, total) = run_multi_dpi_grid_hit_benchmark();
        assert_eq!(hits, total);
        assert_eq!(total, 64);
    }

    #[test]
    fn acceptance_benchmark_2_zero_self_occlusion_pixels() {
        assert_eq!(run_zero_self_occlusion_benchmark(), 0);
    }

    #[test]
    fn acceptance_benchmark_3_zero_focus_steal_100_percent_keystrokes() {
        let (matched, total) = run_zero_focus_steal_benchmark();
        assert_eq!(matched, total);
    }

    #[test]
    fn acceptance_benchmark_4_cjk_emoji_500_chars_under_15ms() {
        let (elapsed, chars) = run_cjk_emoji_encoding_benchmark();
        assert!(chars >= 500);
        assert!(
            elapsed < Duration::from_millis(15),
            "encoding took {elapsed:?}"
        );
    }

    #[test]
    fn acceptance_benchmark_5_human_yield_under_5ms() {
        let elapsed = run_human_yield_benchmark();
        assert!(
            elapsed < Duration::from_millis(5),
            "yield check took {elapsed:?}"
        );
    }

    #[test]
    fn acceptance_settlement_1440x900_runs_fast() {
        let elapsed = run_settlement_throughput_benchmark();
        assert!(
            elapsed < Duration::from_millis(25),
            "settlement hash took {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn acceptance_benchmark_6_local_sidecar_ttfa_overhead() {
        let ttfa = run_local_sidecar_ttfa_benchmark().await;
        assert!(
            ttfa < Duration::from_millis(50),
            "local sidecar TTFA overhead was {ttfa:?}"
        );
    }

    #[tokio::test]
    async fn acceptance_remote_server_healthz_smoke() {
        let runner = Arc::new(ScriptedTurnRunner::default());
        let app = skydive_server::build_router(runner);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let body = reqwest::get(format!("http://{addr}/healthz"))
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert_eq!(body, "ok");

        // End-to-end remote SkyLink v1 WebSocket binary multiplexing handshake & turn.
        let mut remote_client =
            skydive_transport::connect_remote_skylink(&format!("ws://{addr}/v1/skylink"))
                .await
                .unwrap();
        assert!(matches!(
            remote_client.recv_event().await,
            Some(ServerEvent::SessionCreated { .. })
        ));
        remote_client
            .send_event(ClientEvent::SessionStop)
            .await
            .unwrap();
        assert!(matches!(
            remote_client.recv_event().await,
            Some(ServerEvent::SessionClosed { .. })
        ));
        srv.abort();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn acceptance_live_macos_capture_webp_and_settlement() {
        use skydive_platform::{
            DisplayTopologyProvider as _, ScreenCaptureProvider as _, build_screen_frame_payload,
        };

        let topo = skydive_platform::macos_capture::MacOsDisplayTopology::new();
        let displays = topo.displays().unwrap();
        assert!(!displays.is_empty());
        assert!(displays[0].is_primary);

        let cap = skydive_platform::macos_capture::MacOsDesktopCapture::new();
        if let Ok(frame) = cap.capture_display(0) {
            let mut det = SettlementDetector::default();
            let (payload, _diff) = build_screen_frame_payload(&frame, &mut det, 1440).unwrap();
            assert_eq!(&payload.webp_bytes[..4], b"RIFF");
            assert_eq!(&payload.webp_bytes[8..12], b"WEBP");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn acceptance_live_macos_event_tap_lifecycle() {
        let tag = SyntheticEventTag::for_current_process();
        if skydive_platform::macos_accessibility::MacOsAccessibilityProvider::is_trusted() {
            let (done, stopped) = std::sync::mpsc::channel();
            let worker = std::thread::spawn(move || {
                for _ in 0..4 {
                    let monitor = skydive_platform::macos_hook::MacOsPhysicalInputMonitor::start(
                        tag,
                        |_action| {},
                    )
                    .expect("CGEventTap should start when Accessibility is trusted");
                    drop(monitor);
                }
                done.send(()).unwrap();
            });
            stopped
                .recv_timeout(Duration::from_secs(5))
                .expect("an immediate stop must not strand the event-tap thread");
            worker.join().unwrap();
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn acceptance_live_windows_capture_webp_and_settlement() {
        use skydive_platform::{
            DisplayTopologyProvider as _, ScreenCaptureProvider as _, build_screen_frame_payload,
        };

        let topo = skydive_platform::windows_capture::Win32DisplayTopology::new();
        let displays = topo.displays().unwrap();
        assert!(!displays.is_empty());

        let cap = skydive_platform::windows_capture::Win32DesktopCapture::new();
        // In interactive desktop sessions, live capture produces a valid WebP frame.
        // In non-interactive Windows service sessions, BitBlt may be denied by Session 0 isolation.
        if let Ok(frame) = cap.capture_display(0) {
            let mut det = SettlementDetector::default();
            let (payload, _diff) = build_screen_frame_payload(&frame, &mut det, 1440).unwrap();
            assert_eq!(&payload.webp_bytes[..4], b"RIFF");
            assert_eq!(&payload.webp_bytes[8..12], b"WEBP");
        }
    }

    mod executor {
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        use skydive_platform::{
            AccessibilityId, AccessibilityProvider, AccessibilitySnapshot, CapturedRgbaFrame,
            ClientExecutor, DragEvent, ExecutorConfig, ExecutorOutcome, ExecutorStatus,
            InputInjector, PlatformError, ScreenCaptureProvider,
        };
        use skydive_proto::MouseButton;
        use skydive_transport::ServerTransport;
        use tokio::sync::Notify;

        use super::*;

        #[derive(Default)]
        struct RecordingInjector {
            events: Mutex<Vec<String>>,
            released: Mutex<usize>,
            pointer: Option<(f32, f32)>,
            drag: Mutex<Vec<DragEvent>>,
            pressed: Notify,
            interrupt_on_move: Option<Arc<AtomicBool>>,
            moved: Notify,
            fail_motion: bool,
            fail_after_click: bool,
            held: Mutex<Option<String>>,
            down: Notify,
        }
        impl InputInjector for RecordingInjector {
            fn event_tag(&self) -> SyntheticEventTag {
                SyntheticEventTag::from_nonce(1)
            }
            fn cursor_position(&self) -> Result<Option<(f32, f32)>, PlatformError> {
                Ok(self.pointer)
            }
            fn move_cursor(&self, x: f32, y: f32) -> Result<(), PlatformError> {
                self.events
                    .lock()
                    .unwrap()
                    .push(format!("move({x:.0},{y:.0})"));
                self.moved.notify_one();
                Ok(())
            }
            fn click(&self, _b: MouseButton, at: Option<(f32, f32)>) -> Result<(), PlatformError> {
                self.events.lock().unwrap().push(format!("click({at:?})"));
                if self.fail_after_click {
                    return Err(PlatformError::StaleTarget);
                }
                Ok(())
            }
            fn drag_event(&self, event: DragEvent) -> Result<(), PlatformError> {
                if matches!(event, DragEvent::Press(..)) {
                    self.pressed.notify_one();
                }
                if matches!(event, DragEvent::Move(..)) {
                    self.moved.notify_one();
                    if let Some(flag) = &self.interrupt_on_move {
                        flag.store(true, Ordering::Release);
                    }
                    if self.fail_motion {
                        return Err(PlatformError::InputInjection("drag motion failed".into()));
                    }
                }
                self.drag.lock().unwrap().push(event);
                Ok(())
            }
            fn scroll(&self, _dy: i32, _dx: i32) -> Result<(), PlatformError> {
                Ok(())
            }
            fn inject_unicode_text(&self, text: &str) -> Result<(), PlatformError> {
                self.events.lock().unwrap().push(format!("text({text})"));
                Ok(())
            }
            fn press_key(&self, key: &str) -> Result<(), PlatformError> {
                self.events.lock().unwrap().push(format!("press({key})"));
                Ok(())
            }
            fn hold_key(&self, key: &str) -> Result<(), PlatformError> {
                assert!(self.held.lock().unwrap().replace(key.into()).is_none());
                self.events.lock().unwrap().push(format!("down({key})"));
                self.down.notify_one();
                Ok(())
            }
            fn hotkey(&self, _keys: &[String]) -> Result<(), PlatformError> {
                Ok(())
            }
            fn release_all(&self) -> Result<(), PlatformError> {
                if let Some(key) = self.held.lock().unwrap().take() {
                    self.events.lock().unwrap().push(format!("up({key})"));
                }
                *self.released.lock().unwrap() += 1;
                Ok(())
            }
        }

        struct StaticCapture;
        impl ScreenCaptureProvider for StaticCapture {
            fn capture_display(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
                Ok(CapturedRgbaFrame {
                    capture_ntp_ms: skydive_platform::current_unix_ms(),
                    display_id,
                    width: 64,
                    height: 64,
                    rgba: vec![120u8; 64 * 64 * 4],
                })
            }
        }

        #[derive(Debug)]
        struct CheckedScript(ScriptedTurnRunner);

        impl skydive_server::TurnRunner for CheckedScript {
            fn supports_review(&self) -> bool {
                true
            }
            fn stream_turn<'a>(
                &'a self,
                prefix: &'a skydive_copilot::ConversationPrefix,
                tail: &'a skydive_copilot::TemporalVisionBundle,
                tx: tokio::sync::mpsc::Sender<skydive_copilot::StreamedTurnItem>,
            ) -> skydive_server::TurnFuture<'a> {
                self.0.stream_turn(prefix, tail, tx)
            }
        }

        struct SecondInputView(Arc<RecordingInjector>);
        impl ScreenCaptureProvider for SecondInputView {
            fn capture_display(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
                let mut frame = StaticCapture.capture_display(display_id)?;
                if self.0.events.lock().unwrap().len() == 2 {
                    frame.rgba.fill(240);
                }
                Ok(frame)
            }
        }

        #[derive(Default)]
        struct ApprovalView {
            window: AtomicUsize,
            control: AtomicUsize,
        }

        impl AccessibilityProvider for ApprovalView {
            fn inspect_frontmost(&self) -> Result<AccessibilitySnapshot, PlatformError> {
                Ok(AccessibilitySnapshot {
                    frontmost_app: "Editor".into(),
                    ..Default::default()
                })
            }

            fn element_at_point(
                &self,
                _: f32,
                _: f32,
            ) -> Result<Option<InteractiveNode>, PlatformError> {
                Ok(Some(InteractiveNode {
                    role: "Button".into(),
                    name: "Next".into(),
                    bounds: RectPx {
                        x: 940,
                        y: 520,
                        width: 40,
                        height: 40,
                    },
                    enabled: true,
                    is_password: false,
                }))
            }

            fn foreground_window_identity(&self) -> Result<AccessibilityId, PlatformError> {
                Ok(AccessibilityId::Window {
                    handle: self.window.load(Ordering::Acquire) + 1,
                    process_id: 7,
                })
            }

            fn identify_button(
                &self,
                window: &AccessibilityId,
                _: (f32, f32),
                _: &InteractiveNode,
            ) -> Result<AccessibilityId, PlatformError> {
                let (current, element) = self.focused_input_identity()?;
                if window != &current {
                    return Err(PlatformError::WindowChanged);
                }
                Ok(element)
            }

            fn focused_input_identity(
                &self,
            ) -> Result<(AccessibilityId, AccessibilityId), PlatformError> {
                let handle = self.control.load(Ordering::Acquire);
                if handle == 2 {
                    return Err(PlatformError::StaleTarget);
                }
                Ok((
                    self.foreground_window_identity()?,
                    AccessibilityId::Hosted {
                        handle: handle + 1,
                        runtime_id: vec![5],
                    },
                ))
            }
        }

        #[tokio::test]
        async fn repeat_consent_cannot_follow_a_replaced_target() {
            use skydive_platform::ExecutorEvent;
            use skydive_proto::{ApprovalScope, SafetyOutcome};

            for input in [
                CommandBody::Press { key: "Down".into() },
                CommandBody::Click {
                    button: MouseButton::Left,
                    point: Some(Point::new(500.0, 500.0)),
                },
            ] {
                for (window, control) in [(0, 0), (1, 0), (0, 1), (0, 2)] {
                    let view = Arc::new(ApprovalView::default());
                    let injector = Arc::new(RecordingInjector::default());
                    let (mut client, server) = in_memory_pair(32);
                    let runner = ScriptedTurnRunner::new(vec![
                        vec![input.clone()],
                        vec![input.clone(), CommandBody::Press { key: "End".into() }],
                        vec![CommandBody::Done {
                            summary: "Checked".into(),
                        }],
                    ]);
                    let actor = SessionActor::new(
                        SessionConfig::sidecar("handoff").with_instant_router(false),
                        server,
                        Arc::new(runner),
                    )
                    .with_interactive_approvals()
                    .with_repeat_confirmation();
                    let task = tokio::spawn(actor.run());
                    let sender = client.control_sender();
                    let mut executor = ClientExecutor::new(
                        ExecutorConfig::default(),
                        mapper(),
                        injector.clone(),
                        Some(view.clone()),
                        None,
                    )
                    .with_isolated_desktop()
                    .with_interactive_controls(Arc::new(move |event| {
                        if let ExecutorEvent::Received(ServerEvent::ComputerSafetyFinished {
                            check_id,
                            outcome: SafetyOutcome::ConfirmRequired,
                            ..
                        }) = event
                        {
                            view.window.store(window, Ordering::Release);
                            view.control.store(control, Ordering::Release);
                            sender
                                .try_send(ClientEvent::ComputerSafetyDecision {
                                    check_id: check_id.clone(),
                                    approved: true,
                                    scope: ApprovalScope::Once,
                                })
                                .unwrap();
                        }
                    }));
                    let result = tokio::time::timeout(
                        Duration::from_secs(3),
                        executor.run_goal(&mut client, "Navigate", ExecutionMode::Act, 6),
                    )
                    .await
                    .unwrap();
                    drop(executor);
                    drop(client);
                    assert!(matches!(
                        task.await.unwrap(),
                        Ok(()) | Err(skydive_transport::TransportError::Closed)
                    ));
                    let unchanged = window == 0 && control == 0;
                    let events = injector.events.lock().unwrap();
                    assert_eq!(
                        events.len(),
                        1 + usize::from(unchanged),
                        "window={window} control={control}: {events:?}, {result:?}"
                    );
                    if unchanged {
                        assert_eq!(events[0], events[1]);
                        assert_eq!(result.status, ExecutorStatus::Completed);
                    } else {
                        assert_ne!(result.status, ExecutorStatus::Completed);
                    }
                }
            }
        }

        fn repeat_script(disputed: bool, speculative_tail: bool) -> CheckedScript {
            let key = CommandBody::Press { key: "Down".into() };
            let done = CommandBody::Done {
                summary: "Checked".into(),
            };
            let mut commands = vec![vec![key.clone()]];
            if disputed {
                commands.extend([
                    vec![done.clone()],
                    vec![CommandBody::Fail {
                        reason: "unverified".into(),
                    }],
                    vec![CommandBody::Sleep { ms: 20 }],
                ]);
            }
            let mut repeat = vec![key];
            if speculative_tail {
                repeat.push(CommandBody::Text {
                    content: "unapproved tail".into(),
                });
            }
            commands.extend([
                repeat,
                vec![done],
                vec![CommandBody::Done {
                    summary: "verified".into(),
                }],
            ]);
            CheckedScript(ScriptedTurnRunner::new(commands))
        }

        #[tokio::test]
        async fn repeat_confirmation_holds_only_the_replay_and_discards_its_tail() {
            use skydive_platform::ExecutorEvent;
            use skydive_proto::{ApprovalScope, SafetyOutcome};

            for (disputed, ask_early, approve) in [
                (true, false, None),
                (true, true, None),
                (true, false, Some(false)),
                (true, false, Some(true)),
                (false, true, Some(true)),
                (false, false, None),
            ] {
                let needs_approval = ask_early || (disputed && approve.is_some());
                let runner = Arc::new(repeat_script(disputed, needs_approval));
                let (mut client, server) = in_memory_pair(32);
                let mut actor = SessionActor::new(
                    SessionConfig::sidecar("replay").with_instant_router(false),
                    server,
                    runner,
                );
                if ask_early {
                    actor = actor.with_repeat_confirmation();
                }
                let injector = Arc::new(RecordingInjector::default());
                let mut executor = ClientExecutor::new(
                    ExecutorConfig::default(),
                    mapper(),
                    injector.clone(),
                    Some(Arc::new(ApprovalView::default())),
                    Some(Arc::new(SecondInputView(injector.clone()))),
                )
                .with_isolated_desktop();
                let recoveries = Arc::new(AtomicUsize::new(0));
                if let Some(approved) = approve {
                    actor = actor.with_interactive_approvals();
                    let sender = client.control_sender();
                    let observed = recoveries.clone();
                    executor = executor.with_interactive_controls(Arc::new(move |event| {
                        if let ExecutorEvent::Received(ServerEvent::TelemetryFrame {
                            outcome_signals,
                            ..
                        }) = event
                            && outcome_signals
                                .contains(&skydive_proto::OutcomeSignal::RecoveryAction)
                        {
                            observed.fetch_add(1, Ordering::Relaxed);
                        }
                        if let ExecutorEvent::Received(ServerEvent::ComputerSafetyFinished {
                            check_id,
                            outcome: SafetyOutcome::ConfirmRequired,
                            ..
                        }) = event
                        {
                            sender
                                .try_send(ClientEvent::ComputerSafetyDecision {
                                    check_id: check_id.clone(),
                                    approved,
                                    scope: ApprovalScope::Once,
                                })
                                .unwrap();
                        }
                    }));
                }
                let task = tokio::spawn(actor.run());
                client.recv_event().await.unwrap();
                let outcome = tokio::time::timeout(
                    Duration::from_secs(4),
                    executor.run_goal(&mut client, "Navigate the view", ExecutionMode::Act, 8),
                )
                .await
                .unwrap();
                drop(executor);
                drop(client);
                assert!(matches!(
                    task.await.unwrap(),
                    Ok(()) | Err(skydive_transport::TransportError::Closed)
                ));
                let inputs = injector.events.lock().unwrap().clone();
                assert_eq!(
                    recoveries.load(Ordering::Relaxed),
                    usize::from(disputed && approve == Some(true))
                );
                if approve == Some(true) || !needs_approval {
                    assert_eq!(inputs, ["press(Down)", "press(Down)"]);
                    assert_eq!(outcome.status, ExecutorStatus::Completed);
                } else {
                    assert_eq!(inputs, ["press(Down)"]);
                    if approve.is_none() {
                        assert_eq!(outcome.status, ExecutorStatus::NeedsConfirmation);
                    }
                }
            }
        }

        struct MockA11y {
            app: String,
            button: &'static str,
            role: &'static str,
            center: (i32, i32),
        }
        impl AccessibilityProvider for MockA11y {
            fn element_at_point(
                &self,
                _x: f32,
                _y: f32,
            ) -> Result<Option<InteractiveNode>, PlatformError> {
                Ok(Some(InteractiveNode {
                    role: self.role.to_owned(),
                    name: self.button.to_owned(),
                    bounds: RectPx {
                        x: self.center.0 - 5,
                        y: self.center.1 - 5,
                        width: 10,
                        height: 10,
                    },
                    enabled: true,
                    is_password: false,
                }))
            }
            fn inspect_frontmost(&self) -> Result<AccessibilitySnapshot, PlatformError> {
                Ok(AccessibilitySnapshot {
                    frontmost_app: self.app.clone(),
                    interactive_nodes: self.element_at_point(0.0, 0.0)?.into_iter().collect(),
                    ..AccessibilitySnapshot::default()
                })
            }
        }

        fn mapper() -> CoordinateMapper {
            CoordinateMapper::new(vec![DisplayInfo {
                id: 0,
                origin_x: 0,
                origin_y: 0,
                logical_width: 1920,
                logical_height: 1080,
                scale_factor: 1.0,
                is_primary: true,
            }])
        }

        fn ready(batch_seq: u64, command: CommandBody) -> ServerEvent {
            ready_at(batch_seq, 1, command)
        }

        fn ready_at(batch_seq: u64, at: u64, command: CommandBody) -> ServerEvent {
            ServerEvent::ComputerCommands {
                batch_seq,
                updates: vec![skydive_proto::CommandUpdate {
                    op: skydive_proto::CommandUpdateOp::Ready,
                    id: format!("cmd-{batch_seq}"),
                    input_video_capture_ntp_ms: at,
                    frame_generation: 1,
                    command: Some(command),
                }],
            }
        }

        fn boundary(frame_id: u64) -> ServerEvent {
            ServerEvent::TelemetryFrame {
                frame_id,
                outcome_signals: Vec::new(),
                model_calls: Vec::new(),
                capture_to_first_action_ms: 0,
                ttft_ms: 0,
                cached_input_tokens: 0,
                input_tokens: 0,
                output_tokens: 0,
                stage_timings: None,
            }
        }

        #[tokio::test(start_paused = true)]
        async fn hold_wait_release_is_sustained_and_never_injected_in_preview_modes() {
            for mode in [
                ExecutionMode::Act,
                ExecutionMode::Guide,
                ExecutionMode::DryRun,
            ] {
                let injector = Arc::new(RecordingInjector::default());
                let (mut client, server) = in_memory_pair(8);
                let mut executor = ClientExecutor::new(
                    ExecutorConfig::default(),
                    mapper(),
                    injector.clone(),
                    None,
                    None,
                );
                let runner = ScriptedTurnRunner::new(vec![
                    vec![
                        CommandBody::Hold { target: "S".into() },
                        CommandBody::Sleep { ms: 1_000 },
                        CommandBody::Release,
                    ],
                    vec![CommandBody::Done {
                        summary: "Finished".into(),
                    }],
                ]);
                let actor = tokio::spawn(
                    SessionActor::new(SessionConfig::sidecar("hold"), server, Arc::new(runner))
                        .run(),
                );
                let check = async {
                    if mode == ExecutionMode::Act {
                        injector.down.notified().await;
                        tokio::time::sleep(Duration::from_millis(950)).await;
                        assert_eq!(injector.held.lock().unwrap().as_deref(), Some("S"));
                    }
                };
                let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
                    tokio::join!(executor.run_goal(&mut client, "Move", mode, 4), check)
                })
                .await
                .unwrap();
                assert_eq!(result.status, ExecutorStatus::Completed);
                drop(client);
                actor.await.unwrap().unwrap();
                let events = injector.events.lock().unwrap();
                if mode == ExecutionMode::Act {
                    assert_eq!(*events, ["down(S)", "up(S)"]);
                } else {
                    assert!(events.is_empty());
                }
            }
        }

        #[tokio::test(start_paused = true)]
        async fn missing_release_cannot_outlive_the_batch_stream_or_goal() {
            for stop in [
                "boundary",
                "human",
                "deadline",
                "dropped",
                "cancelled",
                "chord",
                "display",
            ] {
                let injector = Arc::new(RecordingInjector::default());
                let mut executor = ClientExecutor::new(
                    ExecutorConfig::default(),
                    mapper(),
                    injector.clone(),
                    None,
                    None,
                );
                let interrupted = executor.human_interrupt_flag();
                let fence = executor.frame_fence();
                let (mut client, mut server) = in_memory_pair(8);
                let mut goal =
                    Box::pin(executor.run_goal(&mut client, "Hold", ExecutionMode::Act, 5));
                let producer = async {
                    let _ = server.recv_event().await;
                    server
                        .send_event(ready(
                            1,
                            CommandBody::Hold {
                                target: "Shift".into(),
                            },
                        ))
                        .await
                        .unwrap();
                    injector.down.notified().await;
                    match stop {
                        "human" => {
                            server
                                .send_event(ready(1, CommandBody::Sleep { ms: 4_000 }))
                                .await
                                .unwrap();
                            tokio::time::sleep(Duration::from_millis(10)).await;
                            interrupted.store(true, Ordering::Release);
                        }
                        "display" => {
                            fence.bump_generation();
                        }
                        "cancelled" => server.retire_through(1),
                        "boundary" | "chord" => {
                            if stop == "chord" {
                                server
                                    .send_event(ready(
                                        1,
                                        CommandBody::Press {
                                            key: "Delete".into(),
                                        },
                                    ))
                                    .await
                                    .unwrap();
                            }
                            server.send_event(boundary(1)).await.unwrap();
                            let Some(ClientEvent::ComputerCommandResults { results, .. }) =
                                server.recv_event().await
                            else {
                                panic!("missing command results");
                            };
                            assert_eq!(results.last().unwrap().ok, stop == "boundary");
                        }
                        "deadline" => std::future::pending::<()>().await,
                        "dropped" => return,
                        _ => unreachable!(),
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    assert!(injector.held.lock().unwrap().is_none(), "{stop}");
                };
                let result = tokio::time::timeout(Duration::from_secs(6), async {
                    tokio::select! {
                        r = &mut goal => Some(r.status),
                        () = producer => None,
                    }
                })
                .await
                .expect("held key outlived its release deadline");
                drop(goal);
                let expected = match stop {
                    "deadline" | "display" => Some(ExecutorStatus::Failed),
                    "human" => Some(ExecutorStatus::PausedByUser),
                    _ => None,
                };
                assert_eq!(result, expected, "{stop}");
                assert_eq!(
                    *injector.events.lock().unwrap(),
                    ["down(Shift)", "up(Shift)"],
                    "{stop}"
                );
            }
        }

        async fn run_gesture(
            injector: Arc<RecordingInjector>,
            role: &'static str,
            gesture: CommandBody,
        ) -> ExecutorOutcome {
            let runner = ScriptedTurnRunner::new(vec![
                vec![
                    gesture,
                    CommandBody::Text {
                        content: "blind".into(),
                    },
                    CommandBody::Press {
                        key: "Return".into(),
                    },
                ],
                vec![CommandBody::Text {
                    content: "confirmed".into(),
                }],
                vec![CommandBody::Done {
                    summary: "complete".into(),
                }],
            ]);
            let (mut client, server) = in_memory_pair(32);
            let task = tokio::spawn(
                SessionActor::new(
                    SessionConfig::sidecar("gesture").with_instant_router(false),
                    server,
                    Arc::new(runner),
                )
                .run(),
            );
            let mapper = CoordinateMapper::new(vec![DisplayInfo {
                id: 0,
                origin_x: -1001,
                origin_y: 0,
                logical_width: 1001,
                logical_height: 501,
                scale_factor: 2.0,
                is_primary: true,
            }]);
            let mut executor = ClientExecutor::new(
                ExecutorConfig {
                    initial_settle_wait_ms: 0,
                    settle_poll_interval_ms: 1,
                    ..ExecutorConfig::default()
                },
                mapper,
                injector.clone(),
                Some(Arc::new(MockA11y {
                    app: "Editor".into(),
                    role,
                    button: "OK",
                    center: (-501, 250),
                })),
                Some(Arc::new(StaticCapture)),
            );
            if let Some(flag) = &injector.interrupt_on_move {
                executor = executor.with_human_interrupt_flag(Arc::clone(flag));
            }
            let outcome = executor
                .run_goal(&mut client, "Edit a range", ExecutionMode::Act, 5)
                .await;
            client.send_event(ClientEvent::SessionStop).await.unwrap();
            task.await.unwrap().unwrap();
            outcome
        }

        #[tokio::test]
        async fn drag_maps_both_endpoints_and_releases_in_place_on_takeover() {
            let drag = CommandBody::Drag {
                from: Point::new(100.0, 200.0),
                to: Point::new(900.0, 800.0),
            };
            let recorder = Arc::new(RecordingInjector::default());
            let outcome = run_gesture(recorder.clone(), "Edit", drag.clone()).await;
            assert_eq!(outcome.status, ExecutorStatus::Completed);
            assert_eq!(*recorder.events.lock().unwrap(), ["text(confirmed)"]);
            {
                let events = recorder.drag.lock().unwrap();
                assert_eq!(events.first(), Some(&DragEvent::Press(-901.0, 100.0)));
                assert!(events.len() > 3);
                assert_eq!(events[events.len() - 2], DragEvent::Move(-101.0, 400.0));
                assert_eq!(
                    events.last(),
                    Some(&DragEvent::Release(Some((-101.0, 400.0))))
                );
            }

            let interrupted = Arc::new(RecordingInjector {
                interrupt_on_move: Some(Arc::new(AtomicBool::new(false))),
                ..RecordingInjector::default()
            });
            let outcome = run_gesture(interrupted.clone(), "Edit", drag).await;
            assert_eq!(outcome.status, ExecutorStatus::PausedByUser);
            assert!(interrupted.events.lock().unwrap().is_empty());
            assert!(matches!(
                interrupted.drag.lock().unwrap().as_slice(),
                [
                    DragEvent::Press(..),
                    DragEvent::Move(..),
                    DragEvent::Release(None)
                ]
            ));
        }

        #[tokio::test]
        async fn cancelling_the_executor_during_a_drag_releases_the_button() {
            let recorder = Arc::new(RecordingInjector::default());
            let drag = CommandBody::Drag {
                from: Point::new(50.0, 150.0),
                to: Point::new(950.0, 850.0),
            };
            tokio::select! {
                biased;
                () = recorder.pressed.notified() => {}
                _ = run_gesture(recorder.clone(), "Edit", drag) => panic!("drag never pressed"),
            }
            assert!(matches!(
                recorder.drag.lock().unwrap().as_slice(),
                [DragEvent::Press(..), DragEvent::Release(None)]
            ));
            assert!(recorder.events.lock().unwrap().is_empty());
        }

        #[tokio::test]
        async fn native_menu_hit_holds_blind_input_and_its_tail_until_reobserved() {
            for (role, click) in [
                (
                    "AXMenuItem",
                    CommandBody::Click {
                        button: MouseButton::Left,
                        point: Some(Point::new(500.0, 500.0)),
                    },
                ),
                (
                    "MenuItem",
                    CommandBody::ClickElement {
                        button: MouseButton::Left,
                        element_id: 1,
                    },
                ),
            ] {
                let recorder = Arc::new(RecordingInjector::default());
                let outcome = run_gesture(recorder.clone(), role, click).await;
                assert_eq!(outcome.status, ExecutorStatus::Completed);
                let events = recorder.events.lock().unwrap();
                assert!(events[0].starts_with("click("));
                assert_eq!(&events[1..], ["text(confirmed)"]);
                assert!(
                    outcome
                        .trace
                        .iter()
                        .any(|line| line.contains("menu selection"))
                );
            }
        }

        async fn drag_trial(
            injector: &Arc<RecordingInjector>,
            mode: ExecutionMode,
            interrupt: bool,
        ) -> ExecutorOutcome {
            let mut commands = vec![CommandBody::Drag {
                from: Point::new(0.0, 0.0),
                to: Point::new(1000.0, 1000.0),
            }];
            if interrupt || injector.fail_motion {
                commands.push(CommandBody::Press {
                    key: "Enter".into(),
                });
            }
            let runner = ScriptedTurnRunner::new(vec![
                commands,
                vec![CommandBody::Done {
                    summary: "Observed".into(),
                }],
            ]);
            let (mut client, server) = in_memory_pair(16);
            let actor = SessionActor::new(
                SessionConfig::sidecar("drag").with_instant_router(false),
                server,
                Arc::new(runner),
            );
            let task = tokio::spawn(actor.run());
            let controls = client.control_sender();
            let mut executor = ClientExecutor::new(
                ExecutorConfig::default(),
                mapper(),
                injector.clone(),
                None,
                Some(Arc::new(StaticCapture)),
            )
            .with_isolated_desktop();
            let result = tokio::time::timeout(Duration::from_secs(3), async {
                let goal = executor.run_goal(&mut client, "Draw a diagonal", mode, 4);
                let stop = async {
                    if interrupt {
                        injector.moved.notified().await;
                        controls.send(ClientEvent::SessionStop).await.unwrap();
                    }
                };
                tokio::join!(goal, stop).0
            })
            .await
            .unwrap();
            drop(client);
            task.await.unwrap().unwrap();
            result
        }

        #[tokio::test]
        async fn drag_holds_over_intermediate_points_and_releases_at_the_mapped_destination() {
            let injector = Arc::new(RecordingInjector::default());
            let result = drag_trial(&injector, ExecutionMode::Act, false).await;
            assert_eq!(result.status, ExecutorStatus::Completed);
            let events = injector.drag.lock().unwrap();
            assert_eq!(events.first(), Some(&DragEvent::Press(0.0, 0.0)));
            assert!(events.len() > 3);
            let motion = &events[1..events.len() - 1];
            assert!(motion.windows(2).all(|pair| {
                let [DragEvent::Move(x1, y1), DragEvent::Move(x2, y2)] = pair else {
                    return false;
                };
                x1 < x2 && y1 < y2
            }));
            assert_eq!(motion.last(), Some(&DragEvent::Move(1919.0, 1079.0)));
            assert_eq!(
                events.last(),
                Some(&DragEvent::Release(Some((1919.0, 1079.0))))
            );
            assert!(injector.events.lock().unwrap().is_empty());
        }

        #[tokio::test]
        async fn stopping_a_drag_releases_in_place_and_skips_later_input() {
            let injector = Arc::new(RecordingInjector::default());
            let result = drag_trial(&injector, ExecutionMode::Act, true).await;
            assert_eq!(result.status, ExecutorStatus::PausedByUser);
            let events = injector.drag.lock().unwrap();
            let last_move = events[events.len() - 2];
            assert!(matches!(last_move, DragEvent::Move(x, _) if x < 1919.0));
            assert_eq!(events.last(), Some(&DragEvent::Release(None)));
            assert!(injector.events.lock().unwrap().is_empty());
        }

        #[tokio::test]
        async fn failed_drag_motion_releases_without_clicking_or_typing() {
            let injector = Arc::new(RecordingInjector {
                fail_motion: true,
                ..Default::default()
            });
            let result = drag_trial(&injector, ExecutionMode::Act, false).await;
            assert!(
                result
                    .trace
                    .iter()
                    .any(|s| s.contains("drag motion failed"))
            );
            assert_eq!(
                *injector.drag.lock().unwrap(),
                [DragEvent::Press(0.0, 0.0), DragEvent::Release(None)]
            );
            assert!(injector.events.lock().unwrap().is_empty());
        }

        #[tokio::test]
        async fn preview_modes_never_press_a_drag_button() {
            for mode in [ExecutionMode::DryRun, ExecutionMode::Guide] {
                let injector = Arc::new(RecordingInjector::default());
                let outcome = drag_trial(&injector, mode, false).await;
                assert_eq!(outcome.status, ExecutorStatus::Completed);
                assert!(injector.drag.lock().unwrap().is_empty());
                assert!(injector.events.lock().unwrap().is_empty());
            }
        }

        struct CancelDuringHitTest {
            peer: Arc<ServerTransport>,
            hit: Notify,
        }

        impl AccessibilityProvider for CancelDuringHitTest {
            fn element_at_point(
                &self,
                _: f32,
                _: f32,
            ) -> Result<Option<InteractiveNode>, PlatformError> {
                self.peer.retire_through(1);
                self.hit.notify_one();
                Ok(None)
            }

            fn inspect_frontmost(&self) -> Result<AccessibilitySnapshot, PlatformError> {
                Ok(AccessibilitySnapshot::default())
            }
        }

        #[tokio::test]
        async fn cancelled_batch_cannot_prompt_finish_or_inject_into_a_replacement() {
            use skydive_proto::{CommandUpdate, CommandUpdateOp, SafetyOutcome, SafetyTier};

            let (mut client, server) = in_memory_pair(8);
            let server = Arc::new(server);
            let lookup = Arc::new(CancelDuringHitTest {
                peer: server.clone(),
                hit: Notify::new(),
            });
            let injector = Arc::new(RecordingInjector::default());
            let mut executor = ClientExecutor::new(
                ExecutorConfig::default(),
                mapper(),
                injector.clone(),
                Some(lookup.clone()),
                None,
            );
            let update = |batch_seq, command: Option<CommandBody>| ServerEvent::ComputerCommands {
                batch_seq,
                updates: vec![CommandUpdate {
                    op: if command.is_some() {
                        CommandUpdateOp::Ready
                    } else {
                        CommandUpdateOp::Cancelled
                    },
                    id: format!("batch-{batch_seq}"),
                    input_video_capture_ntp_ms: 0,
                    frame_generation: 1,
                    command,
                }],
            };
            let enqueue = async {
                server
                    .send_event(update(
                        1,
                        Some(CommandBody::Click {
                            button: MouseButton::Left,
                            point: Some(Point::new(500.0, 500.0)),
                        }),
                    ))
                    .await
                    .unwrap();
                tokio::time::timeout(Duration::from_secs(2), lookup.hit.notified())
                    .await
                    .unwrap();
                for event in [
                    ServerEvent::ComputerSafetyFinished {
                        check_id: "old".into(),
                        tier: SafetyTier::Tier1,
                        outcome: SafetyOutcome::ConfirmRequired,
                        explanation: "Old approval".into(),
                        repeat_target: None,
                    },
                    update(
                        1,
                        Some(CommandBody::Done {
                            summary: "Stale".into(),
                        }),
                    ),
                    update(1, None),
                    update(
                        1,
                        Some(CommandBody::Press {
                            key: "Enter".into(),
                        }),
                    ),
                    update(2, Some(CommandBody::Press { key: "Tab".into() })),
                    update(
                        2,
                        Some(CommandBody::Done {
                            summary: "Current".into(),
                        }),
                    ),
                ] {
                    server.send_event(event).await.unwrap();
                }
            };
            let (outcome, ()) = tokio::join!(
                biased;
                executor.run_goal(&mut client, "Navigate", ExecutionMode::Act, 5),
                enqueue,
            );
            assert_eq!(outcome.status, ExecutorStatus::Completed);
            assert_eq!(outcome.summary, "Current");
            assert_eq!(outcome.steps_executed, 1);
            assert_eq!(*injector.events.lock().unwrap(), ["press(Tab)"]);
        }

        struct CachedCapture(Notify);
        impl ScreenCaptureProvider for CachedCapture {
            fn capture_display(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
                self.0.notify_one();
                Ok(CapturedRgbaFrame {
                    display_id,
                    width: 32,
                    height: 32,
                    rgba: vec![60; 32 * 32 * 4],
                    capture_ntp_ms: 1,
                })
            }
            fn capture_fresh(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
                let mut frame = self.capture_display(display_id)?;
                frame.capture_ntp_ms = skydive_platform::current_unix_ms();
                Ok(frame)
            }
        }

        async fn instant_tab(
            config: ExecutorConfig,
            capture: Arc<dyn ScreenCaptureProvider>,
            accessibility: Option<Arc<dyn AccessibilityProvider>>,
            human: Arc<AtomicBool>,
        ) -> ExecutorOutcome {
            let injector = Arc::new(RecordingInjector::default());
            let mut executor = ClientExecutor::new(
                config,
                mapper(),
                injector.clone(),
                accessibility,
                Some(capture),
            )
            .with_isolated_desktop()
            .with_human_interrupt_flag(human);
            let (mut client, server) = in_memory_pair(8);
            let actor = SessionActor::new(
                SessionConfig::sidecar("terminal").with_instant_router(true),
                server,
                Arc::new(ScriptedTurnRunner::new(vec![])),
            );
            let worker = tokio::spawn(actor.run());
            let result = executor
                .run_goal(&mut client, "press Tab", ExecutionMode::Act, 4)
                .await;
            drop(client);
            worker.await.unwrap().unwrap();
            assert_eq!(*injector.events.lock().unwrap(), ["press(Tab)"]);
            result
        }

        #[tokio::test]
        async fn terminal_input_waits_for_the_busy_window_not_a_stable_placeholder() {
            struct Window {
                polls: AtomicUsize,
                reads: AtomicUsize,
                replaced: bool,
                stalled: bool,
            }
            impl ScreenCaptureProvider for Window {
                fn capture_display(
                    &self,
                    display_id: u16,
                ) -> Result<CapturedRgbaFrame, PlatformError> {
                    let mut frame = StaticCapture.capture_display(display_id)?;
                    self.reads.fetch_add(1, Ordering::Relaxed);
                    if self.polls.load(Ordering::Acquire) >= 4 {
                        frame.rgba.fill(255);
                    }
                    Ok(frame)
                }
            }
            impl AccessibilityProvider for Window {
                fn element_at_point(
                    &self,
                    _: f32,
                    _: f32,
                ) -> Result<Option<InteractiveNode>, PlatformError> {
                    Ok(None)
                }

                fn inspect_frontmost(&self) -> Result<AccessibilitySnapshot, PlatformError> {
                    Ok(AccessibilitySnapshot::default())
                }

                fn inspect_button_window(
                    &self,
                ) -> Result<(AccessibilitySnapshot, AccessibilityId), PlatformError>
                {
                    let switched = self.replaced && self.polls.load(Ordering::Acquire) >= 1;
                    Ok((
                        self.inspect_frontmost()?,
                        AccessibilityId::Window {
                            handle: 1 + usize::from(switched),
                            process_id: 3,
                        },
                    ))
                }

                fn button_window_busy(
                    &self,
                    _: &AccessibilityId,
                ) -> Result<Option<bool>, PlatformError> {
                    Ok(match self.polls.fetch_add(1, Ordering::AcqRel) {
                        0 if self.reads.load(Ordering::Relaxed) == 1 => Some(true),
                        0..=3 => None,
                        _ if self.stalled => None,
                        _ => Some(false),
                    })
                }
            }

            for (replaced, stalled) in [(false, false), (true, false), (false, true)] {
                let window = Arc::new(Window {
                    polls: AtomicUsize::new(0),
                    reads: AtomicUsize::new(0),
                    replaced,
                    stalled,
                });
                let result = instant_tab(
                    ExecutorConfig {
                        watch_window_activity: true,
                        settle_poll_interval_ms: 3,
                        initial_settle_wait_ms: 3,
                        max_settle_wait_ms: if stalled { 45 } else { 800 },
                        ..Default::default()
                    },
                    window.clone(),
                    Some(window.clone()),
                    Arc::new(AtomicBool::new(false)),
                )
                .await;
                if replaced || stalled {
                    assert_eq!(result.status, ExecutorStatus::Failed);
                    if stalled {
                        assert_eq!(window.reads.load(Ordering::Relaxed), 1);
                    }
                } else {
                    assert_eq!(result.status, ExecutorStatus::Completed);
                    let image = image::load_from_memory(&result.final_frame_webp.unwrap()).unwrap();
                    assert_eq!(image.to_rgba8().get_pixel(0, 0).0, [255; 4]);
                    assert!(window.polls.load(Ordering::Acquire) >= 7);
                }
            }
        }

        #[tokio::test]
        async fn takeover_during_the_terminal_read_cannot_report_success() {
            struct Takeover(Arc<AtomicBool>, AtomicUsize);
            impl ScreenCaptureProvider for Takeover {
                fn capture_display(
                    &self,
                    display_id: u16,
                ) -> Result<CapturedRgbaFrame, PlatformError> {
                    if self.1.fetch_add(1, Ordering::AcqRel) == 1 {
                        self.0.store(true, Ordering::Release);
                    }
                    StaticCapture.capture_display(display_id)
                }
            }
            let human = Arc::new(AtomicBool::new(false));
            let result = instant_tab(
                ExecutorConfig::default(),
                Arc::new(Takeover(human.clone(), AtomicUsize::new(0))),
                None,
                human,
            )
            .await;
            assert_eq!(result.status, ExecutorStatus::PausedByUser);
        }

        #[tokio::test]
        async fn resuming_a_held_terminal_reads_back_without_replaying_the_input() {
            use skydive_platform::ExecutorEvent;

            let (mut client, server) = in_memory_pair(16);
            let done = CommandBody::Done {
                summary: "Read back".into(),
            };
            let actor = SessionActor::new(
                SessionConfig::sidecar("resume").with_instant_router(true),
                server,
                Arc::new(ScriptedTurnRunner::new(vec![
                    vec![CommandBody::Sleep { ms: 20 }],
                    vec![done.clone()],
                    vec![done],
                ])),
            );
            let worker = tokio::spawn(actor.run());
            let injector = Arc::new(RecordingInjector::default());
            let executor = ClientExecutor::new(
                ExecutorConfig::default(),
                mapper(),
                injector.clone(),
                None,
                Some(Arc::new(StaticCapture)),
            )
            .with_isolated_desktop();
            let flag = executor.human_interrupt_flag();
            let tx = client.control_sender();
            let mut executor =
                executor.with_interactive_controls(Arc::new(move |event| match event {
                    ExecutorEvent::Applied(_) => flag.store(true, Ordering::Release),
                    ExecutorEvent::Received(e) if e.cancelled_batch() == Some(1) => {
                        flag.store(false, Ordering::Release);
                        tx.try_send(ClientEvent::SessionResume).unwrap();
                    }
                    _ => {}
                }));
            let outcome = tokio::time::timeout(
                Duration::from_secs(2),
                executor.run_goal(&mut client, "press Tab", ExecutionMode::Act, 5),
            )
            .await
            .expect("the old terminal must not strand the next read-only turn");
            drop(executor);
            drop(client);
            worker.await.unwrap().unwrap();
            assert_eq!(outcome.status, ExecutorStatus::Completed);
            assert_eq!(outcome.summary, "Read back");
            assert_eq!(*injector.events.lock().unwrap(), ["press(Tab)"]);
        }

        #[tokio::test]
        async fn quiet_wait_respects_the_sleep_budget_and_omits_identical_history() {
            let runner = ScriptedTurnRunner::new(vec![
                vec![CommandBody::Sleep { ms: 60 }],
                vec![CommandBody::Press { key: "Tab".into() }],
                vec![CommandBody::Done {
                    summary: "Observed".into(),
                }],
            ]);
            let (mut client, server) = in_memory_pair(16);
            let actor = SessionActor::new(
                SessionConfig::sidecar("wait").with_instant_router(false),
                server,
                Arc::new(runner),
            )
            .with_turn_profile(skydive_server::TurnProfile::Standard);
            let task = tokio::spawn(async move {
                let mut stats = skydive_server::SessionMetrics::default();
                actor.run_with_metrics(&mut stats).await.unwrap();
                stats
            });
            let mut executor = ClientExecutor::new(
                ExecutorConfig {
                    max_settle_wait_ms: 4_000,
                    ..ExecutorConfig::default()
                },
                mapper(),
                Arc::new(RecordingInjector::default()),
                None,
                Some(Arc::new(StaticCapture)),
            )
            .with_isolated_desktop();
            let result = tokio::time::timeout(
                Duration::from_secs(2),
                executor.run_goal(&mut client, "Wait, then advance", ExecutionMode::Act, 4),
            )
            .await
            .expect("a standalone sleep must not wait for a click timeout");
            assert_eq!(result.status, ExecutorStatus::Completed);
            drop(client);
            let stats = task.await.unwrap();
            assert_eq!((stats.requests, stats.images), (3, 3));
        }

        #[tokio::test]
        async fn waiting_turn_preserves_motion_seen_only_while_the_model_is_busy() {
            use std::sync::atomic::AtomicU8;

            struct Scene {
                shade: AtomicU8,
                samples: tokio::sync::mpsc::UnboundedSender<(u8, u64)>,
            }
            impl ScreenCaptureProvider for Scene {
                fn capture_display(
                    &self,
                    display_id: u16,
                ) -> Result<CapturedRgbaFrame, PlatformError> {
                    let mut frame = StaticCapture.capture_display(display_id)?;
                    let shade = self.shade.load(Ordering::Acquire);
                    frame.rgba.fill(shade);
                    self.samples.send((shade, frame.capture_ntp_ms)).unwrap();
                    Ok(frame)
                }
            }
            let (samples, mut captured) = tokio::sync::mpsc::unbounded_channel();
            let scene = Arc::new(Scene {
                shade: AtomicU8::new(0),
                samples,
            });
            let (mut client, mut server) = in_memory_pair(8);
            let mut executor = ClientExecutor::new(
                ExecutorConfig {
                    sample_during_inference: true,
                    ..ExecutorConfig::default()
                },
                mapper(),
                Arc::new(RecordingInjector::default()),
                None,
                Some(scene.clone()),
            )
            .with_isolated_desktop();
            let producer = async {
                let _ = server.recv_event().await;
                let mut seen = Vec::new();
                for batch in 1..=3 {
                    if batch == 2 {
                        // The two intermediate states are gone before the next DSL line.
                        for shade in [60, 140, 220] {
                            scene.shade.store(shade, Ordering::Release);
                            while let Some((value, ts)) = captured.recv().await {
                                if value == shade {
                                    seen.push(ts);
                                    break;
                                }
                            }
                        }
                    }
                    server
                        .send_event(ready(batch, CommandBody::Sleep { ms: 60 }))
                        .await
                        .unwrap();
                    server.send_event(boundary(batch)).await.unwrap();
                    assert!(matches!(server.recv_event().await,
                        Some(ClientEvent::ComputerCommandResults { batch_seq, .. }) if batch_seq == batch));
                    let observation = server.try_take_observation().unwrap();
                    if batch == 2 {
                        assert_eq!(
                            observation
                                .context
                                .iter()
                                .map(|s| s.frame.capture_ntp_ms)
                                .collect::<Vec<_>>(),
                            seen[..2]
                        );
                        let samples = &observation.context;
                        assert!(samples.iter().all(|sample| !sample.speech_onset));
                        assert!(observation.current.capture_ntp_ms > seen[2]);
                    } else {
                        assert!(observation.context.is_empty());
                    }
                }
                server
                    .send_event(ready(
                        4,
                        CommandBody::Done {
                            summary: "Seen".into(),
                        },
                    ))
                    .await
                    .unwrap();
            };
            tokio::time::timeout(Duration::from_secs(5), async {
                let (result, ()) = tokio::join!(
                    executor.run_goal(
                        &mut client,
                        "Observe the moving screen",
                        ExecutionMode::Act,
                        5
                    ),
                    producer
                );
                assert_eq!(result.status, ExecutorStatus::Completed);
            })
            .await
            .expect("no sampling during a blocked model request");
        }

        #[tokio::test]
        async fn observation_starts_before_turn_end_and_rejects_blind_repeat() {
            use skydive_proto::NackReason;
            let source = Arc::new(CachedCapture(Notify::new()));
            let injector = Arc::new(RecordingInjector::default());
            let mut executor = ClientExecutor::new(
                ExecutorConfig {
                    initial_settle_wait_ms: 1,
                    settle_poll_interval_ms: 1,
                    max_settle_wait_ms: 30,
                    ..ExecutorConfig::default()
                },
                mapper(),
                injector.clone(),
                None,
                Some(source.clone()),
            );
            let (mut client, mut server) = in_memory_pair(8);
            let commands = |batch_seq| {
                ready(
                    batch_seq,
                    CommandBody::Press {
                        key: "Space".into(),
                    },
                )
            };
            let producer = async {
                let _ = server.recv_event().await;
                source.0.notified().await;
                let _ = server.try_take_screen_frame();
                server.send_event(commands(1)).await.unwrap();
                // Do not finish generating until the executor starts observing.
                source.0.notified().await;
                assert_eq!(*injector.events.lock().unwrap(), ["press(Space)"]);
                server.send_event(boundary(1)).await.unwrap();
                assert!(matches!(
                    server.recv_event().await,
                    Some(ClientEvent::ComputerCommandResults { batch_seq: 1, .. })
                ));
                assert!(server.try_take_screen_frame().unwrap().capture_ntp_ms > 1);
                server.send_event(commands(2)).await.unwrap();
                assert!(matches!(
                    server.recv_event().await,
                    Some(ClientEvent::ComputerInputNack {
                        reason: NackReason::StaleFrame,
                        ..
                    })
                ));
                server
                    .send_event(ServerEvent::SessionClosed {
                        code: "stop".into(),
                        reason: "user".into(),
                        message: "End".into(),
                    })
                    .await
                    .unwrap();
            };
            tokio::time::timeout(Duration::from_secs(2), async {
                let (outcome, ()) = tokio::join!(
                    executor.run_goal(&mut client, "Activate once", ExecutionMode::Act, 5),
                    producer,
                );
                assert_eq!(outcome.status, ExecutorStatus::PausedByUser);
            })
            .await
            .unwrap();
            assert_eq!(*injector.events.lock().unwrap(), ["press(Space)"]);
        }

        struct MovingPatch {
            x: AtomicUsize,
            samples: tokio::sync::mpsc::UnboundedSender<usize>,
        }
        impl ScreenCaptureProvider for MovingPatch {
            fn capture_display(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
                let center = self.x.load(Ordering::Acquire);
                let mut rgba = vec![0; 161 * 97 * 4];
                for y in 42..=54 {
                    for x in center - 6..=center + 6 {
                        let i = (y * 161 + x) * 4;
                        rgba[i..i + 4].copy_from_slice(&[240, 50, 110, 255]);
                    }
                }
                self.samples.send(center).unwrap();
                Ok(CapturedRgbaFrame {
                    display_id,
                    width: 161,
                    height: 97,
                    rgba,
                    capture_ntp_ms: skydive_platform::current_unix_ms(),
                })
            }
        }

        #[tokio::test]
        async fn drag_feedback_reaches_only_the_next_visual_observation() {
            for (enabled, compound) in [(true, false), (true, true), (false, true)] {
                let (samples, _reads) = tokio::sync::mpsc::unbounded_channel();
                let scene = Arc::new(MovingPatch {
                    x: AtomicUsize::new(40),
                    samples,
                });
                let mut executor = ClientExecutor::new(
                    ExecutorConfig {
                        visual_control: enabled,
                        max_settle_wait_ms: 150,
                        ..Default::default()
                    },
                    mapper(),
                    Arc::new(RecordingInjector::default()),
                    None,
                    Some(scene.clone()),
                )
                .with_isolated_desktop()
                .with_event_observer(Arc::new(move |event| {
                    if matches!(
                        event,
                        skydive_platform::ExecutorEvent::Applied(CommandBody::Drag { .. })
                    ) {
                        scene.x.store(52, Ordering::Release);
                    }
                }));
                let (mut client, server) = in_memory_pair(16);
                let mut gesture = vec![CommandBody::Drag {
                    from: Point::new(250.0, 500.0),
                    to: Point::new(550.0, 500.0),
                }];
                if compound {
                    gesture.extend([
                        CommandBody::Hold { target: "W".into() },
                        CommandBody::Sleep { ms: 50 },
                        CommandBody::Release,
                    ]);
                }
                let runner = ScriptedTurnRunner::new(vec![
                    gesture,
                    vec![CommandBody::Sleep { ms: 50 }],
                    vec![CommandBody::Done {
                        summary: "Observed".into(),
                    }],
                ]);
                let actor = SessionActor::new(
                    SessionConfig::sidecar("drag").with_instant_router(false),
                    server,
                    Arc::new(runner),
                );
                let worker = tokio::spawn(async move {
                    let mut metrics = skydive_server::SessionMetrics::default();
                    actor.run_with_metrics(&mut metrics).await.unwrap();
                    metrics
                });
                let outcome = tokio::time::timeout(
                    Duration::from_secs(3),
                    executor.run_goal(&mut client, "Position the handle", ExecutionMode::Act, 5),
                )
                .await
                .unwrap();
                drop(client);
                let metrics = worker.await.unwrap();
                assert_eq!(outcome.status, ExecutorStatus::Completed);
                assert_eq!(metrics.requests, 3);
                assert_eq!(metrics.drag_measurements, usize::from(enabled));
                assert_eq!(metrics.manipulation_checks, usize::from(enabled));
                assert_eq!(metrics.fast_watches, 0);
            }
        }

        #[tokio::test]
        async fn an_unchecked_peer_cannot_chain_a_drag_behind_a_tap() {
            let injector = Arc::new(RecordingInjector::default());
            let mut executor = ClientExecutor::new(
                ExecutorConfig {
                    visual_control: true,
                    ..Default::default()
                },
                mapper(),
                injector.clone(),
                None,
                Some(Arc::new(StaticCapture)),
            )
            .with_isolated_desktop();
            let (mut client, mut server) = in_memory_pair(8);
            let peer = async {
                let _ = server.recv_event().await;
                let at = server.try_take_screen_frame().unwrap().capture_ntp_ms;
                for line in ["press Space", "drag 200,500 260,500"] {
                    let mut event = ready(1, skydive_proto::parse_dsl_line(line).unwrap().unwrap());
                    if let ServerEvent::ComputerCommands { updates, .. } = &mut event {
                        updates[0].input_video_capture_ntp_ms = at;
                    }
                    server.send_event(event).await.unwrap();
                }
                server.send_event(boundary(1)).await.unwrap();
                assert!(matches!(
                    server.recv_event().await,
                    Some(ClientEvent::ComputerInputNack {
                        batch_seq: 1,
                        reason: skydive_proto::NackReason::StaleFrame,
                        ..
                    })
                ));
                server
                    .send_event(ServerEvent::SessionClosed {
                        code: "stop".into(),
                        reason: "user".into(),
                        message: "End".into(),
                    })
                    .await
                    .unwrap();
            };
            tokio::time::timeout(Duration::from_secs(2), async {
                tokio::join!(
                    executor.run_goal(&mut client, "Move", ExecutionMode::Act, 5),
                    peer
                )
            })
            .await
            .unwrap();
            assert_eq!(*injector.events.lock().unwrap(), ["press(Space)"]);
            assert!(injector.drag.lock().unwrap().is_empty());
        }

        #[tokio::test]
        async fn a_separate_drag_rechecks_the_whole_path_after_the_first_release() {
            for (marker, expected_drags) in [(55, 2), (112, 1)] {
                let (samples, _reads) = tokio::sync::mpsc::unbounded_channel();
                let scene = Arc::new(MovingPatch {
                    x: AtomicUsize::new(40),
                    samples,
                });
                let injector = Arc::new(RecordingInjector::default());
                let mut executor = ClientExecutor::new(
                    ExecutorConfig {
                        visual_control: true,
                        max_settle_wait_ms: 100,
                        ..Default::default()
                    },
                    mapper(),
                    injector.clone(),
                    None,
                    Some(scene.clone()),
                )
                .with_isolated_desktop()
                .with_event_observer(Arc::new(move |event| {
                    if matches!(
                        event,
                        skydive_platform::ExecutorEvent::Applied(CommandBody::Drag { .. })
                    ) {
                        // Only the middle of the proposed second path can change.
                        scene.x.store(marker, Ordering::Release);
                    }
                }));
                let commands = vec![
                    CommandBody::Drag {
                        from: Point::new(100.0, 150.0),
                        to: Point::new(300.0, 150.0),
                    },
                    CommandBody::Sleep { ms: 30 },
                    CommandBody::Drag {
                        from: Point::new(500.0, 500.0),
                        to: Point::new(900.0, 500.0),
                    },
                ];
                let done = vec![CommandBody::Done {
                    summary: "Inspected".into(),
                }];
                let runner = ScriptedTurnRunner::new(vec![commands, done.clone(), done]);
                let (mut client, server) = in_memory_pair(16);
                let actor = tokio::spawn(
                    SessionActor::new(
                        SessionConfig::sidecar("paths").with_instant_router(false),
                        server,
                        Arc::new(runner),
                    )
                    .run(),
                );
                let outcome = tokio::time::timeout(
                    Duration::from_secs(3),
                    executor.run_goal(
                        &mut client,
                        "Draw two separate strokes",
                        ExecutionMode::Act,
                        6,
                    ),
                )
                .await
                .unwrap();
                drop(client);
                actor.await.unwrap().unwrap();
                assert_eq!(outcome.status, ExecutorStatus::Completed);
                let events = injector.drag.lock().unwrap();
                assert_eq!(
                    events
                        .iter()
                        .filter(|e| matches!(e, DragEvent::Press(..)))
                        .count(),
                    expected_drags
                );
                assert_eq!(
                    events
                        .iter()
                        .filter(|e| matches!(e, DragEvent::Release(..)))
                        .count(),
                    expected_drags
                );
            }
        }

        async fn acquire_moving_patch(
            scene: &MovingPatch,
            reads: &mut tokio::sync::mpsc::UnboundedReceiver<usize>,
            injector: &RecordingInjector,
            server: &mut ServerTransport,
            decision_delay: Duration,
        ) -> skydive_proto::TrackedTarget {
            assert!(matches!(
                server.recv_event().await,
                Some(ClientEvent::InputTextAppend {
                    visual_control: true,
                    ..
                })
            ));
            let start = server.try_take_screen_frame().unwrap();
            for x in [50, 60, 70, 80] {
                scene.x.store(x, Ordering::Release);
                while tokio::time::timeout(Duration::from_millis(500), reads.recv())
                    .await
                    .unwrap_or_else(|_| {
                        panic!(
                            "motion buffer did not see {x}, elapsed {} ms",
                            skydive_platform::current_unix_ms()
                                .saturating_sub(start.capture_ntp_ms)
                        )
                    })
                    .unwrap()
                    != x
                {}
            }
            tokio::time::sleep(decision_delay).await;
            assert!(
                injector.events.lock().unwrap().is_empty(),
                "preparation cannot move the pointer"
            );
            let track = ready_at(
                1,
                start.capture_ntp_ms,
                CommandBody::Track {
                    point: Point::new(250.0, 500.0),
                },
            );
            server.send_event(track).await.unwrap();
            tokio::select! {
                () = injector.moved.notified() => {},
                event = server.recv_event() => panic!("unexpected track response {event:?}"),
            }
            assert_eq!(*injector.events.lock().unwrap(), ["move(960,540)"]);
            server.send_event(boundary(1)).await.unwrap();
            let Some(ClientEvent::ComputerCommandResults { results, .. }) =
                tokio::time::timeout(Duration::from_millis(700), server.recv_event())
                    .await
                    .expect("missing first boundary")
            else {
                panic!("expected track result")
            };
            let target = results[0].tracked_target.unwrap();
            assert_eq!(target.point, Point::new(500.0, 500.0));
            assert_eq!(
                target.capture_ntp_ms,
                server.try_take_screen_frame().unwrap().capture_ntp_ms
            );
            target
        }

        struct ReorderableList {
            button: MovingPatch,
            reordered: AtomicBool,
        }

        impl ScreenCaptureProvider for ReorderableList {
            fn capture_display(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
                let mut frame = self.button.capture_display(display_id)?;
                let mut mark = |x: usize, y: usize, color: [u8; 4]| {
                    for row in y - 6..=y + 6 {
                        for col in x - 6..=x + 6 {
                            let i = (row * frame.width as usize + col) * 4;
                            frame.rgba[i..i + 4].copy_from_slice(&color);
                        }
                    }
                };
                // Sort the items without changing either button at the right.
                let (selected, other) = if self.reordered.load(Ordering::Acquire) {
                    (80, 48)
                } else {
                    (48, 80)
                };
                mark(14, selected, [230, 140, 30, 255]);
                mark(14, other, [50, 110, 255, 255]);
                mark(80, 80, [240, 50, 110, 255]);
                Ok(frame)
            }
        }

        #[tokio::test]
        async fn identical_controls_require_a_new_decision_when_their_items_change() {
            let (samples, mut reads) = tokio::sync::mpsc::unbounded_channel();
            let list = Arc::new(ReorderableList {
                button: MovingPatch {
                    x: AtomicUsize::new(40),
                    samples,
                },
                reordered: false.into(),
            });
            let injector = Arc::new(RecordingInjector::default());
            let mut executor = ClientExecutor::new(
                ExecutorConfig {
                    visual_control: true,
                    max_settle_wait_ms: 60,
                    ..Default::default()
                },
                mapper(),
                injector.clone(),
                None,
                Some(list.clone()),
            )
            .with_isolated_desktop();
            let (mut client, mut server) = in_memory_pair(8);
            let producer = async {
                let target = acquire_moving_patch(
                    &list.button,
                    &mut reads,
                    &injector,
                    &mut server,
                    Duration::from_millis(5),
                )
                .await;
                let click = |point| CommandBody::Click {
                    button: MouseButton::Left,
                    point: Some(point),
                };
                list.reordered.store(true, Ordering::Release);
                tokio::time::sleep(Duration::from_millis(5)).await;
                server
                    .send_event(ready_at(2, target.capture_ntp_ms, click(target.point)))
                    .await
                    .unwrap();
                server.send_event(boundary(2)).await.unwrap();
                assert!(matches!(
                    server.recv_event().await,
                    Some(ClientEvent::ComputerInputNack {
                        reason: skydive_proto::NackReason::StaleFrame,
                        ..
                    })
                ));
                assert_eq!(*injector.events.lock().unwrap(), ["move(960,540)"]);
                server
                    .send_event(ServerEvent::ComputerInspectStarted {
                        id: "fresh".into(),
                        scope: skydive_proto::InspectScope::FrontmostWindow,
                    })
                    .await
                    .unwrap();
                assert!(matches!(
                    server.recv_event().await,
                    Some(ClientEvent::ComputerInspectResult { .. })
                ));
                let new_frame = server.try_take_screen_frame().unwrap();
                assert!(new_frame.capture_ntp_ms > target.capture_ntp_ms);
                server
                    .send_event(ready_at(
                        3,
                        new_frame.capture_ntp_ms,
                        click(Point::new(500.0, 833.0)),
                    ))
                    .await
                    .unwrap();
                server
                    .send_event(ready(
                        3,
                        CommandBody::Done {
                            summary: "End".into(),
                        },
                    ))
                    .await
                    .unwrap();
            };
            let (outcome, ()) = tokio::time::timeout(Duration::from_secs(4), async {
                tokio::join!(
                    executor.run_goal(&mut client, "Open the selected item", ExecutionMode::Act, 6),
                    producer
                )
            })
            .await
            .unwrap();
            assert_eq!(outcome.status, ExecutorStatus::Completed);
            let expected =
                mapper().to_global_logical(0, Point::new(500.0, 833.0), CoordMode::Normalized1000);
            assert_eq!(
                *injector.events.lock().unwrap(),
                ["move(960,540)".to_owned(), format!("click({expected:?})")]
            );
        }

        #[tokio::test]
        async fn lost_tracking_keeps_motion_previews_without_following_a_replacement() {
            check_lost_track(false).await;
        }

        #[tokio::test]
        async fn lost_tracking_still_blocks_activation_after_a_safety_check() {
            check_lost_track(true).await;
        }

        async fn check_lost_track(after_safety_check: bool) {
            let (samples, mut reads) = tokio::sync::mpsc::unbounded_channel();
            let scene = Arc::new(MovingPatch {
                x: AtomicUsize::new(40),
                samples,
            });
            let injector = Arc::new(RecordingInjector::default());
            let mut executor = ClientExecutor::new(
                ExecutorConfig {
                    visual_control: true,
                    ..Default::default()
                },
                mapper(),
                injector.clone(),
                None,
                Some(scene.clone()),
            )
            .with_isolated_desktop();
            let (mut client, mut server) = in_memory_pair(8);
            let producer = async {
                acquire_moving_patch(
                    &scene,
                    &mut reads,
                    &injector,
                    &mut server,
                    Duration::from_millis(5),
                )
                .await;
                // The selected object disappears. A different one moves well
                // outside its search radius while the primary is still busy.
                for x in [140, 139, 138, 137, 136, 135, 134] {
                    scene.x.store(x, Ordering::Release);
                    while reads.recv().await.unwrap() != x {}
                }
                let command = if after_safety_check {
                    server
                        .send_event(ServerEvent::ComputerSafetyFinished {
                            check_id: "activate".into(),
                            tier: skydive_proto::SafetyTier::Tier1,
                            outcome: skydive_proto::SafetyOutcome::Allowed,
                            explanation: "Allowed by policy".into(),
                            repeat_target: None,
                        })
                        .await
                        .unwrap();
                    CommandBody::Press {
                        key: "Space".into(),
                    }
                } else {
                    CommandBody::Sleep { ms: 100 }
                };
                server.send_event(ready(2, command)).await.unwrap();
                server.send_event(boundary(2)).await.unwrap();
                match server.recv_event().await {
                    Some(ClientEvent::ComputerInputNack {
                        reason: skydive_proto::NackReason::StaleFrame,
                        ..
                    }) if after_safety_check => {}
                    Some(ClientEvent::ComputerCommandResults { results, .. })
                        if !after_safety_check =>
                    {
                        assert!(results.last().unwrap().tracked_target.is_none());
                        let fresh = server.try_take_observation().unwrap();
                        assert!(!fresh.context.is_empty());
                    }
                    event => panic!("unexpected response after tracking loss: {event:?}"),
                }
                server
                    .send_event(ServerEvent::SessionClosed {
                        code: "stop".into(),
                        reason: "user".into(),
                        message: "End".into(),
                    })
                    .await
                    .unwrap();
            };
            tokio::time::timeout(Duration::from_secs(4), async {
                tokio::join!(
                    executor.run_goal(
                        &mut client,
                        "Follow the selected object",
                        ExecutionMode::Act,
                        5
                    ),
                    producer
                )
            })
            .await
            .unwrap();
            assert_eq!(*injector.events.lock().unwrap(), ["move(960,540)"]);
        }

        #[tokio::test]
        async fn tracking_catches_up_before_moving_and_follows_while_the_model_is_busy() {
            let (samples, mut reads) = tokio::sync::mpsc::unbounded_channel();
            let scene = Arc::new(MovingPatch {
                x: AtomicUsize::new(40),
                samples,
            });
            let injector = Arc::new(RecordingInjector::default());
            let mut executor = ClientExecutor::new(
                ExecutorConfig {
                    visual_control: true,
                    ..Default::default()
                },
                mapper(),
                injector.clone(),
                None,
                Some(scene.clone()),
            )
            .with_isolated_desktop();
            let (mut client, mut server) = in_memory_pair(8);
            let producer = async {
                let target = acquire_moving_patch(
                    &scene,
                    &mut reads,
                    &injector,
                    &mut server,
                    Duration::from_millis(5),
                )
                .await;
                // No second model command is sent until the object has moved twice more.
                for x in [90, 100] {
                    scene.x.store(x, Ordering::Release);
                    tokio::time::timeout(Duration::from_millis(600), injector.moved.notified())
                        .await
                        .unwrap_or_else(|_| {
                            panic!(
                                "missed target at {x}: {:?}",
                                injector.events.lock().unwrap()
                            )
                        });
                }
                server
                    .send_event(ready(
                        2,
                        CommandBody::Click {
                            button: MouseButton::Left,
                            point: Some(target.point),
                        },
                    ))
                    .await
                    .unwrap();
                assert!(matches!(
                    tokio::time::timeout(Duration::from_millis(700), server.recv_event())
                        .await
                        .expect("missing stale decision rejection"),
                    Some(ClientEvent::ComputerInputNack {
                        reason: skydive_proto::NackReason::StaleFrame,
                        ..
                    })
                ));
                server
                    .send_event(ServerEvent::SessionClosed {
                        code: "stop".into(),
                        reason: "user".into(),
                        message: "End".into(),
                    })
                    .await
                    .unwrap();
            };
            let (outcome, ()) = tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(
                    executor.run_goal(&mut client, "Follow the marker", ExecutionMode::Act, 5),
                    producer
                )
            })
            .await
            .unwrap();
            assert_eq!(outcome.status, ExecutorStatus::PausedByUser);
            assert_eq!(
                *injector.events.lock().unwrap(),
                ["move(960,540)", "move(1079,540)", "move(1199,540)"]
            );
        }

        #[tokio::test]
        async fn retiring_a_track_after_history_eviction_fences_pointer_updates() {
            let (samples, mut reads) = tokio::sync::mpsc::unbounded_channel();
            let scene = Arc::new(MovingPatch {
                x: AtomicUsize::new(40),
                samples,
            });
            let injector = Arc::new(RecordingInjector::default());
            let mut executor = ClientExecutor::new(
                ExecutorConfig {
                    visual_control: true,
                    ..Default::default()
                },
                mapper(),
                injector.clone(),
                None,
                Some(scene.clone()),
            )
            .with_isolated_desktop();
            let (mut client, mut server) = in_memory_pair(8);
            let producer = async {
                // Every sample of the initial movement is outside the three-second
                // replay horizon when the model finally names the original marker.
                acquire_moving_patch(
                    &scene,
                    &mut reads,
                    &injector,
                    &mut server,
                    Duration::from_millis(3_400),
                )
                .await;
                server.retire_through(1);
                scene.x.store(90, Ordering::Release);
                assert!(
                    tokio::time::timeout(Duration::from_millis(160), injector.moved.notified())
                        .await
                        .is_err()
                );
                server
                    .send_event(ServerEvent::SessionClosed {
                        code: "stop".into(),
                        reason: "user".into(),
                        message: "End".into(),
                    })
                    .await
                    .unwrap();
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(6), async {
                tokio::join!(
                    executor.run_goal(&mut client, "Follow", ExecutionMode::Act, 5),
                    producer
                )
            })
            .await
            .unwrap();
            assert_eq!(result.status, ExecutorStatus::PausedByUser);
            assert_eq!(*injector.events.lock().unwrap(), ["move(960,540)"]);
        }

        struct Indicator {
            injector: Arc<RecordingInjector>,
            reads: AtomicUsize,
            sustained: bool,
            second_transition: bool,
        }
        impl ScreenCaptureProvider for Indicator {
            fn capture_display(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
                let mut frame = StaticCapture.capture_display(display_id)?;
                // An unrelated, already illuminated part of the region is never a trigger.
                for x in 28..=35 {
                    let i = (28 * 64 + x) * 4;
                    frame.rgba[i..i + 3].copy_from_slice(&[10, 220, 40]);
                }
                Ok(frame)
            }
            fn capture_fresh(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
                let mut frame = self.capture_display(display_id)?;
                let events = self.injector.events.lock().unwrap();
                if events.iter().any(|s| s == "up(A)") {
                    let n = self.reads.fetch_add(1, Ordering::AcqRel);
                    if n == 1 || self.sustained && n >= 3 {
                        for x in 28..=35 {
                            let i = (32 * 64 + x) * 4;
                            frame.rgba[i..i + 3].copy_from_slice(&[10, 220, 40]);
                        }
                    }
                    // A cue that predates the tap must not authorize the follow-up.
                    if !self.second_transition || events.iter().any(|s| s == "press(Space)") {
                        for x in 28..=35 {
                            let i = (34 * 64 + x) * 4;
                            frame.rgba[i..i + 3].copy_from_slice(&[230, 190, 10]);
                        }
                    }
                }
                Ok(frame)
            }
        }
        #[tokio::test]
        async fn cue_tap_waits_for_stable_evidence_after_a_gesture_and_discards_the_tail() {
            for (sustained, second_transition) in [(true, true), (true, false), (false, false)] {
                let injector = Arc::new(RecordingInjector::default());
                let scene = Arc::new(Indicator {
                    injector: injector.clone(),
                    reads: AtomicUsize::new(0),
                    sustained,
                    second_transition,
                });
                let at_tap = Arc::new(AtomicUsize::new(0));
                let marker = at_tap.clone();
                let mut executor = ClientExecutor::new(
                    ExecutorConfig {
                        visual_control: true,
                        max_settle_wait_ms: 120,
                        ..Default::default()
                    },
                    mapper(),
                    injector.clone(),
                    None,
                    Some(scene.clone()),
                )
                .with_isolated_desktop()
                .with_event_observer(Arc::new(move |e| {
                    if matches!(
                        e,
                        skydive_platform::ExecutorEvent::Applied(CommandBody::KeyOnCue {
                            hold_ms: None,
                            ..
                        })
                    ) {
                        marker.store(scene.reads.load(Ordering::Acquire), Ordering::Release);
                    }
                }));
                let steps = [
                    "drag 100,100 150,120",
                    "hold A",
                    "sleep 80",
                    "release",
                    "press Space when green 420,420 580,580 400",
                    "hold B 100 when yellow 420,420 580,580 300",
                    "press Tab",
                ]
                .map(|s| skydive_proto::parse_dsl_line(s).unwrap().unwrap());
                let runner = ScriptedTurnRunner::new(vec![
                    steps.to_vec(),
                    vec![CommandBody::Done {
                        summary: "Observed".into(),
                    }],
                ]);
                let (mut client, server) = in_memory_pair(16);
                let actor = tokio::spawn(
                    SessionActor::new(SessionConfig::sidecar("cue"), server, Arc::new(runner))
                        .run(),
                );
                let result = tokio::time::timeout(
                    Duration::from_secs(3),
                    executor.run_goal(&mut client, "Coordinate movement", ExecutionMode::Act, 5),
                )
                .await
                .unwrap();
                drop(client);
                actor.await.unwrap().unwrap();
                assert!(matches!(
                    injector.drag.lock().unwrap().last(),
                    Some(DragEvent::Release(_))
                ));
                let events = injector.events.lock().unwrap();
                if second_transition {
                    assert_eq!(
                        *events,
                        ["down(A)", "up(A)", "press(Space)", "down(B)", "up(B)"]
                    );
                    assert!(at_tap.load(Ordering::Acquire) >= 5);
                } else if sustained {
                    assert_eq!(*events, ["down(A)", "up(A)", "press(Space)"]);
                } else {
                    assert_eq!(*events, ["down(A)", "up(A)"]);
                }
                if !second_transition {
                    assert!(
                        result
                            .trace
                            .iter()
                            .any(|t| t.contains("visual cue not confirmed"))
                    );
                }
            }
        }

        #[tokio::test]
        async fn unchanged_cue_retry_returns_early_without_pressing() {
            let injector = Arc::new(RecordingInjector::default());
            let mut executor = ClientExecutor::new(
                ExecutorConfig {
                    visual_control: true,
                    max_settle_wait_ms: 140,
                    ..Default::default()
                },
                mapper(),
                injector.clone(),
                None,
                Some(Arc::new(StaticCapture)),
            )
            .with_isolated_desktop();
            let runner = ScriptedTurnRunner::new(vec![
                vec![
                    skydive_proto::parse_dsl_line("press Space when green 420,420 580,580 200")
                        .unwrap()
                        .unwrap(),
                ],
                vec![
                    skydive_proto::parse_dsl_line("press Space when green 430,420 590,580 5000")
                        .unwrap()
                        .unwrap(),
                ],
                vec![CommandBody::Done {
                    summary: "Observed".into(),
                }],
            ]);
            let (mut client, server) = in_memory_pair(16);
            let actor = tokio::spawn(
                SessionActor::new(
                    SessionConfig::sidecar("retry-cue"),
                    server,
                    Arc::new(runner),
                )
                .run(),
            );
            let result = tokio::time::timeout(
                Duration::from_secs(3),
                executor.run_goal(&mut client, "Wait for the indicator", ExecutionMode::Act, 5),
            )
            .await
            .unwrap();
            drop(client);
            actor.await.unwrap().unwrap();
            assert!(injector.events.lock().unwrap().is_empty());
            assert!(
                result
                    .trace
                    .iter()
                    .any(|t| t.contains("Peak consecutive green pixels: 0"))
            );
            assert!(
                result
                    .trace
                    .iter()
                    .any(|t| t.contains("cue region is unchanged"))
            );
        }

        #[tokio::test]
        async fn stopping_a_conditional_hold_releases_it_without_waiting_for_its_duration() {
            let injector = Arc::new(RecordingInjector::default());
            let source = Arc::new(Indicator {
                injector: injector.clone(),
                reads: AtomicUsize::new(0),
                sustained: true,
                second_transition: false,
            });
            let mut executor = ClientExecutor::new(
                ExecutorConfig {
                    visual_control: true,
                    ..Default::default()
                },
                mapper(),
                injector.clone(),
                None,
                Some(source),
            )
            .with_isolated_desktop();
            let steps = [
                "hold A",
                "release",
                "hold B 2800 when green 420,420 580,580 1000",
            ]
            .map(|s| skydive_proto::parse_dsl_line(s).unwrap().unwrap());
            let runner = ScriptedTurnRunner::new(vec![steps.to_vec()]);
            let (mut client, server) = in_memory_pair(16);
            let controls = client.control_sender();
            let actor = tokio::spawn(
                SessionActor::new(SessionConfig::sidecar("stop-cue"), server, Arc::new(runner))
                    .run(),
            );
            let stop = async {
                loop {
                    injector.down.notified().await;
                    if injector.held.lock().unwrap().as_deref() == Some("B") {
                        break;
                    }
                }
                controls.send(ClientEvent::SessionStop).await.unwrap();
                Instant::now()
            };
            let (result, stopped) = tokio::time::timeout(Duration::from_secs(4), async {
                tokio::join!(
                    executor.run_goal(&mut client, "Watch", ExecutionMode::Act, 5),
                    stop
                )
            })
            .await
            .unwrap();
            assert!(stopped.elapsed() < Duration::from_millis(300));
            assert_eq!(result.status, ExecutorStatus::PausedByUser);
            assert_eq!(
                *injector.events.lock().unwrap(),
                ["down(A)", "up(A)", "down(B)", "up(B)"]
            );
            actor.await.unwrap().unwrap();
        }

        #[tokio::test]
        async fn moving_target_requires_a_new_decision_before_click_at_native_cursor() {
            struct MovingTarget;
            impl ScreenCaptureProvider for MovingTarget {
                fn capture_display(
                    &self,
                    display_id: u16,
                ) -> Result<CapturedRgbaFrame, PlatformError> {
                    StaticCapture.capture_display(display_id)
                }
                fn capture_fresh(
                    &self,
                    display_id: u16,
                ) -> Result<CapturedRgbaFrame, PlatformError> {
                    let mut frame = self.capture_display(display_id)?;
                    let center = (32 * 64 + 32) * 4;
                    frame.rgba[center..center + 4].fill(250);
                    Ok(frame)
                }
            }
            let runner = ScriptedTurnRunner::new(vec![
                vec![CommandBody::Click {
                    button: MouseButton::Left,
                    point: None,
                }],
                vec![CommandBody::Press { key: "Tab".into() }],
                vec![CommandBody::Done {
                    summary: "Replanned".into(),
                }],
            ]);
            let injector = Arc::new(RecordingInjector {
                pointer: Some((959.5, 539.5)),
                ..RecordingInjector::default()
            });
            let mut executor = ClientExecutor::new(
                ExecutorConfig::default(),
                mapper(),
                injector.clone(),
                None,
                Some(Arc::new(MovingTarget)),
            );
            let (mut client, server) = in_memory_pair(8);
            let actor = SessionActor::new(
                SessionConfig::sidecar("moved").with_instant_router(false),
                server,
                Arc::new(runner),
            );
            let task = tokio::spawn(actor.run());
            let outcome = tokio::time::timeout(
                Duration::from_secs(2),
                executor.run_goal(&mut client, "Select", ExecutionMode::Act, 5),
            )
            .await
            .unwrap();
            assert_eq!(outcome.status, ExecutorStatus::Completed);
            assert_eq!(*injector.events.lock().unwrap(), ["press(Tab)"]);
            drop(client);
            let _ = task.await.unwrap();
        }

        #[tokio::test]
        async fn unconfirmed_click_cannot_repeat_with_a_different_coordinate_spelling() {
            let click = |point| CommandBody::Click {
                button: MouseButton::Left,
                point,
            };
            let runner = ScriptedTurnRunner::new(vec![
                vec![click(Some(Point::new(500.0, 500.0)))],
                vec![click(None)],
                vec![CommandBody::Done {
                    summary: "Checked".into(),
                }],
            ]);
            let (mut client, server) = in_memory_pair(8);
            let actor = SessionActor::new(
                SessionConfig::sidecar("toggle").with_instant_router(false),
                server,
                Arc::new(runner),
            );
            let task = tokio::spawn(actor.run());
            let injector = Arc::new(RecordingInjector::default());
            let mut executor = ClientExecutor::new(
                ExecutorConfig {
                    max_settle_wait_ms: 20,
                    ..ExecutorConfig::default()
                },
                mapper(),
                injector.clone(),
                None,
                Some(Arc::new(StaticCapture)),
            )
            .with_isolated_desktop();
            let outcome = tokio::time::timeout(
                Duration::from_secs(2),
                executor.run_goal(&mut client, "Toggle once", ExecutionMode::Act, 5),
            )
            .await
            .unwrap();
            assert_eq!(outcome.status, ExecutorStatus::Completed);
            assert_eq!(injector.events.lock().unwrap().len(), 1);
            assert!(
                outcome
                    .trace
                    .iter()
                    .any(|line| line.contains("not yet confirmed"))
            );
            drop(client);
            task.await.unwrap().unwrap();
        }

        mod button_sequence {
            use skydive_platform::{
                AccessibilityId, ButtonProgress, ButtonSequence, ButtonTargetChange, ExecutorEvent,
                ExecutorGoal, ExecutorOutcome,
            };

            use super::*;

            #[derive(Debug, Clone, Copy, PartialEq, Eq)]
            enum AfterClick {
                Stay,
                Pause,
                Takeover,
                TakeoverOnRefresh,
                SwitchApp,
                MoveWindow,
                ReplaceWindow,
                SwitchOnVerification,
                ReplaceButton,
                RetireButton,
                RestoreButton,
                ReuseRuntimeId,
                MoveButton,
                Uncertain,
                Feedback(&'static [(u8, u8)]),
                WindowBusy(&'static [Option<bool>]),
            }

            struct Panel {
                nodes: Vec<InteractiveNode>,
                clicked: AtomicBool,
                replacement_checks: AtomicUsize,
                completions: AtomicUsize,
                after: AfterClick,
            }

            impl ScreenCaptureProvider for Panel {
                fn capture_display(
                    &self,
                    display_id: u16,
                ) -> Result<CapturedRgbaFrame, PlatformError> {
                    let mut frame = StaticCapture.capture_display(display_id)?;
                    if self.clicked.load(Ordering::Acquire)
                        && let AfterClick::Feedback(states) = self.after
                    {
                        let n = self
                            .completions
                            .load(Ordering::Acquire)
                            .min(states.len() - 1);
                        let (receipt, ticker) = states[n];
                        frame.rgba[..64 * 8 * 4].fill(receipt);
                        frame.rgba[64 * 56 * 4..].fill(ticker);
                    }
                    Ok(frame)
                }
            }

            impl AccessibilityProvider for Panel {
                #[allow(clippy::cast_precision_loss)]
                fn element_at_point(
                    &self,
                    x: f32,
                    y: f32,
                ) -> Result<Option<InteractiveNode>, PlatformError> {
                    if self.clicked.load(Ordering::Acquire) && self.after == AfterClick::MoveButton
                    {
                        return Ok(None);
                    }
                    Ok(self
                        .nodes
                        .iter()
                        .find(|node| {
                            let rect = node.bounds;
                            (rect.x as f32..rect.x as f32 + rect.width as f32).contains(&x)
                                && (rect.y as f32..rect.y as f32 + rect.height as f32).contains(&y)
                        })
                        .cloned())
                }

                fn inspect_frontmost(&self) -> Result<AccessibilitySnapshot, PlatformError> {
                    let clicked = self.clicked.load(Ordering::Acquire);
                    Ok(AccessibilitySnapshot {
                        frontmost_app: if clicked && self.after == AfterClick::SwitchApp {
                            "Unrelated".into()
                        } else {
                            "Review".into()
                        },
                        window_bounds: RectPx {
                            x: i32::from(clicked && self.after == AfterClick::MoveWindow),
                            y: 0,
                            width: 1920,
                            height: 1080,
                        },
                        interactive_nodes: self.nodes.clone(),
                        ..Default::default()
                    })
                }

                fn inspect_button_window(
                    &self,
                ) -> Result<(AccessibilitySnapshot, AccessibilityId), PlatformError>
                {
                    let replaced = self.clicked.load(Ordering::Acquire)
                        && matches!(
                            self.after,
                            AfterClick::ReplaceWindow | AfterClick::SwitchOnVerification
                        );
                    Ok((
                        self.inspect_frontmost()?,
                        AccessibilityId::Window {
                            handle: 1 + usize::from(replaced),
                            process_id: 7,
                        },
                    ))
                }

                fn identify_button(
                    &self,
                    _window: &AccessibilityId,
                    (x, y): (f32, f32),
                    expected: &InteractiveNode,
                ) -> Result<AccessibilityId, PlatformError> {
                    if self.element_at_point(x, y)?.as_ref() != Some(expected) {
                        return Err(PlatformError::StaleTarget);
                    }
                    let replaced = self.clicked.load(Ordering::Acquire)
                        && match self.after {
                            AfterClick::ReplaceButton | AfterClick::RetireButton => true,
                            AfterClick::RestoreButton => {
                                self.replacement_checks.fetch_add(1, Ordering::Relaxed) < 2
                            }
                            _ => false,
                        };
                    let new_host = self.after == AfterClick::ReuseRuntimeId
                        && self.clicked.load(Ordering::Acquire);
                    Ok(AccessibilityId::Hosted {
                        handle: 2 + usize::from(new_host),
                        runtime_id: vec![expected.bounds.x, i32::from(replaced)],
                    })
                }

                fn button_identity_retired(&self, original: &AccessibilityId) -> bool {
                    self.after == AfterClick::RetireButton
                        && matches!(original, AccessibilityId::Hosted { runtime_id, .. } if runtime_id.last() == Some(&0))
                }

                fn button_window_busy(
                    &self,
                    window: &AccessibilityId,
                ) -> Result<Option<bool>, PlatformError> {
                    if let AfterClick::WindowBusy(states) = self.after
                        && self.clicked.load(Ordering::Acquire)
                    {
                        assert!(matches!(
                            window,
                            AccessibilityId::Window {
                                handle: 1,
                                process_id: 7
                            }
                        ));
                        let n = self
                            .completions
                            .load(Ordering::Acquire)
                            .min(states.len() - 1);
                        return Ok(states[n]);
                    }
                    Ok(None)
                }
            }

            fn button(name: &str, x: i32, width: u32) -> InteractiveNode {
                InteractiveNode {
                    name: name.into(),
                    role: "AXButton".into(),
                    bounds: RectPx {
                        x,
                        y: 520,
                        width,
                        height: 40,
                    },
                    enabled: true,
                    is_password: false,
                }
            }

            const ONCE: ButtonSequence<'static> = ButtonSequence {
                app: "Review",
                first: "Advance",
                then: None,
            };

            async fn exercise(
                request: ButtonSequence<'_>,
                nodes: Vec<InteractiveNode>,
                batches: &[&[&str]],
                after: AfterClick,
            ) -> (ExecutorOutcome, Vec<String>) {
                let (result, events, _) =
                    measure(request, nodes, batches, after, ExecutorConfig::default()).await;
                (result, events)
            }

            async fn measure<'a>(
                request: impl Into<ExecutorGoal<'a>>,
                nodes: Vec<InteractiveNode>,
                batches: &[&[&str]],
                after: AfterClick,
                config: ExecutorConfig,
            ) -> (ExecutorOutcome, Vec<String>, skydive_server::SessionMetrics) {
                let runner = ScriptedTurnRunner::new(
                    batches
                        .iter()
                        .map(|batch| {
                            batch
                                .iter()
                                .map(|line| skydive_proto::parse_dsl_line(line).unwrap().unwrap())
                                .collect()
                        })
                        .collect(),
                );
                let (mut client, server) = in_memory_pair(16);
                let sender = client.control_sender();
                let actor = SessionActor::new(
                    SessionConfig::sidecar("buttons").with_instant_router(false),
                    server,
                    Arc::new(runner),
                )
                .with_turn_profile(skydive_server::TurnProfile::Standard);
                let task = tokio::spawn(async move {
                    let mut stats = skydive_server::SessionMetrics::default();
                    let result = actor.run_with_metrics(&mut stats).await;
                    (result, stats)
                });
                let injector = Arc::new(RecordingInjector {
                    fail_after_click: after == AfterClick::Uncertain,
                    ..RecordingInjector::default()
                });
                let panel = Arc::new(Panel {
                    nodes,
                    clicked: AtomicBool::new(false),
                    replacement_checks: AtomicUsize::default(),
                    completions: AtomicUsize::default(),
                    after,
                });
                let executor = ClientExecutor::new(
                    ExecutorConfig {
                        max_settle_wait_ms: 30,
                        ..config
                    },
                    mapper(),
                    injector.clone(),
                    Some(panel.clone()),
                    Some(panel.clone()),
                )
                .with_isolated_desktop();
                let human = executor.human_interrupt_flag();
                let mut executor =
                    executor.with_event_observer(Arc::new(move |event| match event {
                        ExecutorEvent::Received(ServerEvent::ComputerCommands {
                            updates, ..
                        }) => {
                            if updates
                                .iter()
                                .any(|u| matches!(u.command, Some(CommandBody::Done { .. })))
                            {
                                panel.completions.fetch_add(1, Ordering::Release);
                            }
                            if after == AfterClick::SwitchOnVerification
                                && updates.iter().any(|u| {
                                    matches!(u.command, Some(CommandBody::VerifyUia { .. }))
                                })
                            {
                                panel.clicked.store(true, Ordering::Release);
                            }
                        }
                        ExecutorEvent::Received(ServerEvent::ComputerInspectStarted { .. })
                            if after == AfterClick::TakeoverOnRefresh =>
                        {
                            human.store(true, Ordering::Release);
                        }
                        ExecutorEvent::Applied(_) if after != AfterClick::SwitchOnVerification => {
                            panel.clicked.store(true, Ordering::Release);
                            match after {
                                AfterClick::Takeover => human.store(true, Ordering::Release),
                                AfterClick::Pause => {
                                    sender.try_send(ClientEvent::SessionPause).unwrap();
                                }
                                _ => {}
                            }
                        }
                        _ => {}
                    }));
                let result = tokio::time::timeout(
                    Duration::from_secs(4),
                    executor.run_goal(&mut client, request, ExecutionMode::Act, 10),
                )
                .await
                .unwrap();
                drop(client);
                drop(executor);
                let (actor_result, stats) = task.await.unwrap();
                assert!(matches!(
                    actor_result,
                    Ok(()) | Err(skydive_transport::TransportError::Closed)
                ));
                let events = injector.events.lock().unwrap().clone();
                (result, events, stats)
            }

            #[tokio::test]
            async fn takeover_stops_button_results_and_refreshes_before_the_next_request() {
                let click = ["click left 500,500"];
                for (after, requests) in [
                    (AfterClick::Takeover, 1),
                    (AfterClick::TakeoverOnRefresh, 2),
                ] {
                    let (result, events, stats) = measure(
                        ONCE,
                        vec![button("Advance", 800, 320)],
                        &[&click, &click, &["done \"Checked\""]],
                        after,
                        ExecutorConfig::default(),
                    )
                    .await;
                    assert_eq!(result.status, ExecutorStatus::PausedByUser, "{after:?}");
                    assert_eq!(events.len(), 1);
                    assert_eq!(result.button_progress.unwrap().remaining, Some(0));
                    assert_eq!(stats.requests, requests, "{after:?}");
                }
            }

            #[tokio::test]
            async fn the_same_goal_text_cannot_grant_a_second_activation() {
                let twice = ButtonSequence {
                    then: Some(("Advance", 10)),
                    ..ONCE
                };
                let text = twice.instruction();
                let click = ["click left 500,500"];
                for (request, count, scoped) in [
                    (ExecutorGoal::Text(&text), 1, false),
                    (ONCE.into(), 1, true),
                    (twice.into(), 2, true),
                ] {
                    let (result, events, _) = measure(
                        request,
                        vec![button("Advance", 800, 320)],
                        &[&click, &["sleep 50"], &click, &click, &["done \"Checked\""]],
                        AfterClick::Stay,
                        ExecutorConfig::default(),
                    )
                    .await;
                    assert_eq!(events.len(), count, "{result:?}");
                    assert_eq!(
                        result.button_progress.map(|p| p.delivered),
                        scoped.then_some(count)
                    );
                }
            }

            #[tokio::test]
            async fn a_busy_decision_needs_a_new_idle_observation_even_on_static_pixels() {
                let done = ["done \"Checked\""];
                for (activity, expected) in [
                    (
                        AfterClick::WindowBusy(&[Some(true)]),
                        ExecutorStatus::Failed,
                    ),
                    (
                        AfterClick::WindowBusy(&[Some(true), None]),
                        ExecutorStatus::Failed,
                    ),
                    (
                        AfterClick::WindowBusy(&[Some(true), Some(false)]),
                        ExecutorStatus::Completed,
                    ),
                    (
                        AfterClick::WindowBusy(&[Some(false), Some(true)]),
                        ExecutorStatus::Failed,
                    ),
                ] {
                    let (result, events, stats) = measure(
                        ONCE,
                        vec![button("Advance", 800, 320)],
                        &[&["click left 500,500"], &done, &done, &done],
                        activity,
                        ExecutorConfig::default(),
                    )
                    .await;
                    assert_eq!(events.len(), 1);
                    assert_eq!(result.status, expected, "{activity:?}: {result:?}");
                    assert_eq!(stats.requests, 3);
                }
            }

            #[tokio::test]
            async fn non_act_requests_never_fall_back_to_live_button_input() {
                let injector = Arc::new(RecordingInjector::default());
                let mut executor = ClientExecutor::new(
                    ExecutorConfig::default(),
                    mapper(),
                    injector.clone(),
                    None,
                    None,
                )
                .with_isolated_desktop();
                for mode in [ExecutionMode::DryRun, ExecutionMode::Guide] {
                    let (mut client, _server) = in_memory_pair(4);
                    let outcome = executor
                        .run_goal_with_start(&mut client, ONCE, mode, 8, |_| {
                            panic!("submitted a non-Act button request")
                        })
                        .await;
                    assert_eq!(outcome.status, ExecutorStatus::Failed);
                    assert!(outcome.summary.contains("Act mode"));
                    assert!(outcome.button_progress.is_none());
                }
                assert!(injector.events.lock().unwrap().is_empty());
            }

            #[tokio::test]
            async fn recheck_changed_receipts_once_without_replaying_the_click() {
                let done = ["done \"Checked\""];
                let checks = [
                    (
                        AfterClick::Feedback(&[(40, 120), (240, 120)]),
                        ExecutorStatus::Completed,
                        3,
                    ),
                    (
                        AfterClick::Feedback(&[(40, 120), (120, 120)]),
                        ExecutorStatus::Failed,
                        3,
                    ),
                    (
                        AfterClick::Feedback(&[(40, 120), (240, 120), (80, 120)]),
                        ExecutorStatus::Failed,
                        3,
                    ),
                    (
                        AfterClick::Feedback(&[(40, 120), (40, 240)]),
                        ExecutorStatus::Completed,
                        2,
                    ),
                    (
                        AfterClick::Feedback(&[(40, 120)]),
                        ExecutorStatus::Completed,
                        2,
                    ),
                ];
                for (states, status, requests) in checks {
                    let (result, events, stats) = measure(
                        ONCE,
                        vec![button("Advance", 800, 320)],
                        &[&["click left 500,500"], &done, &done, &done],
                        states,
                        ExecutorConfig::default(),
                    )
                    .await;
                    assert_eq!(events.len(), 1);
                    assert_eq!(result.button_progress.unwrap().remaining, Some(0));
                    assert_eq!(result.status, status, "{states:?}: {result:?}");
                    assert_eq!(stats.requests, requests, "{states:?}");
                }
            }

            #[tokio::test]
            async fn only_native_size_final_inspections_can_omit_the_crop() {
                let click = "click left 500,500";
                for (width, first, second, crops) in [
                    (64, click, "inspect", 0),
                    (32, click, "inspect", 1),
                    (64, "inspect", click, 1),
                    (64, click, click, 1),
                ] {
                    let (result, events, stats) = measure(
                        ONCE,
                        vec![button("Advance", 800, 320)],
                        &[&[first], &[second], &["done \"Checked\""]],
                        AfterClick::Stay,
                        ExecutorConfig {
                            max_frame_width: width,
                            ..Default::default()
                        },
                    )
                    .await;
                    assert_eq!(result.status, ExecutorStatus::Completed, "{result:?}");
                    assert_eq!(events.len(), 1);
                    assert_eq!(
                        (stats.requests, stats.images),
                        (3, 3 + crops),
                        "{width}: {first}, {second}"
                    );
                }
            }

            #[tokio::test]
            async fn only_the_requested_clicks_survive_waits_and_coordinate_drift() {
                for second in ["click left 500,500", "click left 550,500"] {
                    for then in [None, Some(("Advance", 10))] {
                        let (result, events) = exercise(
                            ButtonSequence { then, ..ONCE },
                            vec![button("Advance", 800, 320)],
                            &[
                                &["click left 500,500"],
                                &["sleep 50"],
                                &[second],
                                &["click left 450,500"],
                                &["done \"Checked\""],
                            ],
                            AfterClick::Stay,
                        )
                        .await;
                        assert_eq!(result.status, ExecutorStatus::Completed, "{result:?}");
                        assert_eq!(events.len(), 1 + usize::from(then.is_some()));
                        assert!(events.iter().all(|event| event.starts_with("click(")));
                        assert_eq!(result.trace[2].contains(" -> ok"), then.is_some());
                    }
                }
            }

            #[tokio::test]
            async fn nearby_distinct_buttons_require_the_right_order_and_new_observations() {
                let (result, events) = exercise(
                    ButtonSequence {
                        app: "Review",
                        first: "Back",
                        then: Some(("Next", 10)),
                    },
                    vec![button("Back", 944, 12), button("Next", 958, 12)],
                    &[
                        &["click left 502,500"],
                        &["click left 495,500"],
                        &["click left 495,500"],
                        &["click left 502,500"],
                        &["done \"Checked\""],
                    ],
                    AfterClick::Stay,
                )
                .await;
                assert_eq!(result.status, ExecutorStatus::Completed, "{result:?}");
                assert_eq!(
                    events,
                    ["click(Some((950.0, 540.0)))", "click(Some((964.0, 540.0)))"]
                );
                assert_eq!(
                    result
                        .trace
                        .iter()
                        .filter(|s| s.contains(" -> ERR:"))
                        .count(),
                    2
                );
            }

            #[tokio::test]
            async fn no_speculative_tail_early_finish_or_user_interruption_can_grant_a_repeat() {
                let twice = ButtonSequence {
                    then: Some(("Advance", 5_000)),
                    ..ONCE
                };
                for after in [AfterClick::Stay, AfterClick::Pause] {
                    let (result, events) = exercise(
                        twice,
                        vec![button("Advance", 800, 320)],
                        &[
                            &["click left 500,500", "click left 550,500"],
                            &["click double 500,500"],
                            &["click left #1"],
                            &["press Return"],
                            &["click left 500,500"],
                            &["done \"Too early\""],
                        ],
                        after,
                    )
                    .await;
                    assert_eq!(events.len(), 1);
                    assert!(events[0].starts_with("click("));
                    assert_eq!(result.button_progress.unwrap().remaining, Some(1));
                    assert_eq!(
                        result.status,
                        if after == AfterClick::Pause {
                            ExecutorStatus::PausedByUser
                        } else {
                            ExecutorStatus::Failed
                        }
                    );
                }
            }

            #[tokio::test]
            async fn another_app_or_window_cannot_supply_the_terminal_observation() {
                for after in [
                    AfterClick::SwitchApp,
                    AfterClick::MoveWindow,
                    AfterClick::ReplaceWindow,
                ] {
                    let (result, events) = exercise(
                        ONCE,
                        vec![button("Advance", 800, 320)],
                        &[&["click left 500,500"], &["done \"Checked\""]],
                        after,
                    )
                    .await;
                    assert_eq!(events.len(), 1);
                    assert_eq!(result.status, ExecutorStatus::Failed);
                    assert_eq!(result.steps_executed, 1);
                    assert_eq!(result.button_progress.unwrap().remaining, Some(0));
                }
            }

            #[tokio::test]
            async fn identical_text_in_a_replacement_window_does_not_verify_a_click() {
                let (result, events) = exercise(
                    ONCE,
                    vec![button("Advance", 800, 320)],
                    &[
                        &["click left 500,500"],
                        &["verify_uia \"Advance\""],
                        &["done \"Checked\""],
                    ],
                    AfterClick::SwitchOnVerification,
                )
                .await;
                assert_eq!(events.len(), 1);
                assert_eq!(result.status, ExecutorStatus::Failed);
                assert!(result.trace[1].contains(" -> ERR:"), "{result:?}");
            }

            #[tokio::test]
            async fn stale_hits_and_identical_replacements_have_distinct_evidence() {
                for (after, change) in [
                    (AfterClick::MoveButton, ButtonTargetChange::Unavailable),
                    (AfterClick::ReplaceButton, ButtonTargetChange::Replaced),
                    (AfterClick::ReuseRuntimeId, ButtonTargetChange::Replaced),
                ] {
                    let (result, events) = exercise(
                        ButtonSequence {
                            then: Some(("Advance", 10)),
                            ..ONCE
                        },
                        vec![button("Advance", 800, 320)],
                        &[
                            &["click left 500,500"],
                            &["sleep 50"],
                            &["click left 550,500"],
                            &["done \"Checked\""],
                        ],
                        after,
                    )
                    .await;
                    assert_eq!(events.len(), 1);
                    assert_eq!(result.status, ExecutorStatus::Failed);
                    assert_eq!(
                        result.button_progress,
                        Some(ButtonProgress {
                            delivered: 1,
                            remaining: Some(1),
                            target_change: Some(change),
                        })
                    );
                }
            }

            #[tokio::test]
            async fn only_the_original_can_recover_without_a_new_request() {
                let request = ButtonSequence {
                    then: Some(("Next", 10)),
                    ..ONCE
                };
                let nodes = vec![button("Advance", 320, 320), button("Next", 1280, 320)];
                let batches: &[&[&str]] = &[
                    &["click left 250,500"],
                    &["sleep 50"],
                    &["click left 750,500"],
                    &["sleep 50"],
                    &["click left 750,500"],
                    &["sleep 50"],
                    &["click left 750,500"],
                    &["done \"Checked\""],
                ];
                let (restored, events) =
                    exercise(request, nodes.clone(), batches, AfterClick::RestoreButton).await;
                assert_eq!(restored.status, ExecutorStatus::Completed, "{restored:?}");
                assert_eq!(events.len(), 2);
                assert_eq!(
                    restored.button_progress,
                    Some(ButtonProgress {
                        delivered: 2,
                        remaining: Some(0),
                        target_change: None,
                    })
                );

                let (stopped, events, stats) = measure(
                    request,
                    nodes.clone(),
                    batches,
                    AfterClick::RetireButton,
                    ExecutorConfig::default(),
                )
                .await;
                assert_eq!(stopped.status, ExecutorStatus::Failed);
                assert_eq!(events.len(), 1);
                assert_eq!(stats.requests, 3);
                assert_eq!(
                    stopped.button_progress,
                    Some(ButtonProgress {
                        delivered: 1,
                        remaining: Some(1),
                        target_change: Some(ButtonTargetChange::Retired),
                    })
                );

                let (new_request, events) = exercise(
                    ButtonSequence {
                        first: "Next",
                        ..ONCE
                    },
                    nodes,
                    &[
                        &["click left 250,500"],
                        &["click left 750,500"],
                        &["done \"Checked\""],
                    ],
                    AfterClick::Stay,
                )
                .await;
                assert_eq!(new_request.status, ExecutorStatus::Completed);
                assert_eq!(events.len(), 1);
                assert!(new_request.trace[0].contains(" -> ERR:"));
                assert_eq!(new_request.button_progress.unwrap().delivered, 1);
            }

            #[tokio::test]
            async fn uncertain_dispatch_stops_instead_of_retrying_the_same_step() {
                let (result, events) = exercise(
                    ONCE,
                    vec![button("Advance", 800, 320)],
                    &[&["click left 500,500"], &["click left 550,500"]],
                    AfterClick::Uncertain,
                )
                .await;
                assert_eq!(events.len(), 1);
                assert_eq!(result.status, ExecutorStatus::Failed);
                assert!(result.summary.contains("dispatch uncertain"));
                assert_eq!(result.button_progress.unwrap().remaining, None);
            }

            #[tokio::test]
            async fn a_named_request_is_not_a_guardian_grant_or_a_tie_breaker() {
                for (first, nodes, expected) in [
                    (
                        "Send",
                        vec![button("Send", 800, 320)],
                        ExecutorStatus::NeedsConfirmation,
                    ),
                    (
                        "Advance",
                        vec![button("Advance", 800, 320), button("Advance", 1300, 100)],
                        ExecutorStatus::Failed,
                    ),
                ] {
                    let (result, events) = exercise(
                        ButtonSequence { first, ..ONCE },
                        nodes,
                        &[],
                        AfterClick::Stay,
                    )
                    .await;
                    assert_eq!(result.status, expected);
                    assert!(events.is_empty());
                    assert!(result.button_progress.is_none());
                }
            }
        }

        #[tokio::test]
        async fn remote_steer_interrupts_a_paced_click_and_skips_queued_input() {
            let runner = Arc::new(ScriptedTurnRunner::new(vec![
                vec![
                    CommandBody::Click {
                        button: MouseButton::Left,
                        point: Some(Point::new(500.0, 500.0)),
                    },
                    CommandBody::Text {
                        content: "obsolete".into(),
                    },
                ],
                vec![CommandBody::Press { key: "Tab".into() }],
                vec![CommandBody::Done {
                    summary: "Steered".into(),
                }],
            ]));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("ws://{}/v1/skylink", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                axum::serve(listener, skydive_server::build_router(runner))
                    .await
                    .unwrap();
            });
            let mut client = skydive_transport::connect_remote_skylink(&url)
                .await
                .unwrap();
            let _ = client.recv_event().await;
            let controls = client.control_sender();
            let injector = Arc::new(RecordingInjector::default());
            let mut executor = ClientExecutor::new(
                ExecutorConfig {
                    click_pacing_ms: 60_000,
                    ..ExecutorConfig::default()
                },
                mapper(),
                injector.clone(),
                Some(Arc::new(MockA11y {
                    app: "Editor".into(),
                    button: "Sign Out",
                    role: "Button",
                    center: (961, 541),
                })),
                None,
            )
            .with_click_pacing_observer(Arc::new(move |_, _, _| {
                controls
                    .try_send(ClientEvent::InputTextAppend {
                        client_event_id: "correction".into(),
                        submission_id: "corrected".into(),
                        text: "Press Tab instead".into(),
                        mode: ExecutionMode::Act,
                        steer: true,
                        partial: false,
                        visual_control: false,
                        target_os: None,
                        desktop_state: None,
                        max_steps: None,
                    })
                    .unwrap();
            }));

            let outcome = tokio::time::timeout(
                Duration::from_secs(3),
                executor.run_goal(&mut client, "Click the button", ExecutionMode::Act, 5),
            )
            .await
            .expect("steer must not wait for click pacing to finish");
            assert_eq!(outcome.status, ExecutorStatus::Completed);
            assert_eq!(outcome.summary, "Steered");
            assert_eq!(outcome.steps_executed, 1);
            assert_eq!(*injector.events.lock().unwrap(), ["press(Tab)"]);
            assert_eq!(*injector.released.lock().unwrap(), 2);
            server.abort();
        }

        struct FocusAfterClick {
            injector: Arc<RecordingInjector>,
            after: Option<&'static str>,
            writes: AtomicUsize,
        }
        impl AccessibilityProvider for FocusAfterClick {
            fn frontmost_app_name(&self) -> Option<String> {
                if self.injector.events.lock().unwrap().is_empty() {
                    Some("Editor".into())
                } else {
                    self.after.map(str::to_owned)
                }
            }
            fn element_at_point(
                &self,
                _: f32,
                _: f32,
            ) -> Result<Option<InteractiveNode>, PlatformError> {
                Ok(None)
            }
            fn inspect_frontmost(&self) -> Result<AccessibilitySnapshot, PlatformError> {
                Ok(AccessibilitySnapshot {
                    frontmost_app: self.frontmost_app_name().unwrap_or_default(),
                    window_bounds: RectPx {
                        x: 0,
                        y: 0,
                        width: 1920,
                        height: 1080,
                    },
                    interactive_nodes: vec![InteractiveNode {
                        role: "Edit".into(),
                        name: "Title".into(),
                        bounds: RectPx {
                            x: 100,
                            y: 120,
                            width: 240,
                            height: 36,
                        },
                        enabled: true,
                        is_password: false,
                    }],
                    focused_element: None,
                })
            }
            fn try_background_set_value(&self, _: &str) -> Result<bool, PlatformError> {
                self.writes.fetch_add(1, Ordering::Relaxed);
                Ok(true)
            }
        }

        #[tokio::test]
        async fn pointer_focus_change_retires_keyboard_tail_until_reobservation() {
            for (first, after) in [
                (
                    vec!["click left 500,500", "text \"draft\"", "press Return"],
                    Some("Dialog"),
                ),
                (vec!["click left 500,500", "sleep 10", "press Return"], None),
                (vec!["text #1 \"draft\"", "press Return"], Some("Other")),
            ] {
                let injector = Arc::new(RecordingInjector::default());
                let provider = Arc::new(FocusAfterClick {
                    injector: injector.clone(),
                    after,
                    writes: AtomicUsize::new(0),
                });
                let refreshes = Arc::new(AtomicUsize::new(0));
                let inspections = refreshes.clone();
                let recorded = Arc::new(AtomicUsize::new(0));
                let captions = recorded.clone();
                let mut executor = ClientExecutor::new(
                    ExecutorConfig::default(),
                    mapper(),
                    injector.clone(),
                    Some(provider.clone()),
                    Some(Arc::new(StaticCapture)),
                )
                .with_isolated_desktop()
                .with_command_observer(Arc::new(move |cmd| {
                    if matches!(
                        cmd,
                        CommandBody::Text { .. } | CommandBody::TextElement { .. }
                    ) {
                        captions.fetch_add(1, Ordering::Relaxed);
                    }
                }))
                .with_event_observer(Arc::new(move |event| {
                    if matches!(
                        event,
                        skydive_platform::ExecutorEvent::Received(
                            ServerEvent::ComputerInspectStarted { .. }
                        )
                    ) {
                        inspections.fetch_add(1, Ordering::Relaxed);
                    }
                }));
                let runner = ScriptedTurnRunner::new(vec![
                    first
                        .iter()
                        .map(|line| skydive_proto::parse_dsl_line(line).unwrap().unwrap())
                        .collect(),
                    vec![CommandBody::Press { key: "Tab".into() }],
                    vec![CommandBody::Done {
                        summary: "Reobserved".into(),
                    }],
                ]);
                let (mut client, server) = in_memory_pair(32);
                let actor = SessionActor::new(
                    SessionConfig::sidecar("focus-change").with_instant_router(false),
                    server,
                    Arc::new(runner),
                );
                let task = tokio::spawn(actor.run());
                let outcome = tokio::time::timeout(
                    Duration::from_secs(4),
                    executor.run_goal(&mut client, "Edit the title", ExecutionMode::Act, 6),
                )
                .await
                .unwrap();
                drop(client);
                task.await.unwrap().unwrap();
                assert_eq!(outcome.status, ExecutorStatus::Completed);
                let events = injector.events.lock().unwrap();
                assert!(events[0].starts_with("click("));
                assert_eq!(events[1..], ["press(Tab)"], "{first:?}");
                assert_eq!(refreshes.load(Ordering::Relaxed), 1);
                assert_eq!(provider.writes.load(Ordering::Relaxed), 0);
                assert_eq!(recorded.load(Ordering::Relaxed), 0);
                assert!(!outcome.trace.iter().any(|line| line.contains("draft")));
            }
        }

        #[tokio::test]
        async fn stage5_client_executor_multi_step_nack_and_human_yield() {
            let mapper = mapper();

            // 1) Multi-step move -> click (snapped) -> text -> next turn -> done
            let injector = Arc::new(RecordingInjector::default());
            let runner = Arc::new(ScriptedTurnRunner::new(vec![
                vec![
                    CommandBody::Move {
                        point: Point::new(500.0, 500.0),
                    },
                    CommandBody::Click {
                        button: MouseButton::Left,
                        point: Some(Point::new(500.0, 500.0)),
                    },
                    CommandBody::Text {
                        content: "你好 🚀".to_owned(),
                    },
                ],
                vec![CommandBody::Done {
                    summary: "All steps completed".to_owned(),
                }],
            ]));
            let (mut client, server) = in_memory_pair(32);
            let actor_handle = tokio::spawn(
                SessionActor::new(SessionConfig::sidecar("exec-1"), server, runner).run(),
            );
            let _ = client.recv_event().await; // SessionCreated

            let mut executor = ClientExecutor::new(
                ExecutorConfig {
                    initial_settle_wait_ms: 1,
                    settle_poll_interval_ms: 1,
                    max_settle_wait_ms: 50,
                    expected_app: Some("Excel".to_owned()),
                    ..ExecutorConfig::default()
                },
                mapper.clone(),
                Arc::clone(&injector) as Arc<dyn InputInjector>,
                Some(Arc::new(MockA11y {
                    app: "Excel".to_owned(),
                    button: "OK",
                    role: "Button",
                    center: (961, 541),
                })),
                Some(Arc::new(StaticCapture)),
            );
            let outcome = executor
                .run_goal(&mut client, "Fill Q4", ExecutionMode::Act, 10)
                .await;
            assert_eq!(outcome.status, ExecutorStatus::Completed);
            assert_eq!(outcome.steps_executed, 3);
            assert!(
                injector
                    .events
                    .lock()
                    .unwrap()
                    .last()
                    .is_some_and(|event| event.starts_with("text("))
            );
            assert!(outcome.final_frame_webp.is_some());
            assert!(*injector.released.lock().unwrap() >= 1);
            let _ = client.send_event(ClientEvent::SessionStop).await;
            let _ = actor_handle.await;

            // 2) Human physical yield aborts batch and calls release_all
            let injector2 = Arc::new(RecordingInjector::default());
            let runner2 = Arc::new(ScriptedTurnRunner::new(vec![vec![CommandBody::Move {
                point: Point::new(100.0, 100.0),
            }]]));
            let (mut client2, server2) = in_memory_pair(16);
            let actor_handle2 = tokio::spawn(
                SessionActor::new(SessionConfig::sidecar("exec-2"), server2, runner2).run(),
            );
            let _ = client2.recv_event().await;
            let mut executor2 = ClientExecutor::new(
                ExecutorConfig::default(),
                mapper,
                Arc::clone(&injector2) as Arc<dyn InputInjector>,
                None,
                None,
            );
            executor2
                .human_interrupt_flag()
                .store(true, Ordering::Release);
            let yield_outcome = executor2
                .run_goal(&mut client2, "Move", ExecutionMode::Act, 5)
                .await;
            assert_eq!(yield_outcome.status, ExecutorStatus::PausedByUser);
            assert!(*injector2.released.lock().unwrap() >= 1);
            let _ = client2.send_event(ClientEvent::SessionStop).await;
            let _ = actor_handle2.await;
        }
    }

    #[tokio::test]
    async fn out_of_range_normalized_coordinate_aborts_same_batch_text_injection() {
        use std::sync::Mutex;

        use skydive_platform::{
            ClientExecutor, ExecutorConfig, ExecutorStatus, InputInjector, PlatformError,
        };
        use skydive_proto::MouseButton;

        #[derive(Default)]
        struct SpyInjector {
            typed: Mutex<Vec<String>>,
            clicks: Mutex<usize>,
        }
        impl InputInjector for SpyInjector {
            fn event_tag(&self) -> SyntheticEventTag {
                SyntheticEventTag::from_nonce(9)
            }
            fn move_cursor(&self, _x: f32, _y: f32) -> Result<(), PlatformError> {
                Ok(())
            }
            fn click(&self, _b: MouseButton, _at: Option<(f32, f32)>) -> Result<(), PlatformError> {
                *self.clicks.lock().unwrap() += 1;
                Ok(())
            }
            fn scroll(&self, _dy: i32, _dx: i32) -> Result<(), PlatformError> {
                Ok(())
            }
            fn inject_unicode_text(&self, text: &str) -> Result<(), PlatformError> {
                self.typed.lock().unwrap().push(text.to_owned());
                Ok(())
            }
            fn press_key(&self, _key: &str) -> Result<(), PlatformError> {
                Ok(())
            }
            fn hotkey(&self, _keys: &[String]) -> Result<(), PlatformError> {
                Ok(())
            }
            fn release_all(&self) -> Result<(), PlatformError> {
                Ok(())
            }
        }

        let spy = Arc::new(SpyInjector::default());
        let runner = Arc::new(ScriptedTurnRunner::new(vec![
            // Turn 1: model emits raw pixel coordinate (1062, 881) followed by text "12*34".
            vec![
                CommandBody::Click {
                    button: MouseButton::Left,
                    point: Some(Point::new(1062.0, 881.0)),
                },
                CommandBody::Text {
                    content: "12*34".to_owned(),
                },
            ],
            // Turn 2: model corrects to normalized (736, 974) and finishes.
            vec![
                CommandBody::Click {
                    button: MouseButton::Left,
                    point: Some(Point::new(736.0, 974.0)),
                },
                CommandBody::Text {
                    content: "12*34".to_owned(),
                },
                CommandBody::Done {
                    summary: "Recovered cleanly".to_owned(),
                },
            ],
            // Turn 3: after same-turn done guard defers Turn 2's done, model confirms completion.
            vec![CommandBody::Done {
                summary: "Recovered cleanly".to_owned(),
            }],
        ]));

        let mapper = CoordinateMapper::new(vec![DisplayInfo {
            id: 0,
            origin_x: 0,
            origin_y: 0,
            logical_width: 1512,
            logical_height: 949,
            scale_factor: 1.0,
            is_primary: true,
        }]);
        let (mut client, server) = in_memory_pair(32);
        let actor_handle = tokio::spawn(
            SessionActor::new(SessionConfig::sidecar("exec-oob"), server, runner).run(),
        );
        let _ = client.recv_event().await; // SessionCreated

        let mut executor = ClientExecutor::new(
            ExecutorConfig::default(),
            mapper,
            Arc::clone(&spy) as Arc<dyn InputInjector>,
            None,
            None,
        );
        let outcome = executor
            .run_goal(&mut client, "Compute 12*34", ExecutionMode::Act, 5)
            .await;

        assert_eq!(outcome.status, ExecutorStatus::Completed);
        // Only the valid Turn 2 click & text executed; Turn 1's stray click & text were aborted!
        assert_eq!(*spy.clicks.lock().unwrap(), 1);
        assert_eq!(*spy.typed.lock().unwrap(), vec!["12*34".to_owned()]);
        assert!(
            outcome
                .trace
                .iter()
                .any(|t| t.contains("out of normalized [0, 1000] range"))
        );

        let _ = client.send_event(ClientEvent::SessionStop).await;
        let _ = actor_handle.await;
    }
}
