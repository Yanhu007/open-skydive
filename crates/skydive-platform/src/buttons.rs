//! A trusted caller supplies the sequence. Neither screen contents nor
//! model output can add another activation to it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use skydive_guardian::{ActionContext, Tier1Policy};
use skydive_proto::{
    CommandBody, InteractiveNode, MAX_TRACK_AGE_MS, MouseButton, RectPx, SafetyOutcome,
};

use crate::{
    AccessibilityId, AccessibilityProvider, AccessibilitySnapshot, CapturedRgbaFrame, DisplayInfo,
    ExecutorStatus, PlatformError, SettlementConfig, SettlementDetector, apply_privacy_masks_rgba,
};

/// Explicit local input for [`crate::ClientExecutor::run_goal`] in Act mode.
#[derive(Debug, Clone, Copy)]
pub struct ButtonSequence<'a> {
    pub app: &'a str,
    pub first: &'a str,
    /// Second label (use the same label for a repeat) and minimum gap in ms.
    pub then: Option<(&'a str, u32)>,
}

/// Local delivery evidence, never a grant to execute or repeat a click.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct ButtonProgress {
    /// Successful injector returns, not confirmed application effects.
    pub delivered: usize,
    /// Undelivered steps in the caller's original order. Unknown after an injector error.
    pub remaining: Option<usize>,
    /// Evidence from checking the still-pending target, cleared on delivery.
    pub target_change: Option<ButtonTargetChange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonTargetChange {
    /// Geometry, pixels or hit metadata did not match. The object may return.
    Unavailable,
    /// A matching-looking control had a different accessibility identity.
    Replaced,
    /// The provider confirmed the original object can no longer be used.
    Retired,
}

impl ButtonSequence<'_> {
    /// The planner sees a normal text instruction, not the local authorization state.
    pub fn instruction(&self) -> String {
        let first = format!("In {:?}, click button {:?} once.", self.app, self.first);
        let next = self.then.map_or_else(String::new, |(label, ms)| {
            format!(" After at least {ms} ms and a new observation, click button {label:?} once.")
        });
        format!(
            "{first}{next} Use one explicit left click with coordinates per observation. Do not retry a delivered click. Check the current screen before finishing."
        )
    }
}

struct Receipt {
    batch: u64,
    applied_ms: u64,
    applied: Instant,
    recheck_ms: Option<u64>,
    feedback: Option<Box<ButtonFeedback>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ButtonDecision {
    Allow,
    Reject,
    RefreshCompletion,
}

impl Receipt {
    fn verification(&mut self, capture_ms: u64, now: u64) -> ButtonDecision {
        if capture_ms > now || self.recheck_ms.is_some_and(|at| capture_ms < at) {
            return ButtonDecision::Reject;
        }
        if now - capture_ms <= MAX_TRACK_AGE_MS {
            return ButtonDecision::Allow;
        }
        self.recheck(now)
    }

    fn recheck(&mut self, now: u64) -> ButtonDecision {
        if self.recheck_ms.is_some() {
            return ButtonDecision::Reject;
        }
        self.recheck_ms = Some(now);
        ButtonDecision::RefreshCompletion
    }
}

/// Only retain tile hashes of the masked preflight thumbnail. A visual
/// change can invalidate evidence, never prove success or grant input.
struct ButtonFeedback {
    display: DisplayInfo,
    bounds: RectPx,
    size: (u32, u32),
    preflight: SettlementDetector,
    moving: [u8; 32],
    disputed: Option<[u8; 32]>,
}

impl ButtonFeedback {
    fn observe(
        detector: &mut SettlementDetector,
        display: DisplayInfo,
        bounds: RectPx,
        frame: &CapturedRgbaFrame,
    ) -> [u8; 32] {
        let mut local = frame.clone();
        apply_privacy_masks_rgba(&mut local, Some(display), &[], Some(bounds));
        detector
            .push_rgba_frame(local.width as usize, local.height as usize, &local.rgba)
            .dirty_grid_256bit
    }

    fn new(
        display: DisplayInfo,
        bounds: RectPx,
        source: &CapturedRgbaFrame,
        checked: &CapturedRgbaFrame,
    ) -> Self {
        let mut preflight = SettlementDetector::default();
        Self::observe(&mut preflight, display, bounds, source);
        let moving = Self::observe(&mut preflight, display, bounds, checked);
        Self {
            display,
            bounds,
            size: (checked.width, checked.height),
            preflight,
            moving,
            disputed: None,
        }
    }

    fn compare(
        &mut self,
        decision: &CapturedRgbaFrame,
        latest: &CapturedRgbaFrame,
    ) -> ButtonDecision {
        if [decision, latest]
            .iter()
            .any(|f| f.display_id != self.display.id || (f.width, f.height) != self.size)
            || latest.capture_ntp_ms < decision.capture_ntp_ms
        {
            return ButtonDecision::Reject;
        }
        let mut detector = self.preflight.clone();
        let effect = Self::observe(&mut detector, self.display, self.bounds, decision);
        let changed = Self::observe(&mut detector, self.display, self.bounds, latest);
        // A previously disputed result that reverted to its pre-click
        // appearance cannot be validated by repeating the completion claim.
        if let Some(tiles) = self.disputed
            && !tiles.iter().zip(effect).any(|(a, b)| a & b != 0)
        {
            return ButtonDecision::Reject;
        }
        let overlap: [u8; 32] = std::array::from_fn(|i| effect[i] & changed[i] & !self.moving[i]);
        let count = overlap.iter().map(|byte| byte.count_ones()).sum::<u32>();
        if count > u32::from(SettlementConfig::default().max_ignored_dirty_tiles) {
            self.disputed = Some(overlap);
            return ButtonDecision::RefreshCompletion;
        }
        ButtonDecision::Allow
    }
}

/// A capture worker can check the original window without holding click authority.
pub(crate) struct ButtonWindow {
    app: String,
    bounds: RectPx,
    generation: u64,
    identity: AccessibilityId,
}

impl ButtonWindow {
    pub fn busy(
        &self,
        provider: Option<&dyn AccessibilityProvider>,
    ) -> Result<Option<bool>, PlatformError> {
        provider
            .ok_or(PlatformError::WindowChanged)?
            .button_window_busy(&self.identity)
    }

    pub fn inspect(
        &self,
        provider: Option<&dyn AccessibilityProvider>,
        generation: u64,
    ) -> Result<AccessibilitySnapshot, PlatformError> {
        if self.generation != generation {
            return Err(PlatformError::StaleTarget);
        }
        let (snapshot, identity) = provider
            .ok_or(PlatformError::WindowChanged)?
            .inspect_button_window()?;
        if identity != self.identity
            || snapshot.frontmost_app != self.app
            || snapshot.window_bounds != self.bounds
        {
            return Err(PlatformError::WindowChanged);
        }
        Ok(snapshot)
    }
}

struct Target {
    node: InteractiveNode,
    identity: AccessibilityId,
}

enum PendingCheck {
    Unchecked,
    Unavailable,
    Replaced { observed_ms: u64 },
    Retired,
    UncertainDispatch,
}

pub(crate) struct ButtonPlan {
    pub window: Arc<ButtonWindow>,
    pending: std::vec::IntoIter<Arc<Target>>,
    requested: usize,
    check: PendingCheck,
    gap: Duration,
    last: Option<Receipt>,
}

fn unique_button<'a>(
    snapshot: &'a AccessibilitySnapshot,
    label: &str,
) -> Option<&'a InteractiveNode> {
    let mut matches = snapshot
        .interactive_nodes
        .iter()
        .filter(|node| matches!(node.role.as_str(), "Button" | "AXButton") && node.name == label);
    let node = matches.next()?;
    let b = node.bounds;
    let w = snapshot.window_bounds;
    (matches.next().is_none()
        && node.enabled
        && !node.is_password
        && b.width > 0
        && b.height > 0
        && b.x >= w.x
        && b.y >= w.y
        && i64::from(b.x) + i64::from(b.width) <= i64::from(w.x) + i64::from(w.width)
        && i64::from(b.y) + i64::from(b.height) <= i64::from(w.y) + i64::from(w.height))
    .then_some(node)
}

impl ButtonPlan {
    #[allow(clippy::cast_precision_loss)]
    pub fn bind(
        request: ButtonSequence<'_>,
        provider: &dyn AccessibilityProvider,
        generation: u64,
    ) -> Result<Self, (ExecutorStatus, String)> {
        let (snapshot, identity) = provider
            .inspect_button_window()
            .map_err(|err| (ExecutorStatus::Failed, err.to_string()))?;
        let window = snapshot.window_bounds;
        if request.app.trim().is_empty()
            || request.app != snapshot.frontmost_app
            || window.width == 0
            || window.height == 0
            || request
                .then
                .is_some_and(|(_, ms)| !(1..=skydive_proto::dsl::MAX_SLEEP_MS).contains(&ms))
        {
            return Err((
                ExecutorStatus::Failed,
                "Invalid button sequence, app, window or pause.".into(),
            ));
        }
        let policy = Tier1Policy::new();
        let mut buttons: Vec<Arc<Target>> = Vec::with_capacity(2);
        for label in std::iter::once(request.first).chain(request.then.map(|(label, _)| label)) {
            if let Some(first) = buttons.first().filter(|first| first.node.name == label) {
                buttons.push(first.clone());
                continue;
            }
            let Some(button) = unique_button(&snapshot, label).filter(|_| !label.trim().is_empty())
            else {
                return Err((
                    ExecutorStatus::Failed,
                    "Expected a unique, enabled, named button.".into(),
                ));
            };
            // The actor also checks every command, but may not have an
            // inspection containing the target's actual label.
            let decision = policy.evaluate(
                &CommandBody::Click {
                    button: MouseButton::Left,
                    point: None,
                },
                &ActionContext {
                    target_app: Some(snapshot.frontmost_app.clone()),
                    target_element: Some(button.clone()),
                    ..ActionContext::default()
                },
            );
            match decision.outcome {
                SafetyOutcome::Allowed => {}
                SafetyOutcome::ConfirmRequired => {
                    return Err((ExecutorStatus::NeedsConfirmation, decision.explanation));
                }
                _ => return Err((ExecutorStatus::Blocked, decision.explanation)),
            }
            let b = button.bounds;
            let center = (
                b.x as f32 + b.width as f32 * 0.5,
                b.y as f32 + b.height as f32 * 0.5,
            );
            let target_id = provider
                .identify_button(&identity, center, button)
                .map_err(|err| (ExecutorStatus::Failed, err.to_string()))?;
            if buttons.iter().any(|prior| prior.identity == target_id) {
                return Err((
                    ExecutorStatus::Failed,
                    "Distinct button labels resolved to the same object.".into(),
                ));
            }
            buttons.push(Arc::new(Target {
                node: button.clone(),
                identity: target_id,
            }));
        }
        Ok(Self {
            window: Arc::new(ButtonWindow {
                app: snapshot.frontmost_app.clone(),
                bounds: window,
                generation,
                identity,
            }),
            requested: buttons.len(),
            pending: buttons.into_iter(),
            check: PendingCheck::Unchecked,
            gap: Duration::from_millis(u64::from(request.then.map_or(0, |(_, ms)| ms))),
            last: None,
        })
    }

    pub fn progress(&self) -> ButtonProgress {
        let pending = self.pending.len();
        ButtonProgress {
            delivered: self.requested - pending,
            remaining: (!matches!(self.check, PendingCheck::UncertainDispatch)).then_some(pending),
            target_change: match self.check {
                PendingCheck::Unavailable => Some(ButtonTargetChange::Unavailable),
                PendingCheck::Replaced { .. } => Some(ButtonTargetChange::Replaced),
                PendingCheck::Retired => Some(ButtonTargetChange::Retired),
                PendingCheck::Unchecked | PendingCheck::UncertainDispatch => None,
            },
        }
    }

    pub fn reject_target(&mut self, provider: &dyn AccessibilityProvider) -> PlatformError {
        if let Some(target) = self.pending.as_slice().first()
            && provider.button_identity_retired(&target.identity)
        {
            self.check = PendingCheck::Retired;
            return PlatformError::ButtonRetired;
        }
        if matches!(self.check, PendingCheck::Unchecked) {
            self.check = PendingCheck::Unavailable;
        }
        PlatformError::StaleTarget
    }

    pub fn dispatch_uncertain(&mut self) {
        self.check = PendingCheck::UncertainDispatch;
    }

    pub fn decision(
        &mut self,
        command: &CommandBody,
        batch: u64,
        generation: u64,
        capture_ms: u64,
        decision_ms: Option<u64>,
    ) -> ButtonDecision {
        let terminal = matches!(command, CommandBody::Done { .. });
        if !terminal && !command.mutates_desktop() {
            return if matches!(
                command,
                CommandBody::Move { .. } | CommandBody::Track { .. } | CommandBody::Release
            ) {
                ButtonDecision::Reject
            } else {
                ButtonDecision::Allow
            };
        }
        if generation != self.window.generation
            || decision_ms != Some(capture_ms)
            || self
                .last
                .as_ref()
                .is_some_and(|last| batch <= last.batch || capture_ms <= last.applied_ms)
        {
            return ButtonDecision::Reject;
        }
        if terminal {
            return match &mut self.last {
                Some(last) if self.pending.len() == 0 => {
                    last.verification(capture_ms, crate::current_unix_ms())
                }
                _ => ButtonDecision::Reject,
            };
        }
        if self.pending.len() > 0
            && matches!(
                command,
                CommandBody::Click {
                    button: MouseButton::Left,
                    point: Some(_)
                }
            )
            && Self::fresh(capture_ms)
            && !matches!(self.check, PendingCheck::Replaced { observed_ms } if capture_ms <= observed_ms)
            && self
                .last
                .as_ref()
                .is_none_or(|last| last.applied.elapsed() >= self.gap)
        {
            ButtonDecision::Allow
        } else {
            ButtonDecision::Reject
        }
    }

    pub fn fresh(capture_ms: u64) -> bool {
        capture_ms > 0
            && crate::current_unix_ms()
                .checked_sub(capture_ms)
                .is_some_and(|age| age <= MAX_TRACK_AGE_MS)
    }

    pub fn expected(&self) -> Option<&InteractiveNode> {
        self.pending.as_slice().first().map(|target| &target.node)
    }

    /// Re-hit-test the actual dispatch point after pacing and the fresh capture.
    #[allow(clippy::cast_precision_loss)]
    pub fn check_hit(
        &mut self,
        provider: &dyn AccessibilityProvider,
        (x, y): (f32, f32),
        generation: u64,
    ) -> Result<(), PlatformError> {
        let target = self
            .pending
            .as_slice()
            .first()
            .ok_or(PlatformError::StaleTarget)?;
        let expected = &target.node;
        let b = expected.bounds;
        let window = self.window.inspect(Some(provider), generation)?;
        if unique_button(&window, &expected.name) != Some(expected)
            || !(b.x as f32..b.x as f32 + b.width as f32).contains(&x)
            || !(b.y as f32..b.y as f32 + b.height as f32).contains(&y)
            || provider.is_secure_input_active()
        {
            return Err(PlatformError::StaleTarget);
        }
        if provider.frontmost_app_name().as_deref() != Some(&self.window.app) {
            return Err(PlatformError::WindowChanged);
        }
        if provider.identify_button(&self.window.identity, (x, y), expected)? != target.identity {
            // Only a later observation can recover the original. Repeated
            // mismatches alone do not prove it has been destroyed.
            self.check = PendingCheck::Replaced {
                observed_ms: crate::current_unix_ms(),
            };
            return Err(PlatformError::StaleTarget);
        }
        Ok(())
    }

    pub fn delivered(
        &mut self,
        batch: u64,
        display: DisplayInfo,
        source: &CapturedRgbaFrame,
        checked: &CapturedRgbaFrame,
    ) {
        self.pending.next().expect("click matched a pending button");
        self.check = PendingCheck::Unchecked;
        self.last = Some(Receipt {
            batch,
            applied_ms: crate::current_unix_ms(),
            applied: Instant::now(),
            recheck_ms: None,
            feedback: (self.pending.len() == 0).then(|| {
                Box::new(ButtonFeedback::new(
                    display,
                    self.window.bounds,
                    source,
                    checked,
                ))
            }),
        });
    }

    pub fn check_completion(
        &mut self,
        decision: &CapturedRgbaFrame,
        latest: &CapturedRgbaFrame,
        busy: bool,
    ) -> ButtonDecision {
        let Some(receipt) = &mut self.last else {
            return ButtonDecision::Reject;
        };
        let Some(feedback) = &mut receipt.feedback else {
            return ButtonDecision::Reject;
        };
        match feedback.compare(decision, latest) {
            ButtonDecision::Allow if busy => receipt.recheck(crate::current_unix_ms()),
            ButtonDecision::RefreshCompletion => receipt.recheck(crate::current_unix_ms()),
            decision => decision,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_completion_requires_one_new_observation_not_a_longer_deadline() {
        let mut receipt = Receipt {
            batch: 1,
            applied_ms: 99,
            applied: Instant::now(),
            recheck_ms: None,
            feedback: None,
        };
        let now = 101 + MAX_TRACK_AGE_MS;
        assert_eq!(receipt.verification(now + 1, now), ButtonDecision::Reject);
        assert_eq!(receipt.verification(101, now), ButtonDecision::Allow);
        assert_eq!(
            receipt.verification(100, now),
            ButtonDecision::RefreshCompletion
        );
        assert_eq!(
            receipt.verification(now - 1, now + 1),
            ButtonDecision::Reject
        );
        assert_eq!(receipt.verification(now, now + 1), ButtonDecision::Allow);
        assert_eq!(
            receipt.verification(now, now + MAX_TRACK_AGE_MS + 1),
            ButtonDecision::Reject
        );
    }
}
