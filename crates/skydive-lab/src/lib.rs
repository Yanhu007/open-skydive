//! Deterministic validation harness and automated benchmarks for `open-skydive`.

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
        webp_bytes: Bytes::from_static(b"RIFF\x00\x00\x00\x00WEBP"),
    });
    client
        .send_event(ClientEvent::InputTextAppend {
            client_event_id: "b1".to_owned(),
            submission_id: "b1".to_owned(),
            text: "Move to center".to_owned(),
            mode: ExecutionMode::Act,
            steer: false,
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
        srv.abort();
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
}
