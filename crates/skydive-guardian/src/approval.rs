//! Approval state machine for `ConfirmRequired` actions and session-scoped grants.

use std::collections::{HashMap, HashSet};

use skydive_proto::{ApprovalScope, CommandBody, SafetyOutcome};

use crate::policy::{ActionContext, GuardianDecision, Tier1Policy};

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

    /// Evaluates `command`, honoring prior `ApprovalScope::Session` grants.
    ///
    /// If the decision is `ConfirmRequired`, registers a pending approval and returns `(decision, Some(check_id))`.
    pub fn evaluate_and_register(
        &mut self,
        command: &CommandBody,
        ctx: &ActionContext,
    ) -> (GuardianDecision, Option<String>) {
        let mut decision = self.policy.evaluate(command, ctx);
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
        if approved && scope == ApprovalScope::Session {
            let grant_key = (
                pending.rule_id.to_owned(),
                pending.target_app.as_ref().map(|s| s.to_ascii_lowercase()),
            );
            self.session_grants.insert(grant_key);
        }
        Some(pending)
    }

    /// Cancels all pending approvals and clears session grants (e.g. on stop or host revocation).
    pub fn revoke_all(&mut self) {
        self.pending.clear();
        self.session_grants.clear();
    }

    /// Number of currently pending approval checks.
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }
}
