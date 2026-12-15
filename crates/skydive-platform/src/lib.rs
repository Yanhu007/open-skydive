//! OS abstraction layer for screen capture, magic-tagged input injection,
//! `16x16` perceptual settlement detection, multi-DPI coordinate mapping,
//! and accessibility inspection.

pub mod coordinates;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod magic_tag;
pub mod settlement;
pub mod traits;
#[cfg(target_os = "windows")]
pub mod windows;

pub use coordinates::{CoordinateMapper, DisplayInfo, VirtualDesktopBounds, magnetic_snap_logical};
pub use magic_tag::{
    BASE_MAGIC_TAG, DOUBLE_ESC_WINDOW, RawInputEvent, SyntheticEventTag, YieldAction, YieldDetector,
};
pub use settlement::{
    FrameDiffReport, SettlementConfig, SettlementDetector, TILE_GRID_DIM, TOTAL_TILES,
};
pub use traits::{
    AccessibilityProvider, AccessibilitySnapshot, DisplayTopologyProvider, InputInjector,
    PlatformError,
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
}
