//! Approval state machine for `ConfirmRequired` actions and session-scoped grants.

use std::collections::{HashMap, HashSet};

use skydive_proto::{ApprovalScope, CommandBody, SafetyOutcome};

use crate::policy::{ActionContext, GuardianDecision, Tier1Policy};

const CONFIRM_REPLAY: &str = "confirm.disputed_replay";

/// Record of a pending human/host approval check.
#[derive(Debug, Clone)]
pub struct PendingApproval {
    /// Unique safety check ID.
    pub check_id: String,
    /// Rule that triggered the confirmation.
    pub rule_id: &'static str,
    /// Target app associated with the action, if known.
    pub target_app: Option<String>,
    /// Pending command awaiting approval.
    pub command: CommandBody,
}

/// Combines [`Tier1Policy`] with pending approval tracking and `ApprovalScope::Session` grants.
#[derive(Debug, Default)]
pub struct GuardianEngine {
    policy: Tier1Policy,
    pending: HashMap<String, PendingApproval>,
    session_grants: HashSet<(String, Option<String>)>,
    require_first_time_app_approval: bool,
    approved_apps: HashSet<String>,
    next_check_seq: u64,
}

impl GuardianEngine {
    /// Creates a new `GuardianEngine` with the default Tier-1 policy.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a `GuardianEngine` with a customized Tier-1 policy.
    pub fn with_policy(policy: Tier1Policy) -> Self {
        Self {
            policy,
            ..Self::default()
        }
    }

    /// Enables or disables first-time target application access confirmation.
    pub const fn set_require_first_time_app_approval(&mut self, enabled: bool) {
        self.require_first_time_app_approval = enabled;
    }

    /// Evaluates `command`, honoring prior `ApprovalScope::Session` grants and optional
    /// first-time target application approval.
    ///
    /// If the decision is `ConfirmRequired`, registers a pending approval and returns `(decision, Some(check_id))`.
    pub fn evaluate_and_register(
        &mut self,
        command: &CommandBody,
        ctx: &ActionContext,
    ) -> (GuardianDecision, Option<String>) {
        self.evaluate(command, ctx, false)
    }

    /// A task grant can never resolve ambiguity over a second delivery.
    pub fn evaluate_disputed_replay(
        &mut self,
        command: &CommandBody,
        ctx: &ActionContext,
    ) -> (GuardianDecision, Option<String>) {
        self.evaluate(command, ctx, true)
    }

    fn evaluate(
        &mut self,
        command: &CommandBody,
        ctx: &ActionContext,
        disputed: bool,
    ) -> (GuardianDecision, Option<String>) {
        let mut decision = self.policy.evaluate(command, ctx);

        if decision.outcome == SafetyOutcome::Allowed
            && self.require_first_time_app_approval
            && !matches!(
                command,
                CommandBody::Move { .. }
                    | CommandBody::Release
                    | CommandBody::Sleep { .. }
                    | CommandBody::VerifyUia { .. }
                    | CommandBody::Inspect
                    | CommandBody::Done { .. }
                    | CommandBody::Fail { .. }
                    | CommandBody::Label { .. }
                    | CommandBody::Box { .. }
                    | CommandBody::Circle { .. }
                    | CommandBody::Line { .. }
                    | CommandBody::Arrow { .. }
                    | CommandBody::Platter { .. }
                    | CommandBody::Ink { .. }
                    | CommandBody::Clear
            )
            && let Some(app) = &ctx.target_app
        {
            let app_key = app.to_ascii_lowercase();
            if !self.approved_apps.contains(&app_key) {
                decision = GuardianDecision {
                    tier: skydive_proto::SafetyTier::Tier1,
                    outcome: SafetyOutcome::ConfirmRequired,
                    rule_id: "confirm.first_time_app_access",
                    explanation: format!(
                        "First-time automated control of `{app}` requires approval."
                    ),
                    click_pacing_ms: None,
                };
            }
        }

        if disputed
            && matches!(
                decision.outcome,
                SafetyOutcome::Allowed | SafetyOutcome::ConfirmRequired
            )
        {
            let kind = match command {
                CommandBody::Click { .. } => "click",
                CommandBody::Press { .. } | CommandBody::Hotkey { .. } => "key action",
                CommandBody::Text { .. } => "text input",
                _ => "input",
            };
            let separator = if decision.explanation.is_empty() {
                ""
            } else {
                " "
            };
            decision.explanation = format!(
                "{}{separator}This {kind} was already sent. Repeat it once? Approval applies only to this action.",
                decision.explanation
            );
            decision.outcome = SafetyOutcome::ConfirmRequired;
            decision.rule_id = CONFIRM_REPLAY;
        }
        if decision.outcome == SafetyOutcome::ConfirmRequired {
            let grant_key = (
                decision.rule_id.to_owned(),
                ctx.target_app.as_ref().map(|s| s.to_ascii_lowercase()),
            );
            if self.session_grants.contains(&grant_key) {
                decision.outcome = SafetyOutcome::Allowed;
                "Approved via session-scoped grant.".clone_into(&mut decision.explanation);
                return (decision, None);
            }

            self.next_check_seq += 1;
            let check_id = format!("chk-{}", self.next_check_seq);
            self.pending.insert(
                check_id.clone(),
                PendingApproval {
                    check_id: check_id.clone(),
                    rule_id: decision.rule_id,
                    target_app: ctx.target_app.clone(),
                    command: command.clone(),
                },
            );
            return (decision, Some(check_id));
        }

        (decision, None)
    }

    /// Resolves a pending check with the user's or host's decision.
    ///
    /// Returns the original [`PendingApproval`] if the check existed.
    pub fn resolve(
        &mut self,
        check_id: &str,
        approved: bool,
        scope: ApprovalScope,
    ) -> Option<PendingApproval> {
        let pending = self.pending.remove(check_id)?;
        if approved && scope == ApprovalScope::Session && pending.rule_id != CONFIRM_REPLAY {
            if pending.rule_id == "confirm.first_time_app_access"
                && let Some(app) = &pending.target_app
            {
                self.approved_apps.insert(app.to_ascii_lowercase());
            }
            let grant_key = (
                pending.rule_id.to_owned(),
                pending.target_app.as_ref().map(|s| s.to_ascii_lowercase()),
            );
            self.session_grants.insert(grant_key);
        }
        Some(pending)
    }

    /// Discards uncommitted commands without revoking previously granted session permissions.
    pub fn cancel_pending(&mut self) {
        self.pending.clear();
    }

    /// Cancels all pending approvals and clears session grants (e.g. on stop or host revocation).
    pub fn revoke_all(&mut self) {
        self.cancel_pending();
        self.session_grants.clear();
        self.approved_apps.clear();
    }

    /// Number of currently pending approval checks.
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }
}
