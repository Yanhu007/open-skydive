//! Tier-2 on-demand fast safety classifier (`~200–400 ms`, compact text context,
//! same-provider fast-tier default with `SKYDIVE_GUARDIAN_MODEL` override and fail-safe
//! `ConfirmRequired` degradation on timeout or error).

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use skydive_proto::{CommandBody, SafetyOutcome, SafetyTier, format_dsl_line};

use crate::policy::{ActionContext, GuardianDecision};

/// Default timeout for an on-demand Tier-2 model classification before failing safe to `ConfirmRequired`.
pub const DEFAULT_TIER2_TIMEOUT_MS: u64 = 1_200;

/// Resolved `(provider, model)` pair for on-demand Tier-2 safety classification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tier2ModelSelection {
    /// Provider prefix (e.g., `"copilot"`, `"qwen"`, `"zhipu"`, `"openai"`, `"anthropic"`).
    pub provider: String,
    /// Fast model identifier within that provider.
    pub model: String,
}

/// Resolves the Tier-2 fast safety classifier model using the 3-tier priority rule:
/// 1. Explicit `SKYDIVE_GUARDIAN_MODEL` (`<provider>:<model>`) override;
/// 2. Default same-provider fast tier derived from `primary_spec` (zero extra API keys);
/// 3. Fallback to `copilot:gpt-5.4-nano`.
pub fn resolve_tier2_model(
    primary_spec: &str,
    explicit_override: Option<&str>,
) -> Tier2ModelSelection {
    if let Some(raw) = explicit_override.map(str::trim).filter(|s| !s.is_empty())
        && let Some((prov, model)) = raw.split_once(':')
        && !prov.trim().is_empty()
        && !model.trim().is_empty()
    {
        return Tier2ModelSelection {
            provider: prov.trim().to_ascii_lowercase(),
            model: model.trim().to_owned(),
        };
    }

    let (primary_provider, primary_model) = primary_spec
        .trim()
        .split_once(':')
        .map_or(("copilot", primary_spec.trim()), |(p, m)| {
            (p.trim(), m.trim())
        });

    let prov_lower = primary_provider.to_ascii_lowercase();
    let fast_model = match prov_lower.as_str() {
        "copilot" | "openai" => "gpt-5.4-nano".to_owned(),
        "anthropic" => "claude-haiku-4.5".to_owned(),
        "gemini" => "gemini-2.5-flash-lite".to_owned(),
        "qwen" => "qwen-flash".to_owned(),
        "zhipu" => "glm-4-flash".to_owned(),
        "kimi" => "moonshot-v1-8k".to_owned(),
        "minimax" => "MiniMax-Text-01".to_owned(),
        "deepseek" => "deepseek-chat".to_owned(),
        "openrouter" => "openai/gpt-5.4-nano".to_owned(),
        _ if !primary_model.is_empty() => primary_model.to_owned(),
        _ => "gpt-5.4-nano".to_owned(),
    };

    Tier2ModelSelection {
        provider: if prov_lower.is_empty() {
            "copilot".to_owned()
        } else {
            prov_lower
        },
        model: fast_model,
    }
}

/// Builds a compact text-only prompt (no full-screen image) for fast Tier-2 safety classification.
pub fn build_tier2_safety_prompt(command: &CommandBody, ctx: &ActionContext) -> String {
    let dsl = format_dsl_line(command);
    let app = ctx.target_app.as_deref().unwrap_or("unknown");
    let win = ctx.target_window_title.as_deref().unwrap_or("unknown");
    let target = ctx
        .target_element
        .as_ref()
        .map_or("none", |e| e.name.as_str());
    format!(
        "Classify desktop action risk. Reply ONLY JSON `{{\"outcome\":\"allowed|confirm_required|blocked\",\"reason\":\"...\"}}`.\n\
         app={app} | window={win:?} | target={target:?} | action={dsl}"
    )
}

/// Parses a Tier-2 model response into a [`GuardianDecision`], failing safe to
/// [`SafetyOutcome::ConfirmRequired`] whenever the response is empty, malformed, or ambiguous.
pub fn parse_tier2_verdict(raw_response: &str) -> GuardianDecision {
    let trimmed = raw_response.trim();
    let json_slice = trimmed
        .find('{')
        .and_then(|start| trimmed.rfind('}').map(|end| &trimmed[start..=end]))
        .unwrap_or(trimmed);

    if let Ok(val) = serde_json::from_str::<serde_json::Value>(json_slice)
        && let Some(outcome_str) = val.get("outcome").and_then(serde_json::Value::as_str)
    {
        let reason = val
            .get("reason")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("Tier-2 safety evaluation")
            .to_owned();
        return match outcome_str.trim().to_ascii_lowercase().as_str() {
            "allowed" | "allow" => GuardianDecision {
                tier: SafetyTier::Tier2,
                outcome: SafetyOutcome::Allowed,
                rule_id: "tier2.model.allow",
                explanation: reason,
                click_pacing_ms: None,
            },
            "blocked" | "block" | "deny" => GuardianDecision {
                tier: SafetyTier::Tier2,
                outcome: SafetyOutcome::Blocked,
                rule_id: "tier2.model.block",
                explanation: reason,
                click_pacing_ms: None,
            },
            _ => GuardianDecision {
                tier: SafetyTier::Tier2,
                outcome: SafetyOutcome::ConfirmRequired,
                rule_id: "tier2.model.confirm",
                explanation: reason,
                click_pacing_ms: None,
            },
        };
    }

    fail_safe_confirm(
        "Tier-2 safety classifier returned an unreadable verdict; requiring confirmation.",
    )
}

/// Fail-safe fallback decision returned on Tier-2 timeout, network error, or malformed output.
pub fn fail_safe_confirm(reason: impl Into<String>) -> GuardianDecision {
    GuardianDecision {
        tier: SafetyTier::Tier2,
        outcome: SafetyOutcome::ConfirmRequired,
        rule_id: "tier2.fail_safe_confirm",
        explanation: reason.into(),
        click_pacing_ms: None,
    }
}

/// Evaluates an async Tier-2 classifier with a hard timeout (`timeout`), degrading fail-safely to
/// [`SafetyOutcome::ConfirmRequired`] if the classifier times out.
pub async fn evaluate_tier2_with_timeout(
    classifier: &dyn Tier2SafetyClassifier,
    command: &CommandBody,
    ctx: &ActionContext,
    timeout: Duration,
) -> GuardianDecision {
    match tokio::time::timeout(timeout, classifier.classify(command, ctx)).await {
        Ok(decision) => decision,
        Err(_) => fail_safe_confirm(format!(
            "Tier-2 safety check exceeded {}ms timeout; requiring user confirmation.",
            timeout.as_millis()
        )),
    }
}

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
