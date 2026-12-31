//! OS abstraction layer for screen capture, magic-tagged input injection,
//! `16x16` perceptual settlement detection, multi-DPI coordinate mapping,
//! and accessibility inspection.

pub mod app_notes;
mod buttons;
pub mod capture;
pub mod capture_ring;
pub mod coordinates;
mod drag;
pub mod executor;
mod held_key;
pub mod hotkey;
pub mod ink_tracking;
pub mod input_guards;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "macos")]
pub mod macos_accessibility;
#[cfg(target_os = "macos")]
pub mod macos_capture;
#[cfg(target_os = "macos")]
pub mod macos_hook;
pub mod magic_tag;
mod observation;
pub mod permissions_guide;
pub mod recorder;
pub mod remote_executor;
pub mod secure_mask;
pub mod settlement;
pub mod speech;
pub mod trace_log;
pub mod traits;
mod visual_control;
pub mod voice;
#[cfg(target_os = "windows")]
pub mod windows;
#[cfg(target_os = "windows")]
pub mod windows_accessibility;
#[cfg(target_os = "windows")]
pub mod windows_capture;
#[cfg(target_os = "windows")]
pub mod windows_clipboard;
#[cfg(target_os = "windows")]
pub mod windows_dxgi;
#[cfg(target_os = "windows")]
pub mod windows_hook;

pub use app_notes::{AppNotesStore, MAX_APP_NOTE_APPS, MAX_NOTES_PER_APP, ReadinessReport};
pub use buttons::{ButtonProgress, ButtonSequence, ButtonTargetChange};
pub use capture::{
    CapturedRgbaFrame, ComposedHit, MultiDisplayLayout, ThumbnailRegion, build_cursor_crop_payload,
    build_focused_screen_frame_payload, build_multi_display_frame_payload,
    build_screen_frame_payload, compose_multi_display_frame, current_unix_ms, diff_rgba_frame,
    downscale_rgba_if_needed, encode_rgba_to_webp,
};
pub use capture_ring::PersistentCaptureRing;
pub use coordinates::{
    CoordinateMapper, DisplayFrameFence, DisplayInfo, LiveCoordinateMapper, VirtualDesktopBounds,
    magnetic_snap_logical,
};
pub use executor::{
    ClickPacingObserver, ClientExecutor, CommandObserver, EventObserver, ExecutorConfig,
    ExecutorEvent, ExecutorGoal, ExecutorOutcome, ExecutorStatus,
};
pub use hotkey::{GlobalHotkeyGuard, GlobalHotkeySpec};
pub use ink_tracking::{AnchoredAnnotation, InkTracker, transform_command_for_window};
pub use input_guards::{
    DEFAULT_CLICK_PACING_MS, PeriodSubstitutionGuard, is_click_pacing_target,
    is_os_secure_input_enabled, needs_period_substitution_guard,
};
pub use magic_tag::{
    BASE_MAGIC_TAG, DOUBLE_ESC_WINDOW, RawInputEvent, SyntheticEventTag, YieldAction, YieldDetector,
};
pub use observation::speech_onset_preview;
pub use permissions_guide::{
    PermissionGuideCallout, PermissionStep, SystemSettingsPage, build_permission_guide,
    detect_system_settings_page,
};
pub use recorder::{
    DEFAULT_RECORDINGS_DIR, RecordedFrameMeta, RecorderOverlayHandle, SessionRecorder,
};
pub use remote_executor::{
    ChannelRemoteTransport, RemoteActionTransport, RemoteControlAction, RemoteInputExecutor,
    RemotePairingTicket, RemotePairingVerifier, compute_cert_sha256_fingerprint,
    dispatch_remote_action,
};
pub use secure_mask::{
    FrameHoldReason, FramePrivacyVerdict, PrivacyMaskPolicy, apply_privacy_masks_rgba,
    evaluate_frame_privacy, evaluate_snapshot_privacy,
};
pub use settlement::{
    FrameDiffReport, SettlementConfig, SettlementDetector, TILE_GRID_DIM, TOTAL_TILES,
};
pub use trace_log::{
    DEFAULT_TRACE_DIR, SessionTraceLogger, TraceRecord, redact_secrets, sanitize_command_for_log,
};
pub use traits::{
    AccessibilityId, AccessibilityProvider, AccessibilitySnapshot, DisplayTopologyProvider,
    DragEvent, InputInjector, PlatformError, ScreenCaptureProvider,
};
pub use voice::{
    AUDIO_SAMPLE_RATE_48K, LocalSttClient, LoopbackTarget, NoiseEscapingVad, OnnxSttModel,
    STT_SAMPLE_RATE_16K, SoundCue, SttBackend, VadConfig, VadDecision, compute_pcm16_rms,
    encode_pcm16_wav, synthesize_cue_pcm_48k, validate_loopback_stt_endpoint,
};

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use skydive_proto::{CoordMode, InteractiveNode, Point, RectPx};

    use super::*;

    #[test]
    fn multi_monitor_high_dpi_coordinate_mapping_and_magnetic_snap() {
        let displays = vec![
            DisplayInfo {
                id: 0,
                origin_x: 0,
                origin_y: 0,
                logical_width: 1920,
                logical_height: 1080,
                scale_factor: 1.5,
                is_primary: true,
            },
            DisplayInfo {
                id: 1,
                origin_x: -1440,
                origin_y: 0,
                logical_width: 1440,
                logical_height: 900,
                scale_factor: 2.0,
                is_primary: false,
            },
        ];
        let mapper = CoordinateMapper::new(displays);
        assert_eq!(mapper.virtual_bounds().min_x, -1440);
        assert_eq!(mapper.virtual_bounds().width, 3360);

        let (gx, gy) = mapper
            .to_global_logical(1, Point::new(500.0, 500.0), CoordMode::Normalized1000)
            .unwrap();
        assert!((gx - (-720.5)).abs() < 1.0);
        assert!((gy - 449.5).abs() < 1.0);

        let back = mapper.from_global_logical(1, gx, gy).unwrap();
        assert!((back.x - 500.0).abs() < 0.1);
        assert!((back.y - 500.0).abs() < 0.1);

        let (vx, vy) = mapper
            .to_win32_virtual_desktop(0, Point::new(1000.0, 1000.0), CoordMode::Normalized1000)
            .unwrap();
        assert_eq!(vx, 65_535);
        assert_eq!(vy, 65_535);

        let btn = InteractiveNode {
            role: "Button".to_owned(),
            name: "Close".to_owned(),
            bounds: RectPx {
                x: 100,
                y: 200,
                width: 16,
                height: 16,
            },
            enabled: true,
            is_password: false,
        };
        // 3 px outside left border snaps to center (108, 208).
        let snapped = magnetic_snap_logical(97.0, 205.0, &btn, 4.0).unwrap();
        assert!((snapped.0 - 108.0).abs() < 0.01);
        assert!((snapped.1 - 208.0).abs() < 0.01);
        // 10 px away does not snap.
        assert!(magnetic_snap_logical(85.0, 205.0, &btn, 4.0).is_none());

        // Large container windows (e.g. 1512x48 taskbar) must never snap to center.
        let taskbar = InteractiveNode {
            role: "Shell_TrayWnd".to_owned(),
            name: String::new(),
            bounds: RectPx {
                x: 0,
                y: 900,
                width: 1512,
                height: 48,
            },
            enabled: true,
            is_password: false,
        };
        assert!(magnetic_snap_logical(749.0, 924.0, &taskbar, 4.0).is_none());
    }

    #[test]
    fn settlement_detector_ignores_single_blinking_tile_and_flags_major_transition() {
        let mut detector = SettlementDetector::default();
        let w = 64;
        let h = 64;
        let mut frame = vec![40u8; w * h * 4];

        let r0 = detector.push_rgba_frame(w, h, &frame);
        assert!(!r0.settled);
        assert!(r0.is_major_transition);

        // Toggle only a single pixel in tile (0,0) (simulating blinking text caret).
        frame[0] = 220;
        let r1 = detector.push_rgba_frame(w, h, &frame);
        assert_eq!(r1.dirty_tiles, 1);
        assert!(!r1.settled);

        frame[0] = 40;
        let r2 = detector.push_rgba_frame(w, h, &frame);
        assert_eq!(r2.dirty_tiles, 1);
        assert!(r2.settled);

        // Flood the entire frame -> major transition resets settlement.
        frame.fill(240);
        let r3 = detector.push_rgba_frame(w, h, &frame);
        assert!(r3.is_major_transition);
        assert!(!r3.settled);
    }

    #[test]
    fn settlement_sampling_does_not_restart_at_uneven_tile_edges() {
        let (w, h) = (1537, 1031);
        let mut frame = vec![0; w * h * 4];
        let mut detector = SettlementDetector::default();
        detector.push_rgba_frame(w, h, &frame);
        // The grid splits at x=97 and y=65, but sampling stays on a 3x2 lattice.
        for (x, y) in [(96, 64), (99, 66), (1536, 1030), (193, 0), (0, 65)] {
            frame[4 * (y * w + x)] = 255;
        }
        let report = detector.push_rgba_frame(w, h, &frame);
        let mut expected = [0; 32];
        for index in [0, 17, 255] {
            expected[index / 8] |= 1 << (index % 8);
        }
        assert_eq!(report.dirty_grid_256bit, expected);
    }

    #[test]
    fn yield_detector_distinguishes_synthetic_events_and_double_esc() {
        let tag = SyntheticEventTag::from_nonce(0xDEAD_BEEF);
        let mut detector = YieldDetector::new(tag);
        let t0 = Instant::now();

        assert_eq!(
            detector.observe(
                RawInputEvent::Pointer {
                    source_tag: tag.as_u64()
                },
                t0
            ),
            YieldAction::IgnoreSynthetic
        );
        assert_eq!(
            detector.observe(RawInputEvent::Pointer { source_tag: 0 }, t0),
            YieldAction::PauseForHuman
        );
        assert_eq!(
            detector.observe(
                RawInputEvent::KeyDown {
                    source_tag: 0,
                    is_escape: true
                },
                t0
            ),
            YieldAction::PauseForHuman
        );
        // Second Esc within 1000 ms triggers unconditional abort.
        assert_eq!(
            detector.observe(
                RawInputEvent::KeyDown {
                    source_tag: 0,
                    is_escape: true
                },
                t0 + Duration::from_millis(350)
            ),
            YieldAction::AbortDoubleEsc
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn win32_unicode_inputs_encode_cjk_and_emoji_surrogate_pairs_with_magic_tag() {
        let tag = SyntheticEventTag::from_nonce(0x1234_5678);
        let text = "你好世界 🚀 =SUM(A1:A9)";
        let inputs = windows::build_unicode_inputs(text, tag);
        let expected_utf16_len = text.encode_utf16().count();
        assert_eq!(inputs.len(), expected_utf16_len * 2);
    }

    #[test]
    fn webp_encoding_and_2x_cursor_crop_roundtrip() {
        let w = 64u32;
        let h = 64u32;
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for px in rgba.chunks_exact_mut(4) {
            px[0] = 34;
            px[1] = 211;
            px[2] = 238;
            px[3] = 255;
        }
        let frame = CapturedRgbaFrame {
            capture_ntp_ms: 1234,
            display_id: 0,
            width: w,
            height: h,
            rgba,
        };
        let mut detector = SettlementDetector::default();
        let (payload, diff) = build_screen_frame_payload(&frame, &mut detector, 1440).unwrap();
        assert_eq!(&payload.webp_bytes[..4], b"RIFF");
        assert_eq!(&payload.webp_bytes[8..12], b"WEBP");
        assert_eq!(diff.dirty_tiles, 256);

        let crop = build_cursor_crop_payload(&frame, 32, 32, 32).unwrap();
        assert_eq!(crop.crop_px, 32);
        assert_eq!(&crop.webp_bytes[..4], b"RIFF");
    }

    #[test]
    fn single_display_scaling_preserves_pixel_phase_and_rejects_missing_rows() {
        let mut frame = CapturedRgbaFrame {
            capture_ntp_ms: 1234,
            display_id: 3,
            width: 7,
            height: 5,
            rgba: (0..35_u8).flat_map(|n| [n, 0, 0, 255]).collect(),
        };
        let mut detector = SettlementDetector::default();
        let publish = |frame: &CapturedRgbaFrame, detector: &mut SettlementDetector| {
            build_multi_display_frame_payload(frame, &[], detector, 4, 17)
        };
        let (payload, _, layout) = publish(&frame, &mut detector).unwrap();
        assert!(layout.is_none());
        assert_eq!((payload.display_id, payload.frame_generation), (3, 17));
        let image = image::load_from_memory(&payload.webp_bytes)
            .unwrap()
            .into_rgba8();
        assert_eq!(image.dimensions(), (4, 2));
        assert_eq!(
            image.pixels().map(|p| p[0]).collect::<Vec<_>>(),
            [0, 1, 3, 5, 14, 15, 17, 19]
        );
        frame.rgba.truncate(7 * 4);
        assert!(matches!(
            publish(&frame, &mut detector),
            Err(PlatformError::Capture(_))
        ));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_utf16_chunking_preserves_cjk_and_emoji_surrogate_pairs() {
        let text = "你好世界 🚀 =SUM(A1:A9) 测试超长文本分块与代理对完整性 🎉🔥";
        let chunks = macos::chunk_utf16_for_cgevent(text);
        assert!(chunks.len() >= 2);
        let mut reconstructed = String::new();
        for chunk in chunks {
            assert!(chunk.len() <= 20);
            reconstructed.push_str(&String::from_utf16(&chunk).expect("valid UTF-16 chunk"));
        }
        assert_eq!(reconstructed, text);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_keymap_and_window_exclusion_registry() {
        assert_eq!(macos::map_key_to_macos_vk("Return"), Some(0x24));
        assert_eq!(macos::map_key_to_macos_vk("Escape"), Some(0x35));
        assert_eq!(macos::map_key_to_macos_vk("cmd"), Some(0x37));
        assert_eq!(macos::map_key_to_macos_vk("a"), Some(0x00));

        macos::register_excluded_window_id(999_991);
        assert!(macos::excluded_window_ids().contains(&999_991));
        macos::unregister_excluded_window_id(999_991);
        assert!(!macos::excluded_window_ids().contains(&999_991));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_topology_capture_and_accessibility_smoke() {
        let topo = macos_capture::MacOsDisplayTopology::new();
        let displays = topo.displays().unwrap();
        assert!(!displays.is_empty());
        assert!(displays[0].is_primary);
        assert!(displays[0].logical_width > 0);
        assert!(displays[0].logical_height > 0);
        assert!(displays[0].scale_factor >= 1.0);

        let tcc = macos::check_tcc_permissions();
        if tcc.screen_recording {
            let cap = macos_capture::MacOsDesktopCapture::new();
            let frame = cap.capture_display(0).unwrap();
            assert!(frame.width > 0 && frame.height > 0);
            let mut det = SettlementDetector::default();
            let (payload, _diff) = build_screen_frame_payload(&frame, &mut det, 1440).unwrap();
            assert_eq!(&payload.webp_bytes[..4], b"RIFF");
            assert_eq!(&payload.webp_bytes[8..12], b"WEBP");

            // Exercise the excluded-window capture path as well.
            macos::register_excluded_window_id(999_992);
            let excluded_frame = cap.capture_display(0).unwrap();
            macos::unregister_excluded_window_id(999_992);
            assert!(excluded_frame.width > 0 && excluded_frame.height > 0);
        }
        if tcc.accessibility {
            let a11y = macos_accessibility::MacOsAccessibilityProvider::new();
            let _snapshot = a11y.inspect_frontmost().unwrap();
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn win32_topology_and_accessibility_smoke() {
        let topo = windows_capture::Win32DisplayTopology::new();
        let displays = topo.displays().unwrap();
        assert!(!displays.is_empty());
        assert!(displays[0].logical_width > 0);
        assert!(displays[0].logical_height > 0);

        let a11y = windows_accessibility::Win32AccessibilityProvider::new();
        let _snapshot = a11y.inspect_frontmost().unwrap();
    }

    #[test]
    fn persistent_capture_ring_serves_zero_cold_start_frames_under_4ms() {
        use std::sync::Arc;

        struct FastMockCapture;
        impl ScreenCaptureProvider for FastMockCapture {
            fn capture_display(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
                Ok(CapturedRgbaFrame {
                    capture_ntp_ms: current_unix_ms(),
                    display_id,
                    width: 32,
                    height: 32,
                    rgba: vec![200u8; 32 * 32 * 4],
                })
            }
        }

        let ring = PersistentCaptureRing::start(Arc::new(FastMockCapture), 0, 30).unwrap();
        let t0 = Instant::now();
        let frame = ring.capture_display(0).unwrap();
        assert!(t0.elapsed() < Duration::from_millis(4));
        assert_eq!(frame.width, 32);
        assert!(ring.frames_captured() >= 1);
    }

    #[test]
    fn capture_ring_yields_until_all_direct_reads_finish_even_on_error() {
        use std::sync::{Arc, Mutex, mpsc};

        struct Source {
            entered: mpsc::Sender<u16>,
            release: [Mutex<mpsc::Receiver<()>>; 2],
            ticks: mpsc::Sender<()>,
        }

        impl ScreenCaptureProvider for Source {
            fn capture_display(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
                if display_id != 0 {
                    return self.capture_fresh(display_id);
                }
                self.ticks.send(()).unwrap();
                Ok(CapturedRgbaFrame {
                    capture_ntp_ms: current_unix_ms(),
                    display_id,
                    width: 1,
                    height: 1,
                    rgba: vec![255; 4],
                })
            }

            fn capture_fresh(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
                self.entered.send(display_id).unwrap();
                self.release[usize::from(display_id)]
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(3))
                    .unwrap();
                Err(PlatformError::Capture("read failed".into()))
            }
        }

        let (entered, reads) = mpsc::channel();
        let (ticks, background) = mpsc::channel();
        let (first, primary) = mpsc::channel();
        let (last, secondary) = mpsc::channel();
        let source = Source {
            entered,
            release: [Mutex::new(primary), Mutex::new(secondary)],
            ticks,
        };
        let ring = PersistentCaptureRing::start(Arc::new(source), 0, 500).unwrap();
        let limit = Duration::from_secs(2);
        background.recv_timeout(limit).unwrap(); // synchronous prime
        background.recv_timeout(limit).unwrap(); // worker is running
        std::thread::scope(|scope| {
            let a = scope.spawn(|| ring.capture_fresh(0));
            assert_eq!(reads.recv_timeout(limit).unwrap(), 0);
            let b = scope.spawn(|| ring.capture_display(1));
            assert_eq!(reads.recv_timeout(limit).unwrap(), 1);
            first.send(()).unwrap();
            assert!(a.join().unwrap().is_err());
            assert_eq!(ring.capture_display(0).unwrap().display_id, 0);
            // One background read may already have crossed the admission check.
            let _ = background.try_iter().count();
            let overtook = background.recv_timeout(Duration::from_millis(60)).is_ok()
                && background.recv_timeout(Duration::from_millis(60)).is_ok();
            last.send(()).unwrap();
            assert!(b.join().unwrap().is_err());
            assert!(!overtook, "background polls bypassed a waiting direct read");
            background.recv_timeout(limit).unwrap();
        });
    }

    #[test]
    fn live_coordinate_mapper_refreshes_on_display_reconfiguration() {
        let live = LiveCoordinateMapper::new(vec![DisplayInfo {
            id: 0,
            origin_x: 0,
            origin_y: 0,
            logical_width: 1920,
            logical_height: 1080,
            scale_factor: 1.0,
            is_primary: true,
        }]);
        assert_eq!(live.snapshot().virtual_bounds().width, 1920);
        live.update_displays(vec![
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
                logical_width: 1440,
                logical_height: 900,
                scale_factor: 2.0,
                is_primary: false,
            },
        ]);
        assert_eq!(live.snapshot().virtual_bounds().width, 3360);
        assert!(live.fence().current_generation() >= 2);
    }

    #[test]
    fn display_frame_fence_and_multi_display_composition_switch_and_reject_stale() {
        let fence = DisplayFrameFence::new(0);
        assert_eq!(fence.current_generation(), 1);
        assert!(fence.validate(0).is_ok()); // unversioned legacy permitted
        assert!(fence.validate(1).is_ok());

        let (gen2, changed) = fence.switch_display(1);
        assert!(changed);
        assert_eq!(gen2, 2);
        assert_eq!(fence.active_display_id(), 1);
        assert_eq!(
            fence.validate(1),
            Err(skydive_proto::NackReason::StaleFrame)
        );
        assert!(fence.validate(2).is_ok());

        // MultiDisplayComposition: active display 0 + secondary display 1 thumbnail strip.
        let active = CapturedRgbaFrame {
            capture_ntp_ms: 100,
            display_id: 0,
            width: 320,
            height: 180,
            rgba: vec![30u8; 320 * 180 * 4],
        };
        let secondary = CapturedRgbaFrame {
            capture_ntp_ms: 100,
            display_id: 1,
            width: 320,
            height: 180,
            rgba: vec![180u8; 320 * 180 * 4],
        };
        let (composed, layout) = compose_multi_display_frame(&active, &[secondary], 400);
        let layout = layout.expect("multi-display layout expected");
        assert!(composed.width >= 320);
        assert_eq!(layout.active_display_id, 0);
        assert_eq!(layout.thumbnails.len(), 1);

        // Clicking inside active canvas remaps cleanly to active display [0, 1000].
        let act_hit = layout.resolve_point(Point::new(layout.active_norm_x1 * 0.5, 500.0));
        match act_hit {
            ComposedHit::ActiveDisplay(p) => {
                assert!((p.x - 500.0).abs() < 1.0);
                assert!((p.y - 500.0).abs() < 1.0);
            }
            other @ ComposedHit::SwitchDisplay { .. } => {
                panic!("expected ActiveDisplay hit, got {other:?}")
            }
        }

        // Clicking inside secondary thumbnail switches display to 1.
        let thumb = layout.thumbnails[0];
        let mid_x = f32::midpoint(thumb.norm_x0, thumb.norm_x1);
        let mid_y = f32::midpoint(thumb.norm_y0, thumb.norm_y1);
        match layout.resolve_point(Point::new(mid_x, mid_y)) {
            ComposedHit::SwitchDisplay {
                display_id,
                relative_point,
            } => {
                assert_eq!(display_id, 1);
                assert!((relative_point.x - 500.0).abs() < 1.0);
                assert!((relative_point.y - 500.0).abs() < 1.0);
            }
            other @ ComposedHit::ActiveDisplay(_) => {
                panic!("expected SwitchDisplay hit, got {other:?}")
            }
        }
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn client_executor_rejects_stale_frame_generation_with_nack_before_click() {
        use std::sync::{Arc, Mutex};

        use skydive_proto::{
            ClientEvent, CommandBody, CommandUpdate, CommandUpdateOp, ExecutionMode, MouseButton,
            NackReason, ServerEvent,
        };
        use skydive_transport::in_memory_pair;

        struct RecordingInjector(Arc<Mutex<usize>>);
        impl InputInjector for RecordingInjector {
            fn event_tag(&self) -> SyntheticEventTag {
                SyntheticEventTag::from_nonce(1)
            }
            fn move_cursor(&self, _x: f32, _y: f32) -> Result<(), PlatformError> {
                Ok(())
            }
            fn click(
                &self,
                _button: MouseButton,
                _at: Option<(f32, f32)>,
            ) -> Result<(), PlatformError> {
                *self.0.lock().unwrap() += 1;
                Ok(())
            }
            fn scroll(&self, _dy: i32, _dx: i32) -> Result<(), PlatformError> {
                Ok(())
            }
            fn inject_unicode_text(&self, _text: &str) -> Result<(), PlatformError> {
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

        let clicks = Arc::new(Mutex::new(0usize));
        let mapper = CoordinateMapper::new(vec![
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
                logical_width: 1920,
                logical_height: 1080,
                scale_factor: 1.0,
                is_primary: false,
            },
        ]);
        let fence = Arc::new(DisplayFrameFence::new(0));
        let (mut client, mut server) = in_memory_pair(16);

        // Simulate display switch bumping generation from 1 -> 2 before a stale gen-1 click arrives.
        let _ = fence.switch_display(1);
        let fence_for_exec = Arc::clone(&fence);
        let clicks_for_exec = Arc::clone(&clicks);
        let exec_task = tokio::spawn(async move {
            let mut exec = ClientExecutor::new(
                ExecutorConfig::default(),
                mapper,
                Arc::new(RecordingInjector(clicks_for_exec)),
                None,
                None,
            )
            .with_frame_fence(fence_for_exec);
            exec.run_goal(&mut client, "Click stale target", ExecutionMode::Act, 5)
                .await
        });

        // Receive initial InputTextAppend.
        assert!(matches!(
            server.recv_event().await,
            Some(ClientEvent::InputTextAppend { .. })
        ));

        // Server sends a stale generation-1 click command.
        server
            .send_event(ServerEvent::ComputerCommands {
                batch_seq: 1,
                updates: vec![CommandUpdate {
                    op: CommandUpdateOp::Ready,
                    id: "cmd-stale".to_owned(),
                    input_video_capture_ntp_ms: 10,
                    frame_generation: 1,
                    command: Some(CommandBody::Click {
                        button: MouseButton::Left,
                        point: Some(Point::new(500.0, 500.0)),
                    }),
                }],
            })
            .await
            .unwrap();

        // Client MUST reject pre-injection with NackReason::StaleFrame!
        let nack = server.recv_event().await;
        assert!(matches!(
            nack,
            Some(ClientEvent::ComputerInputNack {
                reason: NackReason::StaleFrame,
                ..
            })
        ));
        assert_eq!(*clicks.lock().unwrap(), 0);

        // Now send a fresh generation-2 Done command to conclude cleanly.
        server
            .send_event(ServerEvent::ComputerCommands {
                batch_seq: 2,
                updates: vec![CommandUpdate {
                    op: CommandUpdateOp::Ready,
                    id: "cmd-done".to_owned(),
                    input_video_capture_ntp_ms: 20,
                    frame_generation: 2,
                    command: Some(CommandBody::Done {
                        summary: "Recovered after stale frame".to_owned(),
                    }),
                }],
            })
            .await
            .unwrap();

        let outcome = exec_task.await.unwrap();
        assert_eq!(outcome.status, ExecutorStatus::Completed);
        assert_eq!(*clicks.lock().unwrap(), 0);
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn click_pacing_cancels_on_human_interrupt_and_secure_input_blocks_text() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};

        use skydive_proto::{
            ClientEvent, CommandBody, CommandUpdate, CommandUpdateOp, ExecutionMode, MouseButton,
            ServerEvent,
        };
        use skydive_transport::in_memory_pair;

        struct MockA11y {
            secure_pw: bool,
        }
        impl AccessibilityProvider for MockA11y {
            fn element_at_point(
                &self,
                _x: f32,
                _y: f32,
            ) -> Result<Option<InteractiveNode>, PlatformError> {
                Ok(Some(InteractiveNode {
                    role: "Button".to_owned(),
                    name: "Sign Out".to_owned(),
                    bounds: RectPx {
                        x: 450,
                        y: 450,
                        width: 100,
                        height: 30,
                    },
                    enabled: true,
                    is_password: false,
                }))
            }
            fn inspect_frontmost(&self) -> Result<AccessibilitySnapshot, PlatformError> {
                Ok(AccessibilitySnapshot::default())
            }
            fn is_focused_password(&self) -> bool {
                self.secure_pw
            }
        }

        struct MockInj {
            clicks: Arc<Mutex<usize>>,
            texts: Arc<Mutex<usize>>,
        }
        impl InputInjector for MockInj {
            fn event_tag(&self) -> SyntheticEventTag {
                SyntheticEventTag::from_nonce(2)
            }
            fn move_cursor(&self, _x: f32, _y: f32) -> Result<(), PlatformError> {
                Ok(())
            }
            fn click(
                &self,
                _button: MouseButton,
                _at: Option<(f32, f32)>,
            ) -> Result<(), PlatformError> {
                *self.clicks.lock().unwrap() += 1;
                Ok(())
            }
            fn scroll(&self, _dy: i32, _dx: i32) -> Result<(), PlatformError> {
                Ok(())
            }
            fn inject_unicode_text(&self, _text: &str) -> Result<(), PlatformError> {
                *self.texts.lock().unwrap() += 1;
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

        let clicks = Arc::new(Mutex::new(0usize));
        let texts = Arc::new(Mutex::new(0usize));
        let human_flag = Arc::new(AtomicBool::new(false));
        let pacing_seen = Arc::new(AtomicBool::new(false));

        let mapper = CoordinateMapper::new(vec![DisplayInfo {
            id: 0,
            origin_x: 0,
            origin_y: 0,
            logical_width: 1000,
            logical_height: 1000,
            scale_factor: 1.0,
            is_primary: true,
        }]);
        let (mut client, mut server) = in_memory_pair(16);

        let flag_for_obs = Arc::clone(&human_flag);
        let seen_for_obs = Arc::clone(&pacing_seen);
        let flag_for_exec = Arc::clone(&human_flag);
        let clicks_for_exec = Arc::clone(&clicks);
        let texts_for_exec = Arc::clone(&texts);

        let exec_task = tokio::spawn(async move {
            let cfg = ExecutorConfig {
                click_pacing_enabled: true,
                click_pacing_ms: 150,
                ..ExecutorConfig::default()
            };
            let mut exec = ClientExecutor::new(
                cfg,
                mapper,
                Arc::new(MockInj {
                    clicks: clicks_for_exec,
                    texts: texts_for_exec,
                }),
                Some(Arc::new(MockA11y { secure_pw: true })),
                None,
            )
            .with_human_interrupt_flag(flag_for_exec)
            .with_click_pacing_observer(Arc::new(move |_pt, _label, _ms| {
                seen_for_obs.store(true, Ordering::Release);
                // Simulate user moving mouse during countdown -> must abort before click!
                flag_for_obs.store(true, Ordering::Release);
            }));
            exec.run_goal(&mut client, "Test guards", ExecutionMode::Act, 5)
                .await
        });

        assert!(matches!(
            server.recv_event().await,
            Some(ClientEvent::InputTextAppend { .. })
        ));

        // 1. Send text while secure password input is active -> must fail without calling inject_unicode_text.
        server
            .send_event(ServerEvent::ComputerCommands {
                batch_seq: 1,
                updates: vec![CommandUpdate {
                    op: CommandUpdateOp::Ready,
                    id: "c-text".to_owned(),
                    input_video_capture_ntp_ms: 1,
                    frame_generation: 1,
                    command: Some(CommandBody::Text {
                        content: "secret".to_owned(),
                    }),
                }],
            })
            .await
            .unwrap();
        server
            .send_event(ServerEvent::TelemetryFrame {
                frame_id: 1,
                capture_to_first_action_ms: 1,
                outcome_signals: vec![],
                model_calls: vec![],
                ttft_ms: 1,
                cached_input_tokens: 0,
                input_tokens: 1,
                output_tokens: 1,
                stage_timings: None,
            })
            .await
            .unwrap();
        let res1 = server.recv_event().await;
        assert!(matches!(
            res1,
            Some(ClientEvent::ComputerCommandResults { ref results, .. }) if !results[0].ok
        ));
        assert_eq!(*texts.lock().unwrap(), 0);

        // 2. Send medium-risk click on "Sign Out" -> ClickPacing triggers & cancels on human interrupt!
        server
            .send_event(ServerEvent::ComputerCommands {
                batch_seq: 2,
                updates: vec![CommandUpdate {
                    op: CommandUpdateOp::Ready,
                    id: "c-click".to_owned(),
                    input_video_capture_ntp_ms: 2,
                    frame_generation: 1,
                    command: Some(CommandBody::Click {
                        button: MouseButton::Left,
                        point: Some(Point::new(500.0, 465.0)),
                    }),
                }],
            })
            .await
            .unwrap();
        server
            .send_event(ServerEvent::TelemetryFrame {
                frame_id: 2,
                capture_to_first_action_ms: 1,
                outcome_signals: vec![],
                model_calls: vec![],
                ttft_ms: 1,
                cached_input_tokens: 0,
                input_tokens: 1,
                output_tokens: 1,
                stage_timings: None,
            })
            .await
            .unwrap();
        let res2 = server.recv_event().await;
        assert!(matches!(
            res2,
            Some(ClientEvent::ComputerCommandResults { ref results, .. }) if !results[0].ok
        ));
        assert!(pacing_seen.load(Ordering::Acquire));
        assert_eq!(*clicks.lock().unwrap(), 0);

        // A later terminal from the peer cannot override the latched takeover.
        server
            .send_event(ServerEvent::ComputerCommands {
                batch_seq: 3,
                updates: vec![CommandUpdate {
                    op: CommandUpdateOp::Ready,
                    id: "c-done".to_owned(),
                    input_video_capture_ntp_ms: 3,
                    frame_generation: 1,
                    command: Some(CommandBody::Done {
                        summary: "Verified".to_owned(),
                    }),
                }],
            })
            .await
            .unwrap();
        let outcome = exec_task.await.unwrap();
        assert_eq!(outcome.status, ExecutorStatus::PausedByUser);
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn background_first_dispatch_prefers_semantic_invoke_and_value_without_pointer_warp() {
        use std::sync::{Arc, Mutex};

        use skydive_proto::{
            ClientEvent, CommandBody, CommandUpdate, CommandUpdateOp, ExecutionMode, MouseButton,
            ServerEvent,
        };
        use skydive_transport::in_memory_pair;

        struct SemanticA11y {
            invokes: Arc<Mutex<usize>>,
            values: Arc<Mutex<Vec<String>>>,
        }
        impl AccessibilityProvider for SemanticA11y {
            fn element_at_point(
                &self,
                _x: f32,
                _y: f32,
            ) -> Result<Option<InteractiveNode>, PlatformError> {
                Ok(None)
            }
            fn inspect_frontmost(&self) -> Result<AccessibilitySnapshot, PlatformError> {
                Ok(AccessibilitySnapshot {
                    frontmost_app: "Editor".into(),
                    ..AccessibilitySnapshot::default()
                })
            }
            fn try_background_invoke(&self, _x: f32, _y: f32) -> Result<bool, PlatformError> {
                *self.invokes.lock().unwrap() += 1;
                Ok(true)
            }
            fn try_background_set_value(&self, text: &str) -> Result<bool, PlatformError> {
                self.values.lock().unwrap().push(text.to_owned());
                Ok(true)
            }
        }

        struct PanicIfUsedInjector;
        impl InputInjector for PanicIfUsedInjector {
            fn event_tag(&self) -> SyntheticEventTag {
                SyntheticEventTag::from_nonce(9)
            }
            fn move_cursor(&self, _x: f32, _y: f32) -> Result<(), PlatformError> {
                Ok(())
            }
            fn click(&self, _: MouseButton, _: Option<(f32, f32)>) -> Result<(), PlatformError> {
                panic!("physical click should be bypassed by background_first_dispatch")
            }
            fn scroll(&self, _: i32, _: i32) -> Result<(), PlatformError> {
                Ok(())
            }
            fn inject_unicode_text(&self, _: &str) -> Result<(), PlatformError> {
                panic!("physical text injection should be bypassed by background_first_dispatch")
            }
            fn press_key(&self, _: &str) -> Result<(), PlatformError> {
                Ok(())
            }
            fn hotkey(&self, _: &[String]) -> Result<(), PlatformError> {
                Ok(())
            }
            fn release_all(&self) -> Result<(), PlatformError> {
                Ok(())
            }
        }

        let invokes = Arc::new(Mutex::new(0usize));
        let values = Arc::new(Mutex::new(Vec::<String>::new()));
        let mapper = CoordinateMapper::new(vec![DisplayInfo {
            id: 0,
            origin_x: 0,
            origin_y: 0,
            logical_width: 1000,
            logical_height: 1000,
            scale_factor: 1.0,
            is_primary: true,
        }]);
        let (mut client, mut server) = in_memory_pair(16);

        let inv_c = Arc::clone(&invokes);
        let val_c = Arc::clone(&values);
        let exec_task = tokio::spawn(async move {
            let cfg = ExecutorConfig {
                background_first_dispatch: true,
                ..ExecutorConfig::default()
            };
            let mut exec = ClientExecutor::new(
                cfg,
                mapper,
                Arc::new(PanicIfUsedInjector),
                Some(Arc::new(SemanticA11y {
                    invokes: inv_c,
                    values: val_c,
                })),
                None,
            );
            exec.run_goal(
                &mut client,
                "Semantic click and type",
                ExecutionMode::Act,
                5,
            )
            .await
        });

        assert!(matches!(
            server.recv_event().await,
            Some(ClientEvent::InputTextAppend { .. })
        ));
        server
            .send_event(ServerEvent::ComputerCommands {
                batch_seq: 1,
                updates: vec![
                    CommandUpdate {
                        op: CommandUpdateOp::Ready,
                        id: "c1".to_owned(),
                        input_video_capture_ntp_ms: 1,
                        frame_generation: 1,
                        command: Some(CommandBody::Click {
                            button: MouseButton::Left,
                            point: Some(Point::new(200.0, 200.0)),
                        }),
                    },
                    CommandUpdate {
                        op: CommandUpdateOp::Ready,
                        id: "c2".to_owned(),
                        input_video_capture_ntp_ms: 1,
                        frame_generation: 1,
                        command: Some(CommandBody::Text {
                            content: "BackgroundValue".to_owned(),
                        }),
                    },
                    CommandUpdate {
                        op: CommandUpdateOp::Ready,
                        id: "c3".to_owned(),
                        input_video_capture_ntp_ms: 1,
                        frame_generation: 1,
                        command: Some(CommandBody::Done {
                            summary: "Done".to_owned(),
                        }),
                    },
                ],
            })
            .await
            .unwrap();

        let outcome = tokio::time::timeout(Duration::from_secs(3), exec_task)
            .await
            .expect("a stable semantic target should not need a recovery turn")
            .unwrap();
        assert_eq!(outcome.status, ExecutorStatus::Completed);
        assert_eq!(*invokes.lock().unwrap(), 1);
        assert_eq!(*values.lock().unwrap(), vec!["BackgroundValue".to_owned()]);
    }
}
