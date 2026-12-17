//! Cross-platform RGBA frame encoding to WebP, `2x` cursor crop extraction,
//! and `SkyLink v1` `ScreenFramePayload` assembly.

use std::io::Cursor;
use std::time::{SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use image::codecs::webp::WebPEncoder;
use image::{ColorType, ImageEncoder as _};
use skydive_proto::{CursorCropPayload, Point, ScreenFramePayload};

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
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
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
        frame_generation: 0,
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
        frame_generation: 0,
        webp_bytes,
    };
    Ok((payload, diff))
}

/// Normalized `[0, 1000]` rectangle inside a composed multi-display frame representing one
/// secondary display thumbnail.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThumbnailRegion {
    /// Display ID represented by this thumbnail.
    pub display_id: u16,
    /// Left boundary in composed `[0, 1000]` space.
    pub norm_x0: f32,
    /// Top boundary in composed `[0, 1000]` space.
    pub norm_y0: f32,
    /// Right boundary in composed `[0, 1000]` space.
    pub norm_x1: f32,
    /// Bottom boundary in composed `[0, 1000]` space.
    pub norm_y1: f32,
}

/// Result of hit-testing a model-emitted `[0, 1000]` coordinate against a composed multi-display frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ComposedHit {
    /// Coordinate landed inside the active high-resolution display region, remapped into `[0, 1000]`
    /// of `active_display_id`.
    ActiveDisplay(Point),
    /// Coordinate landed inside a secondary display thumbnail, requesting an active-display switch
    /// to `display_id` at `relative_point` (`[0, 1000]` on that secondary display).
    SwitchDisplay {
        /// Target secondary display ID to promote to full-resolution active view.
        display_id: u16,
        /// Relative `[0, 1000]` point inside the secondary display.
        relative_point: Point,
    },
}

/// Geometry descriptor for a [`compose_multi_display_frame`] output frame.
#[derive(Debug, Clone, PartialEq)]
pub struct MultiDisplayLayout {
    /// Active full-resolution display ID placed on the left primary canvas.
    pub active_display_id: u16,
    /// Right boundary (`[0, 1000]`) of the active display region (strip starts after this X).
    pub active_norm_x1: f32,
    /// Secondary display thumbnails stacked vertically inside the right side strip.
    pub thumbnails: Vec<ThumbnailRegion>,
}

impl MultiDisplayLayout {
    /// Maps a model `[0, 1000]` coordinate from the composed image either back into `[0, 1000]`
    /// on the active display or into a [`ComposedHit::SwitchDisplay`] action when hitting a
    /// secondary display thumbnail.
    pub fn resolve_point(&self, pt: Point) -> ComposedHit {
        for thumb in &self.thumbnails {
            if pt.x >= thumb.norm_x0
                && pt.x <= thumb.norm_x1
                && pt.y >= thumb.norm_y0
                && pt.y <= thumb.norm_y1
            {
                let tw = (thumb.norm_x1 - thumb.norm_x0).max(1.0);
                let th = (thumb.norm_y1 - thumb.norm_y0).max(1.0);
                let rx = (((pt.x - thumb.norm_x0) / tw) * 1000.0).clamp(0.0, 1000.0);
                let ry = (((pt.y - thumb.norm_y0) / th) * 1000.0).clamp(0.0, 1000.0);
                return ComposedHit::SwitchDisplay {
                    display_id: thumb.display_id,
                    relative_point: Point::new(rx, ry),
                };
            }
        }
        let active_w = self.active_norm_x1.max(1.0);
        let ax = ((pt.x / active_w) * 1000.0).clamp(0.0, 1000.0);
        let ay = pt.y.clamp(0.0, 1000.0);
        ComposedHit::ActiveDisplay(Point::new(ax, ay))
    }
}

/// Composes the active pointer display at high resolution (left ~82%) alongside secondary
/// displays compressed into a compact side thumbnail strip (right ~18%) in a single RGBA frame
/// (`MultiDisplayComposition`).
///
/// Returns `(composed_frame, None)` unchanged when `secondary_frames` is empty.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::similar_names
)]
pub fn compose_multi_display_frame(
    active_frame: &CapturedRgbaFrame,
    secondary_frames: &[CapturedRgbaFrame],
    max_total_width: u32,
) -> (CapturedRgbaFrame, Option<MultiDisplayLayout>) {
    if secondary_frames.is_empty() || active_frame.width == 0 || active_frame.height == 0 {
        let (w, h, rgba) = downscale_rgba_if_needed(
            active_frame.width,
            active_frame.height,
            &active_frame.rgba,
            max_total_width,
        );
        return (
            CapturedRgbaFrame {
                capture_ntp_ms: active_frame.capture_ntp_ms,
                display_id: active_frame.display_id,
                width: w,
                height: h,
                rgba,
            },
            None,
        );
    }

    let total_w = max_total_width.max(320);
    let divider_px = 4u32;
    let strip_w = ((total_w * 18) / 100).clamp(64, total_w / 3);
    let active_target_w = total_w.saturating_sub(strip_w + divider_px).max(160);

    let (act_w, act_h, act_rgba) = downscale_rgba_if_needed(
        active_frame.width,
        active_frame.height,
        &active_frame.rgba,
        active_target_w,
    );
    let out_w = act_w + divider_px + strip_w;
    let out_h = act_h.max(64);
    let mut canvas = vec![0u8; (out_w as usize) * (out_h as usize) * 4];
    // Dark neutral slate background for separator and strip letterboxing.
    for px in canvas.chunks_exact_mut(4) {
        px.copy_from_slice(&[18, 20, 26, 255]);
    }

    // Blit active high-res display on the left.
    blit_rgba(&mut canvas, out_w, out_h, &act_rgba, act_w, act_h, 0, 0);

    // Draw subtle 2px crimson active-display border along the divider edge.
    let border_x0 = act_w;
    let border_x1 = (act_w + 2).min(out_w);
    for y in 0..out_h {
        for x in border_x0..border_x1 {
            let idx = ((y * out_w + x) * 4) as usize;
            canvas[idx..idx + 4].copy_from_slice(&[224, 62, 62, 255]);
        }
    }

    let strip_x = act_w + divider_px;
    let count = u32::try_from(secondary_frames.len()).unwrap_or(1).max(1);
    let pad = 6u32;
    let slot_h = out_h
        .saturating_sub(pad.saturating_mul(count + 1))
        .checked_div(count)
        .unwrap_or(32)
        .max(24);
    let inner_strip_w = strip_w.saturating_sub(pad * 2).max(24);

    let mut thumbnails = Vec::with_capacity(secondary_frames.len());
    for (idx, sec) in secondary_frames.iter().enumerate() {
        if sec.width == 0 || sec.height == 0 {
            continue;
        }
        let scale_w = f64::from(inner_strip_w) / f64::from(sec.width);
        let scale_h = f64::from(slot_h) / f64::from(sec.height);
        let scale = scale_w.min(scale_h);
        let tw = ((f64::from(sec.width) * scale).round() as u32).clamp(16, inner_strip_w);
        let th = ((f64::from(sec.height) * scale).round() as u32).clamp(16, slot_h);
        let thumb_rgba = resize_rgba_exact(sec.width, sec.height, &sec.rgba, tw, th);

        let slot_top = pad + u32::try_from(idx).unwrap_or(0) * (slot_h + pad);
        let dst_x = strip_x + pad + (inner_strip_w.saturating_sub(tw)) / 2;
        let dst_y = slot_top + (slot_h.saturating_sub(th)) / 2;
        blit_rgba(&mut canvas, out_w, out_h, &thumb_rgba, tw, th, dst_x, dst_y);

        let norm_x0 = (dst_x as f32 / out_w as f32) * 1000.0;
        let norm_y0 = (dst_y as f32 / out_h as f32) * 1000.0;
        let norm_x1 = ((dst_x + tw) as f32 / out_w as f32) * 1000.0;
        let norm_y1 = ((dst_y + th) as f32 / out_h as f32) * 1000.0;
        thumbnails.push(ThumbnailRegion {
            display_id: sec.display_id,
            norm_x0,
            norm_y0,
            norm_x1,
            norm_y1,
        });
    }

    let layout = MultiDisplayLayout {
        active_display_id: active_frame.display_id,
        active_norm_x1: (act_w as f32 / out_w as f32) * 1000.0,
        thumbnails,
    };

    let composed = CapturedRgbaFrame {
        capture_ntp_ms: active_frame.capture_ntp_ms,
        display_id: active_frame.display_id,
        width: out_w,
        height: out_h,
        rgba: canvas,
    };
    (composed, Some(layout))
}

/// Composes active + secondary display frames into one `ScreenFramePayload` stamped with
/// `frame_generation` and returns `(payload, diff_report, optional_layout)`.
pub fn build_multi_display_frame_payload(
    active_frame: &CapturedRgbaFrame,
    secondary_frames: &[CapturedRgbaFrame],
    detector: &mut SettlementDetector,
    max_total_width: u32,
    frame_generation: u64,
) -> Result<
    (
        ScreenFramePayload,
        FrameDiffReport,
        Option<MultiDisplayLayout>,
    ),
    PlatformError,
> {
    let (composed, layout) =
        compose_multi_display_frame(active_frame, secondary_frames, max_total_width);
    let diff = detector.push_rgba_frame(
        composed.width as usize,
        composed.height as usize,
        &composed.rgba,
    );
    let webp_bytes = encode_rgba_to_webp(composed.width, composed.height, &composed.rgba)?;
    let payload = ScreenFramePayload {
        capture_ntp_ms: composed.capture_ntp_ms,
        display_id: composed.display_id,
        width: u16::try_from(composed.width).unwrap_or(u16::MAX),
        height: u16::try_from(composed.height).unwrap_or(u16::MAX),
        dirty_grid_256bit: diff.dirty_grid_256bit,
        frame_generation,
        webp_bytes,
    };
    Ok((payload, diff, layout))
}

fn resize_rgba_exact(src_w: u32, src_h: u32, rgba: &[u8], dst_w: u32, dst_h: u32) -> Vec<u8> {
    let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    for dy in 0..dst_h {
        let sy = usize::try_from((u64::from(dy) * u64::from(src_h)) / u64::from(dst_h.max(1)))
            .unwrap_or(0)
            .min(src_h.saturating_sub(1) as usize);
        let src_row = sy * (src_w as usize) * 4;
        let dst_row = (dy as usize) * (dst_w as usize) * 4;
        for dx in 0..dst_w {
            let sx = usize::try_from((u64::from(dx) * u64::from(src_w)) / u64::from(dst_w.max(1)))
                .unwrap_or(0)
                .min(src_w.saturating_sub(1) as usize);
            let sp = src_row + sx * 4;
            let dp = dst_row + (dx as usize) * 4;
            if sp + 4 <= rgba.len() {
                out[dp..dp + 4].copy_from_slice(&rgba[sp..sp + 4]);
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn blit_rgba(
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
    src: &[u8],
    src_w: u32,
    src_h: u32,
    offset_x: u32,
    offset_y: u32,
) {
    let max_rows = src_h.min(dst_h.saturating_sub(offset_y));
    let copy_cols = src_w.min(dst_w.saturating_sub(offset_x));
    let row_bytes = (copy_cols as usize) * 4;
    for y in 0..max_rows {
        let src_start = (y as usize) * (src_w as usize) * 4;
        let dst_start = (((offset_y + y) * dst_w + offset_x) as usize) * 4;
        if src_start + row_bytes <= src.len() && dst_start + row_bytes <= dst.len() {
            dst[dst_start..dst_start + row_bytes]
                .copy_from_slice(&src[src_start..src_start + row_bytes]);
        }
    }
}
