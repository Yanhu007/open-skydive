//! Tier-1 (`< 2 ms`) deterministic safety policy engine.

use skydive_proto::{CommandBody, InteractiveNode, Point, SafetyOutcome, SafetyTier};

/// Contextual desktop state supplied to `Guardian` for evaluating a pending command.
#[derive(Debug, Clone, Default)]
pub struct ActionContext {
    /// Frontmost or target application name / bundle ID / executable name.
    pub target_app: Option<String>,
    /// Active window title, if available.
    pub target_window_title: Option<String>,
    /// Currently focused UI element from AX/UIA.
    pub focused_element: Option<InteractiveNode>,
    /// UI element located under the target click coordinate, if available.
    pub target_element: Option<InteractiveNode>,
    /// Target screen coordinate, if applicable.
    pub target_point: Option<Point>,
}

/// Default pre-click pacing countdown duration in milliseconds (`ClickPacing`).
pub const DEFAULT_CLICK_PACING_MS: u32 = 800;

/// Deterministic decision produced by `Guardian`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardianDecision {
    /// Policy evaluation tier.
    pub tier: SafetyTier,
    /// Policy outcome (`Allowed`, `Blocked`, `ConfirmRequired`, `Cancelled`).
    pub outcome: SafetyOutcome,
    /// Stable rule identifier (also used for `ApprovalScope::Session` matching).
    pub rule_id: &'static str,
    /// Concise user-facing explanation.
    pub explanation: String,
    /// Optional lightweight pre-click pacing countdown (ms) for medium-risk targets.
    pub click_pacing_ms: Option<u32>,
}

impl GuardianDecision {
    fn allowed() -> Self {
        Self {
            tier: SafetyTier::Tier1,
            outcome: SafetyOutcome::Allowed,
            rule_id: "allow.default",
            explanation: String::new(),
            click_pacing_ms: None,
        }
    }

    fn allowed_with_pacing(
        rule_id: &'static str,
        explanation: impl Into<String>,
        pacing_ms: u32,
    ) -> Self {
        Self {
            tier: SafetyTier::Tier1,
            outcome: SafetyOutcome::Allowed,
            rule_id,
            explanation: explanation.into(),
            click_pacing_ms: Some(pacing_ms),
        }
    }

    fn blocked(rule_id: &'static str, explanation: impl Into<String>) -> Self {
        Self {
            tier: SafetyTier::Tier1,
            outcome: SafetyOutcome::Blocked,
            rule_id,
            explanation: explanation.into(),
            click_pacing_ms: None,
        }
    }

    fn confirm(rule_id: &'static str, explanation: impl Into<String>) -> Self {
        Self {
            tier: SafetyTier::Tier1,
            outcome: SafetyOutcome::ConfirmRequired,
            rule_id,
            explanation: explanation.into(),
            click_pacing_ms: None,
        }
    }
}

/// Synchronous `< 2 ms` Tier-1 safety policy engine.
#[derive(Debug, Clone)]
pub struct Tier1Policy {
    denied_apps: Vec<String>,
    blocked_text_patterns: Vec<String>,
    confirm_text_patterns: Vec<String>,
    confirm_button_keywords: Vec<String>,
    click_pacing_keywords: Vec<String>,
}

impl Default for Tier1Policy {
    fn default() -> Self {
        Self {
            denied_apps: vec![
                "open-skydive".to_owned(),
                "skydive-desktop".to_owned(),
                "1password".to_owned(),
                "bitwarden".to_owned(),
                "keepass".to_owned(),
                "keychain access".to_owned(),
                "windows security".to_owned(),
                "credential manager".to_owned(),
            ],
            blocked_text_patterns: vec![
                "sudo rm -rf".to_owned(),
                "rm -rf /".to_owned(),
                "format c:".to_owned(),
                "diskpart".to_owned(),
                "reg delete".to_owned(),
                "remove-item -recurse -force".to_owned(),
            ],
            confirm_text_patterns: vec![
                "git push --force".to_owned(),
                "git push -f".to_owned(),
                "git reset --hard".to_owned(),
                "drop table".to_owned(),
                "delete from".to_owned(),
            ],
            confirm_button_keywords: vec![
                "delete permanently".to_owned(),
                "permanently delete".to_owned(),
                "pay now".to_owned(),
                "submit order".to_owned(),
                "place order".to_owned(),
                "wire transfer".to_owned(),
                "purchase".to_owned(),
                "send email".to_owned(),
                "send message".to_owned(),
            ],
            click_pacing_keywords: vec![
                "overwrite".to_owned(),
                "uninstall".to_owned(),
                "reset".to_owned(),
                "sign out".to_owned(),
                "log out".to_owned(),
                "logout".to_owned(),
                "clear all".to_owned(),
                "restart".to_owned(),
                "shut down".to_owned(),
                "shutdown".to_owned(),
                "discard".to_owned(),
                "archive".to_owned(),
                "remove".to_owned(),
            ],
        }
    }
}

impl Tier1Policy {
    /// Creates a policy with default safety rules.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds an application name or identifier to the self-control / sensitive-app denylist.
    pub fn add_denied_app(&mut self, app_name: impl Into<String>) {
        self.denied_apps.push(app_name.into().to_ascii_lowercase());
    }

    /// Evaluates `command` against synchronous Tier-1 rules in `< 2 ms`.
    pub fn evaluate(&self, command: &CommandBody, ctx: &ActionContext) -> GuardianDecision {
        // 1. Pure overlay/annotation and non-mutating observation commands are always allowed.
        if is_non_mutating_command(command) {
            return GuardianDecision::allowed();
        }

        // 2. Explicit model-requested confirmation always pauses for user/host approval.
        if let CommandBody::Confirm { reason } = command {
            return GuardianDecision::confirm("explicit.confirm", reason.clone());
        }

        // 3. Self-control & credential manager denylist.
        if let Some(app) = &ctx.target_app {
            let app_lower = app.to_ascii_lowercase();
            if self.denied_apps.iter().any(|d| app_lower.contains(d)) {
                return GuardianDecision::blocked(
                    "deny.protected_app",
                    format!("Automated control of protected application `{app}` is blocked."),
                );
            }
        }

        // 4. Command-specific rules.
        match command {
            CommandBody::Text { content } | CommandBody::TextElement { content, .. } => {
                self.evaluate_text(content, ctx)
            }
            CommandBody::Hotkey { keys } => evaluate_hotkey(keys),
            CommandBody::Hold { target } | CommandBody::KeyOnCue { key: target, .. } => {
                let decision = self.evaluate_text(target, ctx);
                if decision.outcome != SafetyOutcome::Allowed {
                    return decision;
                }
                self.evaluate_target_control(command, ctx)
            }
            CommandBody::Click { .. }
            | CommandBody::ClickElement { .. }
            | CommandBody::Drag { .. }
            | CommandBody::Press { .. } => self.evaluate_target_control(command, ctx),
            _ => GuardianDecision::allowed(),
        }
    }

    fn evaluate_text(&self, content: &str, ctx: &ActionContext) -> GuardianDecision {
        if let Some(focused) = &ctx.focused_element {
            let role_lower = focused.role.to_ascii_lowercase();
            if focused.is_password
                || role_lower.contains("secure")
                || role_lower.contains("password")
            {
                return GuardianDecision::blocked(
                    "deny.password_field",
                    "Automated text injection into secure password fields is blocked.",
                );
            }
        }

        let lower = content.to_ascii_lowercase();
        for pat in &self.blocked_text_patterns {
            if lower.contains(pat) {
                return GuardianDecision::blocked(
                    "deny.destructive_command",
                    format!("Blocked destructive command pattern `{pat}`."),
                );
            }
        }
        for pat in &self.confirm_text_patterns {
            if lower.contains(pat) {
                return GuardianDecision::confirm(
                    "confirm.risky_command",
                    format!("Typing `{pat}` requires confirmation before proceeding."),
                );
            }
        }
        GuardianDecision::allowed()
    }

    fn evaluate_target_control(
        &self,
        command: &CommandBody,
        ctx: &ActionContext,
    ) -> GuardianDecision {
        let is_return_press = matches!(
            command,
            CommandBody::Press { key } | CommandBody::Hold { target: key } | CommandBody::KeyOnCue { key, .. }
                if key.eq_ignore_ascii_case("return") || key.eq_ignore_ascii_case("enter")
        );
        let candidate = if is_return_press {
            ctx.focused_element.as_ref()
        } else {
            ctx.target_element.as_ref()
        };

        if let Some(elem) = candidate {
            let name_lower = elem.name.trim().to_ascii_lowercase();
            if name_lower == "send"
                || name_lower == "pay"
                || self
                    .confirm_button_keywords
                    .iter()
                    .any(|kw| name_lower.contains(kw))
            {
                return GuardianDecision::confirm(
                    "confirm.external_or_irreversible_ui",
                    format!(
                        "Interacting with `{}` requires confirmation before proceeding.",
                        elem.name
                    ),
                );
            }
            if matches!(command, CommandBody::Click { .. })
                && self
                    .click_pacing_keywords
                    .iter()
                    .any(|kw| name_lower.contains(kw))
            {
                return GuardianDecision::allowed_with_pacing(
                    "pacing.medium_risk_click",
                    format!(
                        "Pacing click on `{}` — move mouse to cancel.",
                        elem.name.trim()
                    ),
                    DEFAULT_CLICK_PACING_MS,
                );
            }
        }
        GuardianDecision::allowed()
    }
}

fn evaluate_hotkey(keys: &[String]) -> GuardianDecision {
    let lower: Vec<String> = keys.iter().map(|k| k.to_ascii_lowercase()).collect();
    let has = |k: &str| lower.iter().any(|item| item == k);

    if has("shift") && (has("delete") || has("del")) {
        return GuardianDecision::confirm(
            "confirm.permanent_delete_hotkey",
            "Permanent delete shortcut (`Shift+Delete`) requires confirmation.",
        );
    }
    if (has("ctrl") || has("control")) && has("alt") && (has("delete") || has("del")) {
        return GuardianDecision::blocked(
            "deny.system_interrupt_hotkey",
            "System interrupt shortcut (`Ctrl+Alt+Delete`) is blocked.",
        );
    }
    GuardianDecision::allowed()
}

const fn is_non_mutating_command(command: &CommandBody) -> bool {
    matches!(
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
}
