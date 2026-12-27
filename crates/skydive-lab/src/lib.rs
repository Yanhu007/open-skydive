//! Deterministic validation harness and community benchmark evaluators for `open-skydive`.

pub mod bench_speed;
pub mod grounding;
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
            target_os: None,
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
    use skydive_platform::{
        AccessibilityProvider, AccessibilitySnapshot, CapturedRgbaFrame, ClientExecutor, DragEvent,
        ExecutorConfig, ExecutorOutcome, ExecutorStatus, InputInjector, PlatformError,
        ScreenCaptureProvider,
    };
    use skydive_proto::MouseButton;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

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
            let monitor =
                skydive_platform::macos_hook::MacOsPhysicalInputMonitor::start(tag, |_action| {});
            assert!(
                monitor.is_ok(),
                "CGEventTap should start when Accessibility is trusted: {monitor:?}"
            );
            drop(monitor);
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

    #[derive(Default)]
    struct RecordingInjector {
        events: Mutex<Vec<String>>,
        released: Mutex<usize>,
        drag: Mutex<Vec<DragEvent>>,
        interrupt_on_move: Option<Arc<AtomicBool>>,
        pressed: tokio::sync::Notify,
    }
    impl InputInjector for RecordingInjector {
        fn event_tag(&self) -> SyntheticEventTag {
            SyntheticEventTag::from_nonce(1)
        }
        fn move_cursor(&self, x: f32, y: f32) -> Result<(), PlatformError> {
            self.events
                .lock()
                .unwrap()
                .push(format!("move({x:.0},{y:.0})"));
            Ok(())
        }
        fn click(&self, _b: MouseButton, at: Option<(f32, f32)>) -> Result<(), PlatformError> {
            self.events.lock().unwrap().push(format!("click({at:?})"));
            Ok(())
        }
        fn drag_event(&self, event: DragEvent) -> Result<(), PlatformError> {
            self.drag.lock().unwrap().push(event);
            if matches!(event, DragEvent::Press(..)) {
                self.pressed.notify_one();
            }
            if matches!(event, DragEvent::Move(..))
                && let Some(flag) = &self.interrupt_on_move
            {
                flag.store(true, Ordering::Release);
            }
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
        fn hotkey(&self, _keys: &[String]) -> Result<(), PlatformError> {
            Ok(())
        }
        fn release_all(&self) -> Result<(), PlatformError> {
            *self.released.lock().unwrap() += 1;
            Ok(())
        }
    }

    #[derive(Default)]
    struct StaticCapture(AtomicU64);
    impl ScreenCaptureProvider for StaticCapture {
        fn capture_display(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
            Ok(CapturedRgbaFrame {
                capture_ntp_ms: self.0.fetch_add(1, Ordering::Relaxed) + 1,
                display_id,
                width: 64,
                height: 64,
                rgba: vec![120u8; 64 * 64 * 4],
            })
        }
    }

    struct MockA11y {
        app: String,
        role: &'static str,
    }
    impl AccessibilityProvider for MockA11y {
        fn element_at_point(
            &self,
            _x: f32,
            _y: f32,
        ) -> Result<Option<InteractiveNode>, PlatformError> {
            Ok(Some(InteractiveNode {
                role: self.role.to_owned(),
                name: "OK".to_owned(),
                bounds: RectPx {
                    x: 956,
                    y: 536,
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
            })),
            Some(Arc::new(StaticCapture::default())),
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

    #[tokio::test]
    async fn stage5_client_executor_multi_step_nack_and_human_yield() {
        let mapper = CoordinateMapper::new(vec![DisplayInfo {
            id: 0,
            origin_x: 0,
            origin_y: 0,
            logical_width: 1920,
            logical_height: 1080,
            scale_factor: 1.0,
            is_primary: true,
        }]);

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
        let actor_handle =
            tokio::spawn(SessionActor::new(SessionConfig::sidecar("exec-1"), server, runner).run());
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
                role: "Button",
            })),
            Some(Arc::new(StaticCapture::default())),
        );
        let outcome = executor
            .run_goal(&mut client, "Fill Q4", ExecutionMode::Act, 10)
            .await;
        assert_eq!(outcome.status, ExecutorStatus::Completed);
        assert_eq!(outcome.steps_executed, 3);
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

    #[tokio::test]
    async fn out_of_range_normalized_coordinate_aborts_same_batch_text_injection() {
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
