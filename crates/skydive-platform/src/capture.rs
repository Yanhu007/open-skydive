//! Cross-platform RGBA frame encoding to WebP, `2x` cursor crop extraction,
//! and `SkyLink v1` `ScreenFramePayload` assembly.

use std::io::Cursor;
use std::time::{SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use image::codecs::webp::WebPEncoder;
use image::{ColorType, ImageEncoder as _};
use skydive_proto::{CursorCropPayload, ScreenFramePayload};

use crate::settlement::{FrameDiffReport, SettlementDetector};
use crate::traits::PlatformError;

/// Raw RGBA8 frame returned by an OS [`crate::traits::ScreenCaptureProvider`].
#[derive(Debug, Clone)]
pub struct CapturedRgbaFrame {
    /// Capture timestamp in Unix milliseconds.
    pub capture_ntp_ms: u64,
    /// Display identifier.
    pub display_id: u16,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Tightly packed RGBA8 bytes (`width * height * 4`).
    pub rgba: Vec<u8>,
}

/// Returns the current wall-clock timestamp in Unix milliseconds.
pub fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Encodes tightly packed RGBA8 pixels into a lossless WebP byte buffer.
pub fn encode_rgba_to_webp(width: u32, height: u32, rgba: &[u8]) -> Result<Bytes, PlatformError> {
    let expected = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if width == 0 || height == 0 || rgba.len() < expected {
        return Err(PlatformError::Capture(format!(
            "invalid RGBA buffer for {width}x{height} (got {} bytes)",
            rgba.len()
        )));
    }
    let mut out = Vec::new();
    let encoder = WebPEncoder::new_lossless(Cursor::new(&mut out));
    encoder
        .write_image(&rgba[..expected], width, height, ColorType::Rgba8.into())
        .map_err(|e| PlatformError::Capture(format!("WebP encode failed: {e}")))?;
    Ok(Bytes::from(out))
}

/// Downscales an RGBA8 frame using fast box/nearest sampling when wider than `max_width`.
pub fn downscale_rgba_if_needed(
    width: u32,
    height: u32,
    rgba: &[u8],
    max_width: u32,
) -> (u32, u32, Vec<u8>) {
    if width <= max_width || max_width == 0 || width == 0 || height == 0 {
        return (width, height, rgba.to_vec());
    }
    let dst_w = max_width;
    let dst_h = ((u64::from(height) * u64::from(dst_w)) / u64::from(width)).max(1);
    let dst_h = u32::try_from(dst_h).unwrap_or(1);

    let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    for dy in 0..dst_h {
        let sy =
            usize::try_from((u64::from(dy) * u64::from(height)) / u64::from(dst_h)).unwrap_or(0);
        let src_row = sy * (width as usize) * 4;
        let dst_row = (dy as usize) * (dst_w as usize) * 4;
        for dx in 0..dst_w {
            let sx =
                usize::try_from((u64::from(dx) * u64::from(width)) / u64::from(dst_w)).unwrap_or(0);
            let sp = src_row + sx * 4;
            let dp = dst_row + (dx as usize) * 4;
            out[dp..dp + 4].copy_from_slice(&rgba[sp..sp + 4]);
        }
    }
    (dst_w, dst_h, out)
}

/// Extracts a native-resolution square crop (`crop_px x crop_px`, e.g. `256`) centered around
/// `(center_x, center_y)` and encodes it as a `SkyLink v1` [`CursorCropPayload`].
pub fn build_cursor_crop_payload(
    frame: &CapturedRgbaFrame,
    center_x: u32,
    center_y: u32,
    crop_px: u16,
) -> Result<CursorCropPayload, PlatformError> {
    let side = u32::from(crop_px.max(16))
        .min(frame.width)
        .min(frame.height);
    let half = side / 2;
    let max_left = frame.width.saturating_sub(side);
    let max_top = frame.height.saturating_sub(side);
    let left = center_x.saturating_sub(half).min(max_left);
    let top = center_y.saturating_sub(half).min(max_top);

    let mut crop_rgba = vec![0u8; (side as usize) * (side as usize) * 4];
    let src_stride = (frame.width as usize) * 4;
    let dst_stride = (side as usize) * 4;
    for row in 0..(side as usize) {
        let src_start = ((top as usize) + row) * src_stride + (left as usize) * 4;
        let dst_start = row * dst_stride;
        crop_rgba[dst_start..dst_start + dst_stride]
            .copy_from_slice(&frame.rgba[src_start..src_start + dst_stride]);
    }

    let webp_bytes = encode_rgba_to_webp(side, side, &crop_rgba)?;
    Ok(CursorCropPayload {
        capture_ntp_ms: frame.capture_ntp_ms,
        center_x: u16::try_from(center_x).unwrap_or(u16::MAX),
        center_y: u16::try_from(center_y).unwrap_or(u16::MAX),
        crop_px: u16::try_from(side).unwrap_or(crop_px),
        webp_bytes,
    })
}

/// Fast RGBA-only dirty-tile diff for settlement polling without CPU WebP encoding overhead.
pub fn diff_rgba_frame(
    frame: &CapturedRgbaFrame,
    detector: &mut SettlementDetector,
) -> FrameDiffReport {
    let (w, h, scaled) = downscale_rgba_if_needed(frame.width, frame.height, &frame.rgba, 320);
    detector.push_rgba_frame(w as usize, h as usize, &scaled)
}

/// Masks pixels outside `focus_rect` (expanded by `margin_px`) to a uniform low-entropy color
/// so WebP size drops sharply while preserving the exact `[0, 1000]` full-screen coordinate space.
pub fn build_focused_screen_frame_payload(
    frame: &CapturedRgbaFrame,
    detector: &mut SettlementDetector,
    max_width: u32,
    focus_rect: Option<(i32, i32, i32, i32)>,
) -> Result<(ScreenFramePayload, FrameDiffReport), PlatformError> {
    let Some((left, top, right, bottom)) = focus_rect else {
        return build_screen_frame_payload(frame, detector, max_width);
    };
    let (w, h, mut scaled) =
        downscale_rgba_if_needed(frame.width, frame.height, &frame.rgba, max_width);
    if frame.width > 0 && frame.height > 0 && w > 0 && h > 0 {
        let sx = f64::from(w) / f64::from(frame.width);
        let sy = f64::from(h) / f64::from(frame.height);
        let margin = 24.0;
        let x0 = ((f64::from(left) - margin) * sx).floor().max(0.0) as u32;
        let y0 = ((f64::from(top) - margin) * sy).floor().max(0.0) as u32;
        let x1 = ((f64::from(right) + margin) * sx).ceil().min(f64::from(w)) as u32;
        let y1 = ((f64::from(bottom) + margin) * sy).ceil().min(f64::from(h)) as u32;
        // Only apply mask when the foreground window is strictly smaller than full screen
        // and covers a meaningful region (prevents masking maximized windows).
        let area_ratio = f64::from(x1.saturating_sub(x0) * y1.saturating_sub(y0))
            / f64::from(w.saturating_mul(h).max(1));
        if area_ratio > 0.04 && area_ratio < 0.88 {
            for py in 0..h {
                let row_off = (py * w * 4) as usize;
                let inside_y = py >= y0 && py < y1;
                for px in 0..w {
                    if !inside_y || px < x0 || px >= x1 {
                        let idx = row_off + (px * 4) as usize;
                        if idx + 3 < scaled.len() {
                            scaled[idx] = 14;
                            scaled[idx + 1] = 16;
                            scaled[idx + 2] = 22;
                            scaled[idx + 3] = 255;
                        }
                    }
                }
            }
        }
    }
    let diff = detector.push_rgba_frame(w as usize, h as usize, &scaled);
    let webp_bytes = encode_rgba_to_webp(w, h, &scaled)?;
    let payload = ScreenFramePayload {
        capture_ntp_ms: frame.capture_ntp_ms,
        display_id: frame.display_id,
        width: u16::try_from(w).unwrap_or(u16::MAX),
        height: u16::try_from(h).unwrap_or(u16::MAX),
        dirty_grid_256bit: diff.dirty_grid_256bit,
        webp_bytes,
    };
    Ok((payload, diff))
}

/// Computes `16x16` dirty-tile settlement diff and packages a captured frame into `ScreenFramePayload`.
pub fn build_screen_frame_payload(
    frame: &CapturedRgbaFrame,
    detector: &mut SettlementDetector,
    max_width: u32,
) -> Result<(ScreenFramePayload, FrameDiffReport), PlatformError> {
    let (w, h, scaled) =
        downscale_rgba_if_needed(frame.width, frame.height, &frame.rgba, max_width);
    let diff = detector.push_rgba_frame(w as usize, h as usize, &scaled);
    let webp_bytes = encode_rgba_to_webp(w, h, &scaled)?;

    let payload = ScreenFramePayload {
        capture_ntp_ms: frame.capture_ntp_ms,
        display_id: frame.display_id,
        width: u16::try_from(w).unwrap_or(u16::MAX),
        height: u16::try_from(h).unwrap_or(u16::MAX),
        dirty_grid_256bit: diff.dirty_grid_256bit,
        webp_bytes,
    };
    Ok((payload, diff))
}
