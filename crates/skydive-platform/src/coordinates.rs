//! Multi-monitor, per-monitor high-DPI coordinate mapper, `< 1 ms` AX/UIA magnetic click snap,
//! and monotonic [`DisplayFrameFence`] generation gating for cross-display safety.

use std::sync::Arc;
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};

use skydive_proto::{CoordMode, InteractiveNode, NackReason, Point};

/// Live display geometry and DPI scale metadata.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayInfo {
    /// Stable display identifier matching `ScreenFramePayload.display_id`.
    pub id: u16,
    /// Global virtual-desktop left origin in logical pixels (may be negative on secondary monitors).
    pub origin_x: i32,
    /// Global virtual-desktop top origin in logical pixels.
    pub origin_y: i32,
    /// Display logical width in pixels.
    pub logical_width: u32,
    /// Display logical height in pixels.
    pub logical_height: u32,
    /// DPI scale factor (e.g. `1.0`, `1.25`, `1.5`, `2.0`).
    pub scale_factor: f32,
    /// Whether this is the primary OS display.
    pub is_primary: bool,
}

impl DisplayInfo {
    /// Physical pixel width (`logical_width * scale_factor`).
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    pub fn physical_width(self) -> u32 {
        (self.logical_width as f32 * self.scale_factor).round() as u32
    }

    /// Physical pixel height (`logical_height * scale_factor`).
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    pub fn physical_height(self) -> u32 {
        (self.logical_height as f32 * self.scale_factor).round() as u32
    }
}

/// Global virtual-desktop bounding box across all attached displays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtualDesktopBounds {
    /// Minimum X across all displays (logical pixels).
    pub min_x: i32,
    /// Minimum Y across all displays (logical pixels).
    pub min_y: i32,
    /// Total virtual-desktop width (logical pixels).
    pub width: u32,
    /// Total virtual-desktop height (logical pixels).
    pub height: u32,
}

/// Converts normalized `[0, 1000]` or logical-pixel model coordinates into exact OS coordinates.
#[derive(Debug, Clone)]
pub struct CoordinateMapper {
    displays: Vec<DisplayInfo>,
    virtual_bounds: VirtualDesktopBounds,
}

/// Monotonic display/topology frame-generation fence (`DisplayFrameFence`).
///
/// Switching active displays or reconfiguring monitor DPI/layout increments `generation` so
/// local executors reject stale-coordinate commands (`NackReason::StaleFrame`) pre-injection.
#[derive(Debug)]
pub struct DisplayFrameFence {
    generation: AtomicU64,
    active_display_id: AtomicU16,
}

impl Default for DisplayFrameFence {
    fn default() -> Self {
        Self::new(0)
    }
}

impl DisplayFrameFence {
    /// Creates a new fence starting at generation `1` on `initial_display_id`.
    pub const fn new(initial_display_id: u16) -> Self {
        Self {
            generation: AtomicU64::new(1),
            active_display_id: AtomicU16::new(initial_display_id),
        }
    }

    /// Returns the current monotonic frame generation.
    pub fn current_generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// Returns the currently active display ID.
    pub fn active_display_id(&self) -> u16 {
        self.active_display_id.load(Ordering::Acquire)
    }

    /// Unconditionally increments the frame generation (e.g., on DPI or display topology change)
    /// and returns the new generation.
    pub fn bump_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// Switches the active display to `display_id`, bumping the generation when the display changes.
    ///
    /// Returns `(new_generation, changed)`.
    pub fn switch_display(&self, display_id: u16) -> (u64, bool) {
        let prev = self.active_display_id.swap(display_id, Ordering::AcqRel);
        if prev == display_id {
            (self.current_generation(), false)
        } else {
            (self.bump_generation(), true)
        }
    }

    /// Validates an incoming command's echoed `frame_generation` against the live fence.
    ///
    /// Legacy/unversioned commands (`0`) are permitted; any non-zero generation that differs
    /// from [`Self::current_generation`] is rejected with [`NackReason::StaleFrame`].
    pub fn validate(&self, command_generation: u64) -> Result<(), NackReason> {
        if command_generation == 0 {
            return Ok(());
        }
        if command_generation == self.current_generation() {
            Ok(())
        } else {
            Err(NackReason::StaleFrame)
        }
    }
}

/// Thread-safe dynamically refreshable [`CoordinateMapper`] for live display topology changes
/// (`WM_DISPLAYCHANGE` on Windows; `CGDisplayRegisterReconfigurationCallback` on macOS).
#[derive(Debug)]
pub struct LiveCoordinateMapper {
    inner: std::sync::RwLock<CoordinateMapper>,
    fence: Arc<DisplayFrameFence>,
}

impl LiveCoordinateMapper {
    /// Creates a live mapper seeded with `displays` and an initial [`DisplayFrameFence`].
    pub fn new(displays: Vec<DisplayInfo>) -> Self {
        let primary = displays
            .iter()
            .find(|d| d.is_primary)
            .or_else(|| displays.first())
            .map_or(0, |d| d.id);
        Self {
            inner: std::sync::RwLock::new(CoordinateMapper::new(displays)),
            fence: Arc::new(DisplayFrameFence::new(primary)),
        }
    }

    /// Returns the shared [`DisplayFrameFence`] invalidated whenever displays reconfigure.
    pub fn fence(&self) -> Arc<DisplayFrameFence> {
        Arc::clone(&self.fence)
    }

    /// Replaces the active display topology atomically after a display/DPI reconfiguration event
    /// and bumps the [`DisplayFrameFence`] generation.
    pub fn update_displays(&self, displays: Vec<DisplayInfo>) {
        if let Ok(mut guard) = self.inner.write() {
            *guard = CoordinateMapper::new(displays);
            let _ = self.fence.bump_generation();
        }
    }

    /// Returns a cloned snapshot of the current [`CoordinateMapper`].
    pub fn snapshot(&self) -> CoordinateMapper {
        self.inner
            .read()
            .map_or_else(|_| CoordinateMapper::new(Vec::new()), |g| g.clone())
    }
}

impl CoordinateMapper {
    /// Builds a coordinate mapper from the current OS display topology.
    pub fn new(displays: Vec<DisplayInfo>) -> Self {
        let virtual_bounds = compute_virtual_bounds(&displays);
        Self {
            displays,
            virtual_bounds,
        }
    }

    /// Returns all registered displays in topology order.
    pub fn displays(&self) -> &[DisplayInfo] {
        &self.displays
    }

    /// Returns the number of registered displays.
    pub fn display_count(&self) -> usize {
        self.displays.len()
    }

    /// Returns the display info for `display_id`, falling back to the primary display.
    pub fn display(&self, display_id: u16) -> Option<&DisplayInfo> {
        self.displays
            .iter()
            .find(|d| d.id == display_id)
            .or_else(|| self.displays.iter().find(|d| d.is_primary))
            .or_else(|| self.displays.first())
    }

    /// Returns the computed virtual-desktop bounding box.
    pub const fn virtual_bounds(&self) -> VirtualDesktopBounds {
        self.virtual_bounds
    }

    /// Maps a model point on `display_id` into global logical desktop coordinates `(x, y)`.
    #[allow(clippy::cast_precision_loss)]
    pub fn to_global_logical(
        &self,
        display_id: u16,
        point: Point,
        mode: CoordMode,
    ) -> Option<(f32, f32)> {
        let disp = self.display(display_id)?;
        let (local_x, local_y) = match mode {
            CoordMode::Normalized1000 => {
                let nx = point.x.clamp(0.0, 1000.0) / 1000.0;
                let ny = point.y.clamp(0.0, 1000.0) / 1000.0;
                (
                    nx * (disp.logical_width.saturating_sub(1)) as f32,
                    ny * (disp.logical_height.saturating_sub(1)) as f32,
                )
            }
            CoordMode::LogicalPx => (
                point
                    .x
                    .clamp(0.0, disp.logical_width.saturating_sub(1) as f32),
                point
                    .y
                    .clamp(0.0, disp.logical_height.saturating_sub(1) as f32),
            ),
        };
        Some((
            disp.origin_x as f32 + local_x,
            disp.origin_y as f32 + local_y,
        ))
    }

    /// Maps a model point into Windows `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK`
    /// normalized `[0, 65535]` coordinates.
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    pub fn to_win32_virtual_desktop(
        &self,
        display_id: u16,
        point: Point,
        mode: CoordMode,
    ) -> Option<(i32, i32)> {
        let (gx, gy) = self.to_global_logical(display_id, point, mode)?;
        let w = self.virtual_bounds.width.saturating_sub(1).max(1) as f32;
        let h = self.virtual_bounds.height.saturating_sub(1).max(1) as f32;
        let abs_x = (((gx - self.virtual_bounds.min_x as f32) / w) * 65_535.0)
            .clamp(0.0, 65_535.0)
            .round() as i32;
        let abs_y = (((gy - self.virtual_bounds.min_y as f32) / h) * 65_535.0)
            .clamp(0.0, 65_535.0)
            .round() as i32;
        Some((abs_x, abs_y))
    }

    /// Maps a global logical point back into normalized `[0, 1000]` coordinates on `display_id`.
    #[allow(clippy::cast_precision_loss)]
    pub fn from_global_logical(&self, display_id: u16, gx: f32, gy: f32) -> Option<Point> {
        let disp = self.display(display_id)?;
        let w = disp.logical_width.saturating_sub(1).max(1) as f32;
        let h = disp.logical_height.saturating_sub(1).max(1) as f32;
        let nx = (((gx - disp.origin_x as f32) / w) * 1000.0).clamp(0.0, 1000.0);
        let ny = (((gy - disp.origin_y as f32) / h) * 1000.0).clamp(0.0, 1000.0);
        Some(Point::new(nx, ny))
    }
}

/// Maximum control width (px) eligible for magnetic center-snapping.
const MAX_SNAP_CONTROL_WIDTH: u32 = 160;

/// Maximum control height (px) eligible for magnetic center-snapping.
const MAX_SNAP_CONTROL_HEIGHT: u32 = 64;

/// Applies `< 1 ms` magnetic sub-pixel click snapping toward a small accessibility control's safe center.
///
/// Only snaps small controls (`<= 160x64 px`) so clicks inside large container windows
/// (such as the taskbar, editor canvas, or browser viewport) are never pulled to the window center.
#[allow(clippy::cast_precision_loss)]
pub fn magnetic_snap_logical(
    logical_x: f32,
    logical_y: f32,
    candidate: &InteractiveNode,
    snap_radius_px: f32,
) -> Option<(f32, f32)> {
    if !candidate.enabled
        || candidate.bounds.width == 0
        || candidate.bounds.height == 0
        || candidate.bounds.width > MAX_SNAP_CONTROL_WIDTH
        || candidate.bounds.height > MAX_SNAP_CONTROL_HEIGHT
    {
        return None;
    }
    let left = candidate.bounds.x as f32;
    let top = candidate.bounds.y as f32;
    let right = left + candidate.bounds.width as f32;
    let bottom = top + candidate.bounds.height as f32;

    let near_x = logical_x >= left - snap_radius_px && logical_x <= right + snap_radius_px;
    let near_y = logical_y >= top - snap_radius_px && logical_y <= bottom + snap_radius_px;
    if !near_x || !near_y {
        return None;
    }

    let cx = left + candidate.bounds.width as f32 * 0.5;
    let cy = top + candidate.bounds.height as f32 * 0.5;
    Some((cx, cy))
}

fn compute_virtual_bounds(displays: &[DisplayInfo]) -> VirtualDesktopBounds {
    if displays.is_empty() {
        return VirtualDesktopBounds {
            min_x: 0,
            min_y: 0,
            width: 1,
            height: 1,
        };
    }
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    for d in displays {
        min_x = min_x.min(d.origin_x);
        min_y = min_y.min(d.origin_y);
        let right = d
            .origin_x
            .saturating_add(i32::try_from(d.logical_width).unwrap_or(i32::MAX));
        let bottom = d
            .origin_y
            .saturating_add(i32::try_from(d.logical_height).unwrap_or(i32::MAX));
        max_x = max_x.max(right);
        max_y = max_y.max(bottom);
    }
    VirtualDesktopBounds {
        min_x,
        min_y,
        width: u32::try_from(max_x.saturating_sub(min_x))
            .unwrap_or(1)
            .max(1),
        height: u32::try_from(max_y.saturating_sub(min_y))
            .unwrap_or(1)
            .max(1),
    }
}
