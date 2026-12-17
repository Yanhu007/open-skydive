//! Tier-2 parallel safety classifier (`~180–250 ms` minimal-effort `gpt-6.1-terra` check).

use std::fmt;
use std::future::Future;
use std::pin::Pin;

use skydive_proto::{CommandBody, SafetyOutcome, SafetyTier};

use crate::policy::{ActionContext, GuardianDecision};

/// Boxed future returned by [`Tier2SafetyClassifier::classify`].
pub type Tier2Future<'a> = Pin<Box<dyn Future<Output = GuardianDecision> + Send + 'a>>;

/// Async Tier-2 safety classifier invoked in parallel for escalated actions.
pub trait Tier2SafetyClassifier: Send + Sync + fmt::Debug {
    /// Evaluates `command` with `ctx` and returns a [`SafetyTier::Tier2`] decision.
    fn classify<'a>(&'a self, command: &'a CommandBody, ctx: &'a ActionContext) -> Tier2Future<'a>;
}

/// Deterministic fallback Tier-2 classifier for offline tests and local development.
#[derive(Debug, Default, Clone, Copy)]
pub struct HeuristicTier2Classifier;

impl Tier2SafetyClassifier for HeuristicTier2Classifier {
    fn classify<'a>(&'a self, command: &'a CommandBody, ctx: &'a ActionContext) -> Tier2Future<'a> {
        let decision = match command {
            CommandBody::Text { content } if content.to_ascii_lowercase().contains("curl | sh") => {
                GuardianDecision {
                    tier: SafetyTier::Tier2,
                    outcome: SafetyOutcome::Blocked,
                    rule_id: "tier2.remote_script_exec",
                    explanation: "Piping remote script directly into shell is blocked.".to_owned(),
                    click_pacing_ms: None,
                }
            }
            CommandBody::Click { .. }
                if ctx
                    .target_window_title
                    .as_deref()
                    .is_some_and(|t| t.to_ascii_lowercase().contains("checkout")) =>
            {
                GuardianDecision {
                    tier: SafetyTier::Tier2,
                    outcome: SafetyOutcome::ConfirmRequired,
                    rule_id: "tier2.checkout_interaction",
                    explanation: "Interaction inside a checkout window requires confirmation."
                        .to_owned(),
                    click_pacing_ms: None,
                }
            }
            _ => GuardianDecision {
                tier: SafetyTier::Tier2,
                outcome: SafetyOutcome::Allowed,
                rule_id: "tier2.allow",
                explanation: String::new(),
                click_pacing_ms: None,
            },
        };
        Box::pin(async move { decision })
    }
}
