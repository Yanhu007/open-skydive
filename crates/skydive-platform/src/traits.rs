//! Cross-platform OS abstraction traits and deterministic simulated backend.

use skydive_proto::{InteractiveNode, MouseButton, NackReason, RectPx};
use thiserror::Error;

use crate::capture::CapturedRgbaFrame;
use crate::coordinates::DisplayInfo;
use crate::magic_tag::SyntheticEventTag;

/// Errors returned by OS platform backends.
#[derive(Debug, Error)]
pub enum PlatformError {
    /// An in-flight gesture lost its input or display precondition.
    #[error("input interrupted: {0:?}")]
    Interrupted(NackReason),
    /// OS rejected or failed an input injection call.
    #[error("input injection failed: {0}")]
    InputInjection(String),
    /// Screen capture failed or permission was denied (e.g. macOS TCC).
    #[error("screen capture failed: {0}")]
    Capture(String),
    #[error("desktop target changed or its previous activation is not yet confirmed")]
    StaleTarget,
    #[error(
        "original button identity expired; verify prior effects before authorizing a new request"
    )]
    ButtonRetired,
    #[error("foreground application or window changed or became unavailable")]
    WindowChanged,
    /// Accessibility / `UIAutomation` query failed.
    #[error("accessibility query failed: {0}")]
    Accessibility(String),
    /// Window capture-exclusion call failed.
    #[error("failed to exclude window from capture: {0}")]
    WindowExclusion(String),
    /// Feature is not supported on the current platform.
    #[error("unsupported on this platform: {0}")]
    Unsupported(&'static str),
}

/// One phase of a left-button drag in global logical coordinates.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "phase", content = "at", rename_all = "snake_case")]
pub enum DragEvent {
    #[serde(rename = "down")]
    Press(f32, f32),
    Move(f32, f32),
    /// On cancellation release in place, never jump to the intended destination.
    #[serde(rename = "up")]
    Release(Option<(f32, f32)>),
}

/// Snapshot of frontmost window & interactive accessibility controls.
#[derive(Debug, Clone, Default)]
pub struct AccessibilitySnapshot {
    /// Frontmost application name / executable.
    pub frontmost_app: String,
    /// Frontmost window bounds in logical pixels.
    pub window_bounds: RectPx,
    /// Currently focused UI element, if any.
    pub focused_element: Option<InteractiveNode>,
    /// Bounded list of interactive elements.
    pub interactive_nodes: Vec<InteractiveNode>,
}

/// Local, short-lived object identity. Never included in observations or traces.
#[derive(PartialEq, Eq)]
pub enum AccessibilityId {
    Window {
        handle: usize,
        process_id: u32,
    },
    /// A provider's runtime ID, scoped to the identified window.
    Runtime(Vec<i32>),
    /// A runtime ID whose native host can be replaced within the same top-level window.
    Hosted {
        handle: usize,
        runtime_id: Vec<i32>,
    },
    #[cfg(target_os = "macos")]
    Ax(crate::macos_accessibility::AxIdentity),
}

impl std::fmt::Debug for AccessibilityId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AccessibilityId(..)")
    }
}

/// Abstraction over OS synthetic pointer and keyboard injection.
///
/// Implementations MUST stamp every injected event with [`SyntheticEventTag`].
pub trait InputInjector: Send + Sync {
    /// Returns the magic tag stamped onto every synthetic event.
    fn event_tag(&self) -> SyntheticEventTag;

    /// Moves the cursor to global logical coordinates `(x, y)`.
    fn move_cursor(&self, x: f32, y: f32) -> Result<(), PlatformError>;

    /// Native pointer location for validating `click` without coordinates. A
    /// virtual injector may instead use the executor's last dispatched move.
    fn cursor_position(&self) -> Result<Option<(f32, f32)>, PlatformError> {
        Ok(None)
    }

    /// Performs a mouse click at the current or specified global logical coordinate.
    fn click(&self, button: MouseButton, at: Option<(f32, f32)>) -> Result<(), PlatformError>;

    /// Dispatches a tagged drag phase. Cursor moves alone cannot implement a drag.
    fn drag_event(&self, _event: DragEvent) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported("left-button drag"))
    }

    /// Scrolls vertically (`dy`) and horizontally (`dx`).
    fn scroll(&self, dy: i32, dx: i32) -> Result<(), PlatformError>;

    /// Injects arbitrary Unicode text (including CJK and Emoji) bypassing OS IMEs.
    fn inject_unicode_text(&self, text: &str) -> Result<(), PlatformError>;

    /// Taps a single normalized key (e.g. `Return`, `Tab`, `Escape`).
    fn press_key(&self, key: &str) -> Result<(), PlatformError>;

    /// Send a single tagged key-down and retain ownership until `release_all`.
    /// Unsupported backends must not simulate a tap or acknowledge a no-op.
    fn hold_key(&self, _key: &str) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported("sustained keyboard input"))
    }

    /// Dispatches a keyboard shortcut chord (e.g. `["ctrl", "shift", "p"]`).
    fn hotkey(&self, keys: &[String]) -> Result<(), PlatformError>;

    /// Releases all currently held modifier keys and mouse buttons.
    fn release_all(&self) -> Result<(), PlatformError>;
}

/// Abstraction over OS accessibility hit-testing (`AXUIElement` / `UIAutomation`).
pub trait AccessibilityProvider: Send + Sync {
    /// Performs a `< 1 ms` bounded hit-test at global logical `(x, y)`.
    fn element_at_point(&self, x: f32, y: f32) -> Result<Option<InteractiveNode>, PlatformError>;

    /// Captures a concise interactive tree for the frontmost window.
    fn inspect_frontmost(&self) -> Result<AccessibilitySnapshot, PlatformError>;

    /// Return the identity of the foreground window that supplied the snapshot.
    /// Explicit sequences require identity, including on isolated desktops.
    fn inspect_button_window(
        &self,
    ) -> Result<(AccessibilitySnapshot, AccessibilityId), PlatformError> {
        Err(PlatformError::Unsupported("window identity"))
    }

    /// For a single hit test, native providers need not traverse the whole window.
    fn foreground_window_identity(&self) -> Result<AccessibilityId, PlatformError> {
        self.inspect_button_window().map(|(_, window)| window)
    }

    /// Foreground window and keyboard recipient, without reading the field value.
    fn focused_input_identity(&self) -> Result<(AccessibilityId, AccessibilityId), PlatformError> {
        Err(PlatformError::Unsupported("keyboard focus identity"))
    }

    /// Identify the actual hit, verifying its window and metadata in the same lookup.
    fn identify_button(
        &self,
        _window: &AccessibilityId,
        _point: (f32, f32),
        _expected: &InteractiveNode,
    ) -> Result<AccessibilityId, PlatformError> {
        Err(PlatformError::Unsupported("button identity"))
    }

    /// Only true if the original object is known to be permanently invalid.
    /// An unavailable control, a timeout or a different hit is not proof.
    fn button_identity_retired(&self, _original: &AccessibilityId) -> bool {
        false
    }

    /// Optional activity signal on the bound window, not a search of its
    /// descendants. Missing evidence cannot clear a previously reported busy state.
    fn button_window_busy(&self, _window: &AccessibilityId) -> Result<Option<bool>, PlatformError> {
        Ok(None)
    }

    /// Fast `< 0.2 ms` query returning only the frontmost application name without traversing the UI tree.
    fn frontmost_app_name(&self) -> Option<String> {
        self.inspect_frontmost()
            .ok()
            .map(|s| s.frontmost_app)
            .filter(|n| !n.is_empty())
    }

    /// Fast `< 0.2 ms` query checking whether the currently focused control is a password field.
    fn is_focused_password(&self) -> bool {
        self.inspect_frontmost()
            .ok()
            .and_then(|s| s.focused_element)
            .is_some_and(|el| el.is_password)
    }

    /// Returns `true` when either OS-wide Secure Input (`IsSecureEventInputEnabled()` on macOS)
    /// or a focused password input (`AXSecureTextField` / UIA `IsPassword` / `ES_PASSWORD`) is active.
    fn is_secure_input_active(&self) -> bool {
        crate::input_guards::is_os_secure_input_enabled() || self.is_focused_password()
    }

    /// Background-first semantic click dispatch (`IUIAutomationInvokePattern::Invoke` on Windows;
    /// `AXPress` on macOS) that activates a control without warping the user's physical pointer.
    ///
    /// Returns `Ok(true)` when invoked semantically, or `Ok(false)` to fall back to OS pointer injection.
    fn try_background_invoke(&self, _x: f32, _y: f32) -> Result<bool, PlatformError> {
        Ok(false)
    }

    /// Background-first semantic text entry (`IUIAutomationValuePattern::SetValue` on Windows;
    /// `AXValue` write on macOS) for editable non-password controls.
    ///
    /// Returns `Ok(true)` when written semantically, or `Ok(false)` to fall back to OS keyboard injection.
    fn try_background_set_value(&self, _text: &str) -> Result<bool, PlatformError> {
        Ok(false)
    }
}

/// Abstraction over live multi-monitor display topology discovery.
pub trait DisplayTopologyProvider: Send + Sync {
    /// Returns all currently active displays with their logical bounds and DPI scale factors.
    fn displays(&self) -> Result<Vec<DisplayInfo>, PlatformError>;
}

/// Abstraction over OS screen capture excluding `open-skydive` own overlay/HUD windows.
pub trait ScreenCaptureProvider: Send + Sync {
    /// Captures a single RGBA8 frame for `display_id` (`0` = primary display).
    fn capture_display(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError>;

    /// Request a new sensor sample, bypassing any streaming cache on timeout.
    fn capture_fresh(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
        self.capture_display(display_id)
    }
}
