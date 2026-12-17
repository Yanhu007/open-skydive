//! Guided OS permission onboarding observer (`SkyPermissions`-style).
//!
//! Reads live Accessibility snapshots of macOS `System Settings` (or Windows `Settings`)
//! to recognize the active TCC pane or authentication sheet and compute a side-docked
//! guide arrow + instruction callout for first-time Screen Recording & Accessibility setup.

use serde::{Deserialize, Serialize};
use skydive_proto::Point;

use crate::traits::AccessibilitySnapshot;

/// Pending permission step required before full desktop automation can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionStep {
    /// macOS Screen Recording TCC permission.
    ScreenRecording,
    /// macOS Accessibility TCC permission.
    Accessibility,
    /// All required OS permissions are granted.
    Complete,
}

/// Detected page state inside macOS System Settings / Windows Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemSettingsPage {
    /// System Settings is not currently in the foreground.
    NotOpen,
    /// Privacy & Security overview page.
    PrivacyRoot,
    /// Screen & System Audio Recording list pane.
    ScreenRecordingPane,
    /// Accessibility app permission list pane.
    AccessibilityPane,
    /// OS Touch ID / password authentication sheet is visible.
    AuthPrompt,
    /// System Settings is open on another unrelated pane.
    Other,
}

/// Side-docked visual callout and directional arrow specification rendered by the overlay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PermissionGuideCallout {
    /// Active missing permission step.
    pub step: PermissionStep,
    /// Recognized System Settings page state.
    pub detected_page: SystemSettingsPage,
    /// Normalized `[0, 1000]` tail point for the side-docked guide arrow.
    pub arrow_from: Point,
    /// Normalized `[0, 1000]` target point beside the Settings permission toggle/list.
    pub target_anchor: Point,
    /// Short heading shown inside the guide card.
    pub title: String,
    /// Step-specific user instruction.
    pub instruction: String,
    /// Deep-link URL to open the exact OS Settings pane directly.
    pub settings_url: String,
}

/// Inspects `snapshot` to classify which macOS/Windows Settings pane is currently frontmost.
pub fn detect_system_settings_page(snapshot: &AccessibilitySnapshot) -> SystemSettingsPage {
    let app = snapshot.frontmost_app.to_ascii_lowercase();
    if app.contains("coreautha")
        || app.contains("securityagent")
        || app.contains("credentialui")
        || snapshot
            .focused_element
            .as_ref()
            .is_some_and(|e| e.is_password)
    {
        return SystemSettingsPage::AuthPrompt;
    }
    let is_settings = app.contains("system settings")
        || app.contains("system preferences")
        || app == "settings"
        || app.contains("systemsettings");
    if !is_settings {
        return SystemSettingsPage::NotOpen;
    }

    let joined_labels: String = snapshot
        .interactive_nodes
        .iter()
        .map(|n| n.name.to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join(" | ");

    if joined_labels.contains("screen & system audio recording")
        || joined_labels.contains("screen recording")
    {
        SystemSettingsPage::ScreenRecordingPane
    } else if joined_labels.contains("accessibility")
        && (joined_labels.contains("allow the applications below")
            || joined_labels.contains("add application")
            || joined_labels.contains("open-skydive"))
    {
        SystemSettingsPage::AccessibilityPane
    } else if joined_labels.contains("privacy & security") || joined_labels.contains("privacy") {
        SystemSettingsPage::PrivacyRoot
    } else {
        SystemSettingsPage::Other
    }
}

/// Computes a side-docked [`PermissionGuideCallout`] for the next missing OS permission,
/// returning `None` once both Screen Recording and Accessibility are granted.
#[allow(clippy::cast_precision_loss)]
pub fn build_permission_guide(
    snapshot: &AccessibilitySnapshot,
    screen_recording_granted: bool,
    accessibility_granted: bool,
    display_size: (u32, u32),
) -> Option<PermissionGuideCallout> {
    let step = if !screen_recording_granted {
        PermissionStep::ScreenRecording
    } else if !accessibility_granted {
        PermissionStep::Accessibility
    } else {
        return None;
    };

    let detected_page = detect_system_settings_page(snapshot);
    let (title, settings_url) = match step {
        PermissionStep::ScreenRecording => (
            "Enable Screen Recording".to_owned(),
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
                .to_owned(),
        ),
        PermissionStep::Accessibility => (
            "Enable Accessibility".to_owned(),
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
                .to_owned(),
        ),
        PermissionStep::Complete => return None,
    };

    let instruction = match (step, detected_page) {
        (_, SystemSettingsPage::AuthPrompt) => {
            "Approve the system Touch ID / password prompt to save your permission change."
                .to_owned()
        }
        (PermissionStep::ScreenRecording, SystemSettingsPage::ScreenRecordingPane) => {
            "Toggle open-skydive ON (or drag the app icon into the Screen Recording list)."
                .to_owned()
        }
        (PermissionStep::Accessibility, SystemSettingsPage::AccessibilityPane) => {
            "Toggle open-skydive ON (or drag the app icon into the Accessibility list).".to_owned()
        }
        _ => format!("Open {title} in System Settings and enable open-skydive."),
    };

    let disp_w = display_size.0.max(1) as f32;
    let disp_h = display_size.1.max(1) as f32;
    let win = snapshot.window_bounds;
    let (arrow_from, target_anchor) =
        if detected_page != SystemSettingsPage::NotOpen && win.width > 0 && win.height > 0 {
            let win_right = (win.x as f32 + win.width as f32) / disp_w * 1000.0;
            let win_mid_y = (win.y as f32 + win.height as f32 * 0.42) / disp_h * 1000.0;
            let anchor_x = (win_right - 35.0).clamp(80.0, 920.0);
            let from_x = if win_right + 140.0 <= 980.0 {
                (win_right + 110.0).min(970.0)
            } else {
                ((win.x as f32 / disp_w) * 1000.0 - 90.0).max(30.0)
            };
            (
                Point::new(from_x, win_mid_y.clamp(80.0, 920.0)),
                Point::new(anchor_x, win_mid_y.clamp(80.0, 920.0)),
            )
        } else {
            (Point::new(640.0, 180.0), Point::new(500.0, 180.0))
        };

    Some(PermissionGuideCallout {
        step,
        detected_page,
        arrow_from,
        target_anchor,
        title,
        instruction,
        settings_url,
    })
}

#[cfg(test)]
mod tests {
    use skydive_proto::{InteractiveNode, RectPx};

    use super::*;

    #[test]
    fn permission_guide_detects_macos_settings_panes_and_anchors_side_arrow() {
        let snap = AccessibilitySnapshot {
            frontmost_app: "System Settings".to_owned(),
            window_bounds: RectPx {
                x: 200,
                y: 120,
                width: 720,
                height: 600,
            },
            focused_element: None,
            interactive_nodes: vec![InteractiveNode {
                role: "AXStaticText".to_owned(),
                name: "Screen & System Audio Recording".to_owned(),
                bounds: RectPx {
                    x: 420,
                    y: 180,
                    width: 260,
                    height: 24,
                },
                enabled: true,
                is_password: false,
            }],
        };

        let callout = build_permission_guide(&snap, false, false, (1920, 1080)).unwrap();
        assert_eq!(callout.step, PermissionStep::ScreenRecording);
        assert_eq!(
            callout.detected_page,
            SystemSettingsPage::ScreenRecordingPane
        );
        assert!(callout.arrow_from.x > callout.target_anchor.x);
        assert!(callout.settings_url.contains("Privacy_ScreenCapture"));

        // Once both permissions are granted, guide disappears.
        assert!(build_permission_guide(&snap, true, true, (1920, 1080)).is_none());
    }
}
