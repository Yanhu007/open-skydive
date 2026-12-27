//! A trusted caller supplies the sequence. Neither screen contents nor
//! model output can add another activation to it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use skydive_guardian::{ActionContext, Tier1Policy};
use skydive_proto::{
    CommandBody, InteractiveNode, MAX_TRACK_AGE_MS, MouseButton, RectPx, SafetyOutcome,
};

use crate::{AccessibilityProvider, AccessibilitySnapshot, ExecutorStatus, PlatformError};

/// Explicit local input for [`crate::ClientExecutor::run_button_sequence`].
#[derive(Debug, Clone, Copy)]
pub struct ButtonSequence<'a> {
    pub app: &'a str,
    pub first: &'a str,
    /// Second label (use the same label for a repeat) and minimum gap in ms.
    pub then: Option<(&'a str, u32)>,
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
}

/// A capture worker can check the original window without holding click authority.
pub(crate) struct ButtonWindow {
    app: String,
    bounds: RectPx,
    generation: u64,
}

impl ButtonWindow {
    pub fn inspect(
        &self,
        provider: Option<&dyn AccessibilityProvider>,
        generation: u64,
    ) -> Result<AccessibilitySnapshot, PlatformError> {
        if self.generation != generation {
            return Err(PlatformError::StaleTarget);
        }
        let snapshot = provider
            .ok_or(PlatformError::WindowChanged)?
            .inspect_frontmost()?;
        if snapshot.frontmost_app != self.app || snapshot.window_bounds != self.bounds {
            return Err(PlatformError::WindowChanged);
        }
        Ok(snapshot)
    }
}

pub(crate) struct ButtonPlan {
    pub window: Arc<ButtonWindow>,
    pending: std::vec::IntoIter<InteractiveNode>,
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
    pub fn bind(
        request: ButtonSequence<'_>,
        snapshot: &AccessibilitySnapshot,
        generation: u64,
    ) -> Result<Self, (ExecutorStatus, String)> {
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
        let mut buttons = Vec::with_capacity(2);
        for label in std::iter::once(request.first).chain(request.then.map(|(label, _)| label)) {
            let Some(button) = unique_button(snapshot, label).filter(|_| !label.trim().is_empty())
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
                SafetyOutcome::Allowed => buttons.push(button.clone()),
                SafetyOutcome::ConfirmRequired => {
                    return Err((ExecutorStatus::NeedsConfirmation, decision.explanation));
                }
                _ => return Err((ExecutorStatus::Blocked, decision.explanation)),
            }
        }
        Ok(Self {
            window: Arc::new(ButtonWindow {
                app: snapshot.frontmost_app.clone(),
                bounds: window,
                generation,
            }),
            pending: buttons.into_iter(),
            gap: Duration::from_millis(u64::from(request.then.map_or(0, |(_, ms)| ms))),
            last: None,
        })
    }

    pub fn accepts(
        &self,
        command: &CommandBody,
        batch: u64,
        generation: u64,
        capture_ms: u64,
        decision_ms: Option<u64>,
    ) -> bool {
        let terminal = matches!(command, CommandBody::Done { .. });
        if !terminal && !command.mutates_desktop() {
            return !matches!(
                command,
                CommandBody::Move { .. } | CommandBody::Track { .. } | CommandBody::Release
            );
        }
        let valid = if terminal {
            self.pending.len() == 0
        } else {
            self.pending.len() > 0
                && matches!(
                    command,
                    CommandBody::Click {
                        button: MouseButton::Left,
                        point: Some(_)
                    }
                )
        };
        valid
            && generation == self.window.generation
            && decision_ms == Some(capture_ms)
            && Self::fresh(capture_ms)
            && self.last.as_ref().is_none_or(|last| {
                batch > last.batch
                    && capture_ms > last.applied_ms
                    && (terminal || last.applied.elapsed() >= self.gap)
            })
    }

    pub fn fresh(capture_ms: u64) -> bool {
        capture_ms > 0
            && crate::current_unix_ms()
                .checked_sub(capture_ms)
                .is_some_and(|age| age <= MAX_TRACK_AGE_MS)
    }

    pub fn expected(&self) -> Option<&InteractiveNode> {
        self.pending.as_slice().first()
    }

    /// Re-hit-test the actual dispatch point after pacing and the fresh capture.
    #[allow(clippy::cast_precision_loss)]
    pub fn check_hit(
        &self,
        provider: &dyn AccessibilityProvider,
        (x, y): (f32, f32),
        generation: u64,
    ) -> Result<(), PlatformError> {
        let expected = self.expected().ok_or(PlatformError::StaleTarget)?;
        let b = expected.bounds;
        let window = self.window.inspect(Some(provider), generation)?;
        if unique_button(&window, &expected.name) != Some(expected)
            || !(b.x as f32..b.x as f32 + b.width as f32).contains(&x)
            || !(b.y as f32..b.y as f32 + b.height as f32).contains(&y)
            || provider.element_at_point(x, y)?.as_ref() != Some(expected)
            || provider.is_secure_input_active()
            || provider.frontmost_app_name().as_deref() != Some(&self.window.app)
        {
            return Err(PlatformError::StaleTarget);
        }
        Ok(())
    }

    pub fn delivered(&mut self, batch: u64, applied_ms: u64) {
        self.pending.next().expect("click matched a pending button");
        self.last = Some(Receipt {
            batch,
            applied_ms,
            applied: Instant::now(),
        });
    }
}
