//! macOS native backend scaffolding (`ScreenCaptureKit`, `CGEvent` + `CGEventSourceUserData`,
//! `AXUIElement`, and `NSPanel` `.nonactivatingPanel`).

use crate::magic_tag::SyntheticEventTag;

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
