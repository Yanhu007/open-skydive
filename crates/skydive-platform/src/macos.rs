//! macOS native backend (`ScreenCaptureKit`, `CGEvent` + `CGEventSourceUserData`,
//! `AXUIElement`, and `NSPanel` `.nonactivatingPanel`).

use skydive_proto::{InteractiveNode, MouseButton};

use crate::capture::CapturedRgbaFrame;
use crate::coordinates::DisplayInfo;
use crate::magic_tag::SyntheticEventTag;
use crate::traits::{
    AccessibilityProvider, AccessibilitySnapshot, DisplayTopologyProvider, InputInjector,
    PlatformError, ScreenCaptureProvider,
};

/// macOS platform backend handle (compiled on `target_os = "macos"`).
#[derive(Debug, Clone)]
pub struct MacOsPlatform {
    tag: SyntheticEventTag,
}

impl MacOsPlatform {
    /// Creates a new macOS platform handle carrying `tag` for `CGEventSourceUserData`.
    pub const fn new(tag: SyntheticEventTag) -> Self {
        Self { tag }
    }

    /// Returns the `CGEventSourceUserData` magic tag.
    pub const fn event_tag(&self) -> SyntheticEventTag {
        self.tag
    }
}

impl InputInjector for MacOsPlatform {
    fn event_tag(&self) -> SyntheticEventTag {
        self.tag
    }

    fn move_cursor(&self, _x: f32, _y: f32) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(
            "CGEvent cursor move requires macOS host build",
        ))
    }

    fn click(&self, _button: MouseButton, _at: Option<(f32, f32)>) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(
            "CGEvent click requires macOS host build",
        ))
    }

    fn scroll(&self, _dy: i32, _dx: i32) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(
            "CGEvent scroll requires macOS host build",
        ))
    }

    fn inject_unicode_text(&self, _text: &str) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(
            "CGEvent Unicode injection requires macOS host build",
        ))
    }

    fn press_key(&self, _key: &str) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(
            "CGEvent key press requires macOS host build",
        ))
    }

    fn hotkey(&self, _keys: &[String]) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(
            "CGEvent hotkey requires macOS host build",
        ))
    }

    fn release_all(&self) -> Result<(), PlatformError> {
        Ok(())
    }
}

impl AccessibilityProvider for MacOsPlatform {
    fn element_at_point(&self, _x: f32, _y: f32) -> Result<Option<InteractiveNode>, PlatformError> {
        Err(PlatformError::Unsupported(
            "AXUIElementCopyElementAtPosition requires macOS host build",
        ))
    }

    fn inspect_frontmost(&self) -> Result<AccessibilitySnapshot, PlatformError> {
        Err(PlatformError::Unsupported(
            "AXUIElement inspection requires macOS host build",
        ))
    }
}

impl DisplayTopologyProvider for MacOsPlatform {
    fn displays(&self) -> Result<Vec<DisplayInfo>, PlatformError> {
        Err(PlatformError::Unsupported(
            "CGGetActiveDisplayList requires macOS host build",
        ))
    }
}

impl ScreenCaptureProvider for MacOsPlatform {
    fn capture_display(&self, _display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
        Err(PlatformError::Unsupported(
            "ScreenCaptureKit SCStream requires macOS host build",
        ))
    }
}
