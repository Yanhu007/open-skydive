//! Pre-encode privacy redaction (`SecureFieldMask`) and Private Mode single-app capture isolation.
//!
//! - Redacts password-field rectangles (`AXSecureTextField` / UIA `IsPassword` / `ES_PASSWORD`)
//!   directly in RGBA pixel space before any image is encoded or transmitted.
//! - Fails closed (`FramePrivacyVerdict::Hold`) when OS Secure Input is active without verifiable
//!   password bounds, when Accessibility inspection fails under strict mode, or when Private Mode
//!   cannot verify the target application's window bounds.

use skydive_proto::RectPx;

use crate::capture::CapturedRgbaFrame;
use crate::coordinates::DisplayInfo;
use crate::traits::{AccessibilityProvider, AccessibilitySnapshot};

/// Reason why a captured screen frame was held locally instead of being encoded and sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameHoldReason {
    /// OS-wide Secure Input is active and password bounds could not be isolated.
    SecureInputActiveNoBounds,
    /// Focused password field reported zero/missing bounds so it cannot be safely masked.
    FocusedPasswordNoBounds,
    /// Accessibility inspection failed in strict fail-closed mode.
    AccessibilityUnavailable(String),
    /// Private Mode target application is not visible or does not match the frontmost window.
    PrivateTargetNotVisible(String),
}

impl FrameHoldReason {
    /// User-facing overlay message explaining why frame streaming paused.
    pub fn overlay_message(&self) -> String {
        match self {
            Self::SecureInputActiveNoBounds => {
                "Screen paused: OS Secure Input is active".to_owned()
            }
            Self::FocusedPasswordNoBounds => {
                "Screen paused: a password field is focused without maskable bounds".to_owned()
            }
            Self::AccessibilityUnavailable(_) => {
                "Allow Accessibility so password fields can be hidden before capture".to_owned()
            }
            Self::PrivateTargetNotVisible(app) => {
                format!("Private Mode paused: keep `{app}` visible to continue")
            }
        }
    }
}

/// Outcome of pre-encode privacy evaluation for a single screen frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FramePrivacyVerdict {
    /// Frame may be encoded after applying `mask_rects` (blacked out) and optional
    /// `private_keep_rect` (Private Mode: black out everything outside this window rect).
    Allow {
        /// Global logical pixel rectangles to black out (password fields).
        mask_rects: Vec<RectPx>,
        /// When `Some(rect)`, black out every pixel outside `rect` (Private Mode).
        private_keep_rect: Option<RectPx>,
    },
    /// Fail-closed: hold the frame and do not transmit it to any model or remote peer.
    Hold(FrameHoldReason),
}

/// Policy controlling pre-encode [`evaluate_frame_privacy`].
#[derive(Debug, Clone, Default)]
pub struct PrivacyMaskPolicy {
    /// Enable pre-encode pixel redaction of password fields (`SecureFieldMask`).
    pub secure_field_mask: bool,
    /// When `true`, fail closed if Accessibility inspection errors out.
    pub fail_closed_on_a11y_error: bool,
    /// Optional Private Mode: isolate capture strictly to this target application name.
    pub private_target_app: Option<String>,
}

/// Evaluates whether `frame` may be sent, which password rectangles must be redacted, and
/// whether Private Mode restricts visibility to a single window rectangle.
pub fn evaluate_frame_privacy(
    policy: &PrivacyMaskPolicy,
    a11y: Option<&dyn AccessibilityProvider>,
) -> FramePrivacyVerdict {
    if !policy.secure_field_mask && policy.private_target_app.is_none() {
        return FramePrivacyVerdict::Allow {
            mask_rects: Vec::new(),
            private_keep_rect: None,
        };
    }

    let os_secure = crate::input_guards::is_os_secure_input_enabled();

    let Some(provider) = a11y else {
        if os_secure {
            return FramePrivacyVerdict::Hold(FrameHoldReason::SecureInputActiveNoBounds);
        }
        if let Some(target) = &policy.private_target_app {
            return FramePrivacyVerdict::Hold(FrameHoldReason::PrivateTargetNotVisible(
                target.clone(),
            ));
        }
        if policy.fail_closed_on_a11y_error {
            return FramePrivacyVerdict::Hold(FrameHoldReason::AccessibilityUnavailable(
                "no accessibility provider configured".to_owned(),
            ));
        }
        return FramePrivacyVerdict::Allow {
            mask_rects: Vec::new(),
            private_keep_rect: None,
        };
    };

    let snapshot = match provider.inspect_frontmost() {
        Ok(snap) => snap,
        Err(err) => {
            if os_secure {
                return FramePrivacyVerdict::Hold(FrameHoldReason::SecureInputActiveNoBounds);
            }
            if policy.fail_closed_on_a11y_error || policy.private_target_app.is_some() {
                return FramePrivacyVerdict::Hold(FrameHoldReason::AccessibilityUnavailable(
                    err.to_string(),
                ));
            }
            return FramePrivacyVerdict::Allow {
                mask_rects: Vec::new(),
                private_keep_rect: None,
            };
        }
    };

    evaluate_snapshot_privacy(policy, &snapshot, os_secure)
}

/// Pure snapshot-level evaluator (also directly unit-testable without OS hooks).
pub fn evaluate_snapshot_privacy(
    policy: &PrivacyMaskPolicy,
    snapshot: &AccessibilitySnapshot,
    os_secure_input: bool,
) -> FramePrivacyVerdict {
    let mut mask_rects = Vec::new();

    if policy.secure_field_mask {
        if let Some(focused) = &snapshot.focused_element
            && is_password_node(focused)
        {
            if focused.bounds.width == 0 || focused.bounds.height == 0 {
                return FramePrivacyVerdict::Hold(FrameHoldReason::FocusedPasswordNoBounds);
            }
            mask_rects.push(focused.bounds);
        }
        for node in &snapshot.interactive_nodes {
            if is_password_node(node) && node.bounds.width > 0 && node.bounds.height > 0 {
                mask_rects.push(node.bounds);
            }
        }
        if os_secure_input && mask_rects.is_empty() {
            return FramePrivacyVerdict::Hold(FrameHoldReason::SecureInputActiveNoBounds);
        }
    }

    let private_keep_rect = if let Some(target_app) = &policy.private_target_app {
        let target_lower = target_app.trim().to_ascii_lowercase();
        let front_lower = snapshot.frontmost_app.trim().to_ascii_lowercase();
        let matches_app = !target_lower.is_empty()
            && !front_lower.is_empty()
            && (front_lower.contains(&target_lower) || target_lower.contains(&front_lower));
        if !matches_app || snapshot.window_bounds.width == 0 || snapshot.window_bounds.height == 0 {
            return FramePrivacyVerdict::Hold(FrameHoldReason::PrivateTargetNotVisible(
                target_app.clone(),
            ));
        }
        Some(snapshot.window_bounds)
    } else {
        None
    };

    FramePrivacyVerdict::Allow {
        mask_rects,
        private_keep_rect,
    }
}

/// Applies pre-encode pixel redaction directly onto `frame.rgba`:
/// - Blacks out all pixels outside `private_keep_rect` when Private Mode is active;
/// - Blacks out every rectangle in `mask_rects` (with a 4 px safety margin) so password inputs
///   are never encoded into WebP/JPEG frames.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
pub fn apply_privacy_masks_rgba(
    frame: &mut CapturedRgbaFrame,
    display: Option<DisplayInfo>,
    mask_rects: &[RectPx],
    private_keep_rect: Option<RectPx>,
) {
    if frame.width == 0
        || frame.height == 0
        || (mask_rects.is_empty() && private_keep_rect.is_none())
    {
        return;
    }

    let (origin_x, origin_y, sx, sy) = match display {
        Some(d) if d.logical_width > 0 && d.logical_height > 0 => (
            f64::from(d.origin_x),
            f64::from(d.origin_y),
            f64::from(frame.width) / f64::from(d.logical_width),
            f64::from(frame.height) / f64::from(d.logical_height),
        ),
        _ => (0.0, 0.0, 1.0, 1.0),
    };

    let map_rect = |r: RectPx, pad: f64| -> (u32, u32, u32, u32) {
        let x0 = ((f64::from(r.x) - origin_x - pad) * sx)
            .floor()
            .clamp(0.0, f64::from(frame.width)) as u32;
        let y0 = ((f64::from(r.y) - origin_y - pad) * sy)
            .floor()
            .clamp(0.0, f64::from(frame.height)) as u32;
        let x1 = ((f64::from(r.x) + f64::from(r.width) - origin_x + pad) * sx)
            .ceil()
            .clamp(0.0, f64::from(frame.width)) as u32;
        let y1 = ((f64::from(r.y) + f64::from(r.height) - origin_y + pad) * sy)
            .ceil()
            .clamp(0.0, f64::from(frame.height)) as u32;
        (x0, y0, x1, y1)
    };

    // 1. Private Mode: black out everything outside the target application's window bounds.
    if let Some(keep) = private_keep_rect {
        let (kx0, ky0, kx1, ky1) = map_rect(keep, 0.0);
        for py in 0..frame.height {
            let row_off = (py as usize) * (frame.width as usize) * 4;
            let inside_y = py >= ky0 && py < ky1;
            for px in 0..frame.width {
                if !inside_y || px < kx0 || px >= kx1 {
                    let idx = row_off + (px as usize) * 4;
                    if idx + 3 < frame.rgba.len() {
                        frame.rgba[idx..idx + 4].copy_from_slice(&[0, 0, 0, 255]);
                    }
                }
            }
        }
    }

    // 2. SecureFieldMask: black out each password rectangle with a 4 px safety border.
    for &rect in mask_rects {
        let (x0, y0, x1, y1) = map_rect(rect, 4.0);
        for py in y0..y1 {
            let row_off = (py as usize) * (frame.width as usize) * 4;
            for px in x0..x1 {
                let idx = row_off + (px as usize) * 4;
                if idx + 3 < frame.rgba.len() {
                    frame.rgba[idx..idx + 4].copy_from_slice(&[0, 0, 0, 255]);
                }
            }
        }
    }
}

fn is_password_node(node: &skydive_proto::InteractiveNode) -> bool {
    if node.is_password {
        return true;
    }
    let role_lower = node.role.to_ascii_lowercase();
    role_lower.contains("secure") || role_lower.contains("password")
}

#[cfg(test)]
mod tests {
    use skydive_proto::InteractiveNode;

    use super::*;

    fn white_frame(w: u32, h: u32) -> CapturedRgbaFrame {
        CapturedRgbaFrame {
            capture_ntp_ms: 1,
            display_id: 0,
            width: w,
            height: h,
            rgba: vec![255u8; (w * h * 4) as usize],
        }
    }

    #[test]
    fn secure_field_mask_blacks_out_password_rect_and_fails_closed_when_unbounded() {
        let policy = PrivacyMaskPolicy {
            secure_field_mask: true,
            fail_closed_on_a11y_error: true,
            private_target_app: None,
        };

        // Case 1: Focused password with valid bounds -> redacts exact region to black.
        let snap = AccessibilitySnapshot {
            frontmost_app: "Chrome".to_owned(),
            window_bounds: RectPx {
                x: 0,
                y: 0,
                width: 100,
                height: 100,
            },
            focused_element: Some(InteractiveNode {
                role: "AXSecureTextField".to_owned(),
                name: "Password".to_owned(),
                bounds: RectPx {
                    x: 20,
                    y: 30,
                    width: 40,
                    height: 10,
                },
                enabled: true,
                is_password: true,
            }),
            interactive_nodes: Vec::new(),
        };
        let verdict = evaluate_snapshot_privacy(&policy, &snap, true);
        let FramePrivacyVerdict::Allow { mask_rects, .. } = verdict else {
            panic!("expected Allow with mask rect");
        };
        assert_eq!(mask_rects.len(), 1);

        let mut frame = white_frame(100, 100);
        apply_privacy_masks_rgba(&mut frame, None, &mask_rects, None);
        // Inside password box (30, 35) must be pure black.
        let inside_idx = (35 * 100 + 30) * 4;
        assert_eq!(&frame.rgba[inside_idx..inside_idx + 4], &[0, 0, 0, 255]);
        // Outside password box (5, 5) remains untouched white.
        let outside_idx = (5 * 100 + 5) * 4;
        assert_eq!(
            &frame.rgba[outside_idx..outside_idx + 4],
            &[255, 255, 255, 255]
        );

        // Case 2: Focused password with zero bounds -> fail-closed Hold.
        let zero_snap = AccessibilitySnapshot {
            focused_element: Some(InteractiveNode {
                role: "Edit".to_owned(),
                name: String::new(),
                bounds: RectPx::default(),
                enabled: true,
                is_password: true,
            }),
            ..snap.clone()
        };
        assert_eq!(
            evaluate_snapshot_privacy(&policy, &zero_snap, false),
            FramePrivacyVerdict::Hold(FrameHoldReason::FocusedPasswordNoBounds)
        );

        // Case 3: OS Secure Input active with no maskable password rects -> fail-closed Hold.
        let empty_snap = AccessibilitySnapshot {
            frontmost_app: "Terminal".to_owned(),
            ..AccessibilitySnapshot::default()
        };
        assert_eq!(
            evaluate_snapshot_privacy(&policy, &empty_snap, true),
            FramePrivacyVerdict::Hold(FrameHoldReason::SecureInputActiveNoBounds)
        );
    }

    #[test]
    fn private_mode_masks_exterior_pixels_and_holds_when_other_app_is_frontmost() {
        let policy = PrivacyMaskPolicy {
            secure_field_mask: true,
            fail_closed_on_a11y_error: false,
            private_target_app: Some("Excel".to_owned()),
        };

        let other_app = AccessibilitySnapshot {
            frontmost_app: "Slack".to_owned(),
            window_bounds: RectPx {
                x: 0,
                y: 0,
                width: 100,
                height: 100,
            },
            ..AccessibilitySnapshot::default()
        };
        assert_eq!(
            evaluate_snapshot_privacy(&policy, &other_app, false),
            FramePrivacyVerdict::Hold(FrameHoldReason::PrivateTargetNotVisible("Excel".to_owned()))
        );

        let target_snap = AccessibilitySnapshot {
            frontmost_app: "Microsoft Excel".to_owned(),
            window_bounds: RectPx {
                x: 20,
                y: 20,
                width: 50,
                height: 50,
            },
            ..AccessibilitySnapshot::default()
        };
        let FramePrivacyVerdict::Allow {
            mask_rects,
            private_keep_rect,
        } = evaluate_snapshot_privacy(&policy, &target_snap, false)
        else {
            panic!("expected Allow");
        };
        let mut frame = white_frame(100, 100);
        apply_privacy_masks_rgba(&mut frame, None, &mask_rects, private_keep_rect);
        // Inside Excel window (40, 40) stays visible white.
        let in_idx = (40 * 100 + 40) * 4;
        assert_eq!(&frame.rgba[in_idx..in_idx + 4], &[255, 255, 255, 255]);
        // Outside Excel window (5, 5) is blacked out.
        let out_idx = (5 * 100 + 5) * 4;
        assert_eq!(&frame.rgba[out_idx..out_idx + 4], &[0, 0, 0, 255]);
    }
}
