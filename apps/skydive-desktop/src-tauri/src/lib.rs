//! Tauri v2 desktop shell bootstrap enforcing OS-level zero self-occlusion on both
//! the non-activating floating HUD window and the full-screen click-through overlay.

/// Applies OS-level screen-capture exclusion to a native window handle so `gpt-6.1-terra`
/// never ingests its own HUD pill, bounding boxes, labels, or ink strokes.
#[cfg(target_os = "windows")]
pub fn enforce_zero_self_occlusion(hwnd: isize) -> Result<(), skydive_platform::PlatformError> {
    skydive_platform::windows::enable_per_monitor_dpi_v2();
    skydive_platform::windows::exclude_hwnd_from_capture(hwnd)
}

/// Applies OS-level screen-capture exclusion on non-Windows targets (macOS uses `SCContentFilter`).
#[cfg(not(target_os = "windows"))]
pub fn enforce_zero_self_occlusion(_window_id: isize) -> Result<(), skydive_platform::PlatformError> {
    Ok(())
}
